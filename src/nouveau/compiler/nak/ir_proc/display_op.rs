// Copyright © 2023 Collabora, Ltd.
// SPDX-License-Identifier: MIT

use std::borrow::Cow;

use crate::argument::{
    modifiers_to_destructure_tokens, modifiers_to_parser_tokens, ArgType,
    OpArgument,
};
use crate::utils::{parse_custom_format, DisplayArgs};
use proc_macro::TokenStream;
use proc_macro2::{Span, TokenStream as TokenStream2};
use syn::spanned::Spanned;
use syn::*;

// Instruction format:
// ex: r8 = fmul.ftz r4 r3
//     r3 = fswzadd.ftz r7 r3 [sub, sub, subr, subr]
// res = opcode[modifier] [arg[mod]]...
// arguments can either be sources (registers/SSA vars), labels, or immediate parameters.

pub fn parser_and<T: quote::ToTokens>(
    mut parsers: impl Iterator<Item = T>,
) -> TokenStream2 {
    let first = parsers.next();
    match first {
        None => quote! { () },
        Some(first) => quote! {
            (#first, #(#parsers,)*).and()
        },
    }
}

struct Instruction {
    ident: Ident,
    name: LitStr,
    dsts: Vec<OpArgument>,
    modifiers: Vec<OpArgument>,
    args: Vec<OpArgument>,
    arg_order: Vec<(usize, usize)>, // (arg_idx, array_idx)
    delimiters: Vec<(Cow<'static, str>, Cow<'static, str>)>,
}

impl Instruction {
    /// This method has two purposes:
    /// - Divide arguments in Dsts, opcode modifiers and arguments
    /// - Sort modifiers in their appropriate argument (or in the opcode modifiers if not specified)
    fn process_args(raw: Vec<OpArgument>) -> syn::Result<[Vec<OpArgument>; 3]> {
        // 1: divide args in the three categories.
        let mut dsts = Vec::new();
        let mut args = Vec::new();
        let mut op_mods = Vec::new();
        let mut arg_mods = Vec::new();
        for arg in raw.into_iter() {
            let bin = match arg.ty {
                ArgType::Dst => &mut dsts,
                ArgType::Src | ArgType::Label | ArgType::Parameter => &mut args,
                ArgType::Modifier => match &arg.modifier_for {
                    Some(_) => &mut arg_mods,
                    None => &mut op_mods,
                },
            };
            bin.push(arg);
        }

        // Now sort arg_mods in their appropriate args
        // (Yes, I know the algorithm is potentially O(N*M), in this
        // case N should be <= 10 so I don't think it will ever be an
        // issue)
        for modifier in arg_mods.into_iter() {
            let parent = modifier.modifier_for.as_ref().unwrap();
            let (ident, idx) = match &parent {
                Expr::Path(ExprPath {
                    qself: None, path, ..
                }) => (path.require_ident()?.clone(), None),
                Expr::Index(ExprIndex { expr, index, .. }) => {
                    match (expr.as_ref(), index.as_ref()) {
                        (
                            Expr::Path(ExprPath {
                                qself: None, path, ..
                            }),
                            Expr::Lit(ExprLit {
                                lit: Lit::Int(i), ..
                            }),
                        ) => (
                            path.require_ident()?.clone(),
                            Some(i.base10_parse::<usize>()?),
                        ),
                        _ => {
                            return Err(syn::Error::new(
                                parent.span(),
                                "Cannot parse parent path",
                            ))
                        }
                    }
                }
                _ => {
                    return Err(syn::Error::new(
                        parent.span(),
                        "Cannot parse parent path",
                    ))
                }
            };
            let arg = args.iter_mut().find(|x| x.ident == ident);
            let Some(arg) = arg else {
                return Err(syn::Error::new(
                    ident.span(),
                    format!("Cannot find argument {}", ident),
                ));
            };
            let idx = match (idx, arg.array_len) {
                (Some(_), 0) => {
                    return Err(syn::Error::new(
                        ident.span(),
                        "Argument is not array",
                    ))
                }
                (None, 0) => 0,
                (Some(x), y) if x >= y => {
                    return Err(syn::Error::new(
                        ident.span(),
                        "Index is larger than array",
                    ))
                }
                (None, n) => n - 1, // assume last element
                (a, _) => a.unwrap_or(0),
            };

            arg.add_modifier(idx, modifier);
        }

        Ok([dsts, op_mods, args])
    }

    fn parse(
        data: &DataStruct,
        ident: &Ident,
        attrs: &[Attribute],
    ) -> syn::Result<Self> {
        let macro_args = match attrs.iter().find(|x|  x.path().is_ident("display_op")) {
            Some(attr) => attr.parse_args::<DisplayArgs>(),
            None => {
                ident.to_string()
                    .to_lowercase()
                    .strip_prefix("op")
                    .ok_or_else(|| syn::Error::new(Span::call_site(), "Cannot convert struct name, please use #[display_op(format = )]"))
                    .map(|x| DisplayArgs { format: LitStr::new(x, ident.span()) })
            }
        }?;
        let format = macro_args.format.value();

        let args = OpArgument::parse_all(data)?;
        let [dsts, modifiers, args] = Self::process_args(args)?;

        let (name, format) = match format.find(' ') {
            Some(i) => format.split_at(i),
            None => (format.as_str(), ""),
        };
        let name = LitStr::new(name, macro_args.format.span());

        let fmt_res = parse_custom_format(format)
            .map_err(|s| syn::Error::new(format.span(), s))?;

        let mut arg_order = Vec::new();
        let mut delimiters = Vec::new();
        if fmt_res.formats.is_empty() {
            let prefix = Cow::Borrowed(" ");
            let postfix = Cow::Borrowed("");
            for (argi, arg) in args.iter().enumerate() {
                for i in 0..arg.array_len.max(1) {
                    arg_order.push((argi, i));
                    delimiters.push((prefix.clone(), postfix.clone()));
                }
            }
        } else {
            let mut fmts = fmt_res.formats.iter().peekable();
            let mut tags = fmt_res.tags.into_iter();
            while let Some(fmt) = fmts.next() {
                // fmt = "{...}"
                let fmt = {
                    let mut c = fmt.chars();
                    c.next();
                    c.next_back();
                    c.as_str()
                };
                let (ident, indx) = parse_array_expr(fmt)
                    .map_err(|e| syn::Error::new(format.span(), e))?;
                let argidx = args
                    .iter()
                    .position(|x| x.ident == ident)
                    .ok_or_else(|| {
                        syn::Error::new(
                            format.span(),
                            format!("Cannot find ident {ident}"),
                        )
                    })?;
                // If {ident} where ident is array: put whole array.
                let indx = match (args[argidx].array_len, indx) {
                    (0, None) => 0,
                    (0, Some(_)) => return Err(syn::Error::new(format.span(), format!("Index for non-array field: {ident}"))),
                    (n, Some(i)) if i < n => i,
                    (_, None) => return Err(syn::Error::new(format.span(), format!("Field {ident} is an array, please specify each component"))),
                    (_, _) => return Err(syn::Error::new(format.span(), format!("Index out of bounds for ident {ident}"))),
                };
                if arg_order.contains(&(argidx, indx)) {
                    return Err(syn::Error::new(
                        format.span(),
                        format!("Entry duplicated {fmt}"),
                    ));
                }
                arg_order.push((argidx, indx));
                let is_last = fmts.peek().is_none();
                let prefix = tags
                    .next()
                    .expect("tags must be at least the same length as formats");
                let postfix = if is_last { tags.next() } else { None };
                delimiters.push((
                    prefix.into(),
                    postfix.unwrap_or(String::new()).into(),
                ));
            }
            assert!(tags.next().is_none());
        }

        let exp_len = args.iter().map(|x| x.array_len.max(1)).sum();
        if arg_order.len() != exp_len {
            return Err(syn::Error::new(
                format.span(),
                "Every argument must be in format!",
            ));
        }
        Ok(Instruction {
            name,
            ident: ident.clone(),
            dsts,
            modifiers,
            args,
            arg_order,
            delimiters,
        })
    }

    fn to_display_tokens(&self) -> TokenStream2 {
        let Instruction {
            name,
            ident,
            modifiers,
            args,
            arg_order,
            delimiters,
            ..
        } = self;

        let modifiers = modifiers.iter().flat_map(|x| {
            (0..(x.array_len.max(1))).map(|i| x.display_tokens("", "", i))
        });
        let args = arg_order.iter().zip(delimiters.iter()).map(
            |((modi, arri), (prefix, postfix))| {
                args[*modi].display_tokens(prefix, postfix, *arri)
            },
        );

        quote! {
            impl DisplayOp for #ident {
                fn fmt_op(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                    write!(f, #name)?;
                    #(#modifiers)*
                    #(#args)*

                    Ok(())
                }
            }
        }
    }

    fn to_parse_tokens(&self) -> TokenStream2 {
        let Instruction {
            name,
            ident,
            dsts,
            modifiers,
            args,
            arg_order,
            delimiters,
            ..
        } = self;

        let dst_types = dsts
            .iter()
            .flat_map(|x| (0..(x.array_len.max(1))).map(|_| &x.src_type))
            .map(|x| match x {
                Some(x) => quote! { DstType::#x },
                None => quote! { DstType::DEFAULT },
            });
        let dst_type_arr = quote! {
            &[#(#dst_types,)*]
        };
        let parse_dst = quote! {
            Dst::parse_list
        };

        let parse_mods = modifiers_to_parser_tokens(modifiers);
        let parse_args =
            parser_and(arg_order.iter().zip(delimiters.iter()).map(
                |((argi, arri), (prefix, postfix))| {
                    args[*argi].parse_tokens(prefix, postfix, *arri)
                },
            ));

        let parse_dst_destr = dsts.iter().flat_map(|x| {
            (0..(x.array_len.max(1))).map(|i| x.destructure_tokens(i))
        });
        let parse_dst_idents = dsts.iter().map(|x| x.list_tokens());
        let parse_mods_idents = modifiers.iter().map(|x| &x.ident);
        let parse_mods_destructure = modifiers_to_destructure_tokens(modifiers);
        let parse_arg_destr = arg_order
            .iter()
            .map(|(argi, i)| args[*argi].destructure_tokens(*i));
        let parse_arg_idents = args.iter().map(|x| x.list_tokens());
        let context = format!("In opcode {}", name.value());
        let x = quote! {

            #[cfg(test)]
            impl WithDefaultParser for #ident {
                fn parse<'a>(input: &'a str) -> PResult<'a, Self> {
                    use crate::parser as __p;
                    let dst_parser = #parse_dst;
                    let mod_parser = #parse_mods;
                    let arg_parser = #parse_args;

                    let complete = dst_parser.and(
                        __p::preceded_unique(
                            __p::whitespace.and(__p::tag(#name)),
                            mod_parser.and(arg_parser).add_context(|| #context)
                        )
                    );
                    complete.and_then_unrecoverable(|(dsts, (#parse_mods_destructure, (#(#parse_arg_destr,)*)))| {
                        let [#(#parse_dst_destr,)*] = Dst::validate_parsed(dsts, #dst_type_arr)?;
                        Ok(#ident {
                            #(#parse_dst_idents, )*
                            #(#parse_mods_idents, )*
                            #(#parse_arg_idents, )*
                        })
                    }).parse(input)
                }
            }
        };
        // eprintln!("{}", x);
        x
    }
}

pub fn derive_display_op(input: TokenStream) -> TokenStream {
    let DeriveInput {
        ident, data, attrs, ..
    } = parse_macro_input!(input);

    if let Data::Enum(e) = data {
        let mut fmt_dsts_cases = TokenStream2::new();
        let mut fmt_op_cases = TokenStream2::new();
        for v in e.variants {
            let case = v.ident;
            fmt_dsts_cases.extend(quote! {
                #ident::#case(x) => x.fmt_dsts(f),
            });
            fmt_op_cases.extend(quote! {
                #ident::#case(x) => x.fmt_op(f),
            });
        }
        quote! {
            impl DisplayOp for #ident {
                fn fmt_dsts(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                    match self {
                        #fmt_dsts_cases
                    }
                }

                fn fmt_op(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                    match self {
                        #fmt_op_cases
                    }
                }
            }
        }
        .into()
    } else if let Data::Struct(s) = data {
        // Missing:
        // - OpFSetP: is_trivial
        // - OpFSwzAdd: custom format
        // - OpDSetP: is_trivial
        // - OpISetP is_trivial
        // - OpLea if modifier add src(?)
        // - OpLeaX ^
        // - OpShf SRC modifier
        // - OpI2I ^
        // - OpMov quadlines
        // - OpPrmt custom format split array

        // TODO:
        // - modifier after SRC
        // - modifier add "."
        // - op_format for modifier
        // - AttrAccess

        let instr = match Instruction::parse(&s, &ident, &attrs) {
            Ok(x) => x,
            Err(x) => return x.into_compile_error().into(),
        };
        let display = instr.to_display_tokens();
        let parse = instr.to_parse_tokens();
        let q: TokenStream = quote! {
            #display
            #parse
        }
        .into();
        // eprintln!("{}", q.to_string());
        q
    } else {
        panic!("Cannot derive type");
    }
}

fn parse_array_expr(
    expr: &str,
) -> std::result::Result<(&str, Option<usize>), &'static str> {
    let arr_start = expr.find('[');
    let Some(arr_start) = arr_start else {
        return Ok((expr, None));
    };
    let ident = &expr[..arr_start];
    if !expr.ends_with(']') {
        return Err("Malformed array expression");
    }
    let num = &expr[arr_start + 1..expr.len() - 1];
    let num: usize = num.parse().map_err(|_| "Invalid number")?;
    Ok((ident, Some(num)))
}
