// Copyright © 2023 Collabora, Ltd.
// SPDX-License-Identifier: MIT

use std::collections::HashMap;
use std::iter;

use proc_macro2::{Span, TokenStream};
use syn::parse::{Parse, ParseStream};
use syn::spanned::Spanned;
use syn::{
    Attribute, DataStruct, Expr, ExprLit, Field, Ident, Lit, LitStr, Meta,
    Token, Type, TypeArray, TypePath,
};

use crate::utils::{fn_tuple_to_arr, parse_custom_format, RawArg};

const WS_CHARS: [char; 2] = [' ', '\t'];

#[derive(Default, Debug)]
struct ArgumentFormatArgs {
    addr: bool,
    addr_offset: Option<LitStr>,
    prefix: Option<LitStr>,
    default: Option<Expr>,
    formats: Vec<LitStr>,
    modifier_for: Option<Expr>,
    show_if: Option<Expr>,
}

impl Parse for ArgumentFormatArgs {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let mut args = ArgumentFormatArgs::default();

        let unhandled_err =
            |span: Span| syn::Error::new(span, "Unhandled argument");
        let unhandled_err_if = |pred, span| {
            if pred {
                Err(unhandled_err(span))
            } else {
                Ok(())
            }
        };

        for arg in
            syn::punctuated::Punctuated::<RawArg, Token![,]>::parse_terminated(
                input,
            )?
            .into_iter()
        {
            match arg {
                RawArg::Ident(x) if x == "addr" => {
                    unhandled_err_if(args.addr, x.span())?;
                    args.addr = true;
                }
                RawArg::Literal(fmt) => {
                    unhandled_err_if(args.formats.len() >= 2, fmt.span())?;
                    args.formats.push(fmt);
                }
                RawArg::Assign(d, offset) if d == "offset" => {
                    unhandled_err_if(args.addr_offset.is_some(), d.span())?;
                    args.addr_offset = Some(offset.into_lit_str()?)
                }
                RawArg::Assign(d, prefix) if d == "prefix" => {
                    unhandled_err_if(args.prefix.is_some(), d.span())?;
                    args.prefix = Some(prefix.into_lit_str()?)
                }
                RawArg::Assign(d, default) if d == "default" || d == "def" => {
                    unhandled_err_if(args.default.is_some(), d.span())?;
                    args.default = Some(default.into_expr())
                }
                RawArg::Assign(d, modifier_for) if d == "at" => {
                    unhandled_err_if(args.modifier_for.is_some(), d.span())?;
                    args.modifier_for = Some(modifier_for.into_expr())
                }
                RawArg::Assign(d, show_if) if d == "show_if" => {
                    unhandled_err_if(args.show_if.is_some(), d.span())?;
                    args.show_if = Some(show_if.into_expr())
                }
                x => Err(unhandled_err(x.span()))?,
            }
        }

        Ok(args)
    }
}

#[derive(Debug)]
pub enum ArgumentFormat {
    Plain,
    Addr {
        offset: Option<Ident>,
    },
    Custom {
        fmt: String,
        prefix: String,
        postfix: String,
    },
    Bool {
        name_true: LitStr,
        name_false: Option<LitStr>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArgType {
    Src,
    Dst,
    Label,
    Parameter,
    Modifier,
}

/// Tracks sources or dests of instructions as Src, Dst and Target
/// Sources can also be arrays of static size
#[derive(Debug)]
pub struct OpArgument {
    pub ident: Ident,
    pub ty: ArgType,
    /// Src index from the start
    /// for arrays it's the index of the first element
    pub src_type: Option<Type>,
    pub array_len: usize,
    pub prefix: String,
    pub format: ArgumentFormat,
    pub default: Option<Expr>,
    /// Modifiers for this argument
    /// (these MUST be modifiers, this field in modifiers must be empty)
    pub modifiers: HashMap<usize, Vec<OpArgument>>,
    /// Field only for modifiers to change their position in the format.
    pub modifier_for: Option<Expr>,
    /// If this expression is present, the argument is only shown if it
    /// passes this expression, it's a more powerful version of "default".
    /// For parsing, this is ignored.
    pub show_if: Option<Expr>,
}

impl OpArgument {
    fn is_optional(&self) -> bool {
        self.default.is_some()
            || matches!(
                self.format,
                ArgumentFormat::Bool {
                    name_false: None,
                    ..
                }
            )
    }

    fn search_attr(
        field: &Field,
        expected_ty: Option<ArgType>,
    ) -> syn::Result<Option<Attribute>> {
        let mut attrs = field.attrs.iter().filter(|x| {
            let p = x.path();
            p.is_ident("parameter")
                || p.is_ident("op_format")
                || p.is_ident("modifier")
        });

        let check_attr = |attr: &Attribute| {
            let p = attr.path();
            match expected_ty {
                Some(ArgType::Src) | Some(ArgType::Label) | Some(ArgType::Dst) if !p.is_ident("op_format") => return Err(syn::Error::new(attr.span(), "Unexpected attribute, type can only have op_format")),
                None if p.is_ident("op_format") => return Err(syn::Error::new(attr.span(), "Unexpected attribute, type can only be modifier or parameter")),
                _ => {},
            }
            Ok(())
        };

        let Some(first_attr) = attrs.next() else {
            return Ok(None);
        };
        let err = check_attr(first_attr).err();
        let err = err
            .into_iter()
            .chain(attrs.map(|x| {
                check_attr(x).err().unwrap_or_else(|| {
                    syn::Error::new(
                        x.span(),
                        "Must only have 1 format attribute!",
                    )
                })
            }))
            .reduce(|mut a, b| {
                a.combine(b);
                a
            });
        if let Some(err) = err {
            return Err(err);
        }

        Ok(Some(first_attr.clone()))
    }

    fn parse_field(field: &Field) -> syn::Result<Option<Self>> {
        let (array_len, rty) = match &field.ty {
            Type::Array(TypeArray {
                elem,
                len:
                    Expr::Lit(ExprLit {
                        lit: Lit::Int(len), ..
                    }),
                ..
            }) => (len.base10_parse()?, elem.as_ref()),
            x => (0usize, x),
        };
        let ty = match rty {
            Type::Path(TypePath { qself: None, path }) => path,
            _ => return Ok(None),
        };
        let ty = match ty {
            x if x.is_ident("Src") => Some(ArgType::Src),
            x if x.is_ident("Label") => Some(ArgType::Label),
            x if x.is_ident("Dst") => Some(ArgType::Dst),
            _ => None,
        };

        let attr = Self::search_attr(field, ty)?;
        let mut args = match &attr {
            Some(Attribute {
                meta: Meta::Path(_),
                ..
            }) => ArgumentFormatArgs::default(),
            Some(x) => x.parse_args()?,
            // Parameters and Modifiers must be specified manually
            None if ty.is_none() => return Ok(None),
            None => ArgumentFormatArgs::default(),
        };

        let default = args.default.take();

        let ty = match ty {
            Some(x) => x,
            None => {
                let attr = attr.unwrap();
                if attr.path().is_ident("parameter") {
                    ArgType::Parameter
                } else if attr.path().is_ident("modifier") {
                    ArgType::Modifier
                } else {
                    unreachable!("Invalid attribute matched");
                }
            }
        };

        let src_type = match ty {
            ArgType::Src => field
                .attrs
                .iter()
                .find(|x| x.path().is_ident("src_type"))
                .map(|x| x.parse_args::<Type>())
                .transpose()?,
            ArgType::Dst => field
                .attrs
                .iter()
                .find(|x| x.path().is_ident("dst_type"))
                .map(|x| x.parse_args::<Type>())
                .transpose()?,
            ArgType::Parameter | ArgType::Modifier => Some(rty.clone()),
            ArgType::Label => None,
        };

        let src_prefix =
            args.prefix.map(|x| x.value()).unwrap_or_else(|| "".into());
        let format = if args.addr {
            if !matches!(ty, ArgType::Src) {
                return Err(syn::Error::new(
                    field.span(),
                    "Only Src types can have addr formatting!",
                ));
            }
            ArgumentFormat::Addr {
                offset: args
                    .addr_offset
                    .map(|x| Ident::new(&x.value(), x.span())),
            }
        } else if ty == ArgType::Modifier
            && src_type.as_ref().map(type_is_bool).unwrap_or(false)
        {
            // Bools
            let mut fmts = args.formats.drain(..);
            let name_true = fmts.next().unwrap_or_else(|| {
                let ident = field.ident.as_ref().unwrap();
                let fname = ident.to_string();
                LitStr::new(&format!(".{fname}"), ident.span())
            });
            let name_false = fmts.next();

            ArgumentFormat::Bool {
                name_true,
                name_false,
            }
        } else if let Some(fmt) = args.formats.pop() {
            if let Some(fmt2) = args.formats.pop() {
                return Err(syn::Error::new(
                    fmt2.span(),
                    "Too many format arguments",
                ));
            }
            let res = parse_custom_format(&fmt.value())
                .map_err(|x| syn::Error::new(fmt.span(), x))?;
            if res.formats.len() != 1 {
                return Err(syn::Error::new(
                    fmt.span(),
                    "No print group found in format string",
                ));
            }
            // tag0 format0 tag1
            let mut tags = res.tags.into_iter();
            ArgumentFormat::Custom {
                fmt: res.formats.into_iter().next().unwrap(),
                prefix: tags.next().unwrap(),
                postfix: tags.next().unwrap_or(String::default()),
            }
        } else {
            ArgumentFormat::Plain
        };

        if let Some(parent) = &args.modifier_for {
            if !matches!(ty, ArgType::Modifier) {
                return Err(syn::Error::new(
                    parent.span(),
                    "This argument is not a modifier",
                ));
            }
        }

        if let Some(expr) = &args.show_if {
            if default.is_none() {
                return Err(syn::Error::new(expr.span(), "hidable arguments must have a default variable otherwise they will not be parsable"));
            }
        }

        if default.is_some() {
            assert!(
                !matches!(format, ArgumentFormat::Addr { .. }),
                "Not yet impl"
            );
        }

        Ok(Some(OpArgument {
            ident: field.ident.as_ref().unwrap().clone(),
            ty,
            src_type,
            array_len,
            prefix: src_prefix,
            format,
            default,
            modifiers: HashMap::new(),
            modifier_for: args.modifier_for,
            show_if: args.show_if,
        }))
    }

    pub fn parse_all(data: &DataStruct) -> syn::Result<Vec<Self>> {
        data.fields
            .iter()
            .filter_map(|x| Self::parse_field(x).transpose())
            .collect()
    }

    pub fn add_modifier(&mut self, idx: usize, arg: OpArgument) {
        assert!(matches!(arg.ty, ArgType::Modifier));
        assert!(!matches!(self.ty, ArgType::Modifier));
        assert!(idx < self.array_len.max(1));

        self.modifiers.entry(idx).or_default().push(arg);
    }

    fn get_modifiers(&self, idx: usize) -> &[OpArgument] {
        self.modifiers
            .get(&idx)
            .map(|x| x.as_slice())
            .unwrap_or(&[])
    }

    pub fn display_tokens(
        &self,
        fmt_prefix: &str,
        fmt_postfix: &str,
        arr_index: usize,
    ) -> TokenStream {
        let ident = &self.ident;
        assert!(self.ty != ArgType::Dst, "Cannot format Dsts");
        let self_ident = match self.array_len {
            0 => {
                assert!(arr_index == 0);
                quote! { self.#ident }
            }
            _n => {
                quote! { self.#ident[#arr_index] }
            }
        };

        let arg = match &self.format {
            ArgumentFormat::Plain | ArgumentFormat::Custom { .. } => {
                quote!( #self_ident )
            }
            ArgumentFormat::Bool {
                name_true,
                name_false: None,
            } => {
                quote! { if #self_ident { #name_true } else { "" } }
            }
            ArgumentFormat::Bool {
                name_true,
                name_false,
            } => {
                quote! { if #self_ident { #name_true } else { #name_false } }
            }
            ArgumentFormat::Addr { offset: None } => {
                quote! { FmtAddr { src: #self_ident, off: 0 } }
            }
            ArgumentFormat::Addr { offset: Some(off) } => {
                quote! { FmtAddr { src: #self_ident, off: self.#off.try_into().expect("Offset too large") }}
            }
        };
        let arg_prefix = &self.prefix;
        let fstr = match &self.format {
            ArgumentFormat::Custom {
                fmt,
                prefix,
                postfix,
            } => {
                let prefix = prefix.replace("{", "{{").replace("}", "}}");
                let postfix = postfix.replace("{", "{{").replace("}", "}}");
                format!("{fmt_prefix}{arg_prefix}{prefix}{fmt}{postfix}{fmt_postfix}")
            }
            _ => format!("{fmt_prefix}{arg_prefix}{{}}{fmt_postfix}"),
        };
        let mods = self.get_modifiers(arr_index).iter().flat_map(|x| {
            (0..x.array_len.max(1)).map(|i| x.display_tokens("", "", i))
        });
        if let Some(show_if) = &self.show_if {
            quote! {
                if #show_if {
                    write!(f, #fstr, #arg)?;
                    #(#mods)*
                }
            }
        } else if let Some(d) = &self.default {
            quote! {
                if #self_ident != #d {
                    write!(f, #fstr, #arg)?;
                    #(#mods)*
                }
            }
        } else {
            quote! {
                write!(f, #fstr, #arg)?;
                #(#mods)*
            }
        }
    }

    fn parse_tokens_no_default(
        &self,
        fmt_prefix: &str,
        fmt_postfix: &str,
    ) -> TokenStream {
        let src_type = &self.src_type;
        let mut prefix_accounted = false;

        let plain_parser = |ty: ArgType| match ty {
            ArgType::Src => {
                let src_type = src_type
                    .as_ref()
                    .map(|x| quote! { SrcType::#x })
                    .unwrap_or_else(|| {
                        quote! { SrcType::DEFAULT }
                    });
                quote! {
                    Src::parse(#src_type)
                }
            }
            ArgType::Dst => quote! {
                Dst::parse
            },
            ArgType::Label => quote! {
                Label::parse
            },
            ArgType::Parameter => quote! {
                #src_type::parse
            },
            ArgType::Modifier => quote! {
                // Only for non-bool modifiers
                // bool modifiers have non-plain format
                #src_type::parse
            },
        };

        let arg = match (&self.ty, &self.format) {
            (ty, ArgumentFormat::Plain) => plain_parser(*ty),
            (
                _,
                ArgumentFormat::Bool {
                    name_true,
                    name_false: None,
                },
            ) => quote! {
                __p::tag(#name_true).map(|_| ())
            },
            (
                _,
                ArgumentFormat::Bool {
                    name_true,
                    name_false: Some(name_false),
                },
            ) => quote! {
                __p::tag(#name_true).map(|_| true).or(
                    __p::tag(#name_false).map(|_| false)
                )
            },
            (
                ty,
                ArgumentFormat::Custom {
                    prefix, postfix, ..
                },
            ) => {
                let prefix = format!("{}{}{}", fmt_prefix, self.prefix, prefix);
                prefix_accounted = true;
                let plain = plain_parser(*ty);
                maybe_delimited(&prefix, plain, postfix)
            }
            (ArgType::Src, ArgumentFormat::Addr { offset: None }) => {
                quote! { FmtAddr::parse }
            },
            (ArgType::Src, ArgumentFormat::Addr { offset: Some(_) }) => {
                quote! { FmtAddr::parse.and_then(|FmtAddr { src, off }| Ok((src, off.try_into().map_err(|_| "Offset too large")?))) }
            },
            (ty, fmt) => {
                panic!("Unknown type-format combination! {ty:?} {fmt:?}")
            }
        };

        if !(prefix_accounted
            || (fmt_prefix.is_empty()
                && self.prefix.is_empty()
                && fmt_postfix.is_empty()))
        {
            maybe_delimited(
                &format!("{}{}", fmt_prefix, self.prefix),
                arg,
                fmt_postfix,
            )
        } else {
            arg
        }
    }

    /// Must transform Optional<T> into T
    /// This produces ? tokens ONLY IF the source type has no default val
    /// (read as: if self.is_optional() => cannot return err )
    pub fn parse_tokens_remove_optional(&self, base: &Ident) -> TokenStream {
        assert!(
            self.array_len == 0 || !self.is_optional(),
            "Optional arrays not implemented yet"
        );
        match (&self.default, &self.format) {
            (Some(def), _) => {
                quote! {
                    #base.unwrap_or_else(|| #def)
                }
            }
            (
                None,
                ArgumentFormat::Bool {
                    name_false: None, ..
                },
            ) => {
                quote! {
                    #base.is_some()
                }
            }
            (None, _) => {
                let err_str = match &self.format {
                    ArgumentFormat::Bool {
                        name_true,
                        name_false: Some(name_false),
                    } => format!(
                        "Missing {} or {}",
                        name_true.value(),
                        name_false.value()
                    ),
                    _ => format!("Missing {} modifier", self.ident),
                };
                quote! {
                    #base.ok_or(__p::ErrorKind::CustomErr(#err_str.into()))?
                }
            }
        }
    }

    pub fn parse_tokens(
        &self,
        fmt_prefix: &str,
        fmt_postfix: &str,
        arr_idx: usize,
    ) -> TokenStream {
        // fmt_prefix is prefix before the argument
        // self.prefix is prefix in the argument
        // if self.optional, self.prefix is in the optional, fmt_prefix is outside
        let (prefix, postfix) = if self.is_optional() {
            ("", "")
        } else {
            (fmt_prefix, fmt_postfix)
        };

        let mut arg = self.parse_tokens_no_default(prefix, postfix);

        if self.is_optional() {
            // Cannot produce errors (don't need and_then)
            let remopt = self.parse_tokens_remove_optional(&format_ident!("x"));
            arg = quote! {
                #arg.opt().map(|x| #remopt)
            }
        };

        let arg_mods = self.get_modifiers(arr_idx);
        if !arg_mods.is_empty() {
            assert!(!self.is_optional());
            let mods = modifiers_to_parser_tokens(arg_mods);
            arg = quote! { (#arg, #mods).and() };
        }

        if self.is_optional() {
            maybe_delimited(fmt_prefix, arg, fmt_postfix)
        } else {
            arg
        }
    }

    pub fn destructure_tokens(&self, arr_idx: usize) -> TokenStream {
        let ident = &self.ident;
        let mut tokens = match (self.array_len, &self.format) {
            (0, ArgumentFormat::Addr { offset: None }) => {
                quote! { FmtAddr { src: #ident, .. } }
            }
            (0, ArgumentFormat::Addr { offset: Some(off) }) => {
                quote! { (#ident, #off) }
            }
            (0, _) => quote! { #ident },
            (_n, _) => {
                let identx = format_ident!("{ident}{arr_idx}");
                quote! { #identx }
            }
        };
        let arg_mods = self.get_modifiers(arr_idx);
        if !arg_mods.is_empty() {
            assert!(!self.is_optional());
            let mods = modifiers_to_destructure_tokens(arg_mods);
            tokens = quote! { (#tokens, #mods) };
        }
        tokens
    }

    pub fn list_tokens(&self) -> TokenStream {
        let ident = &self.ident;
        let mut tokens = match (self.array_len, &self.format) {
            (0, ArgumentFormat::Addr { offset: None }) => quote! { #ident },
            (0, ArgumentFormat::Addr { offset: Some(off) }) => {
                quote! { #ident,  #off }
            }
            (0, _) => quote! { #ident },
            (n, ArgumentFormat::Addr { .. }) => {
                panic!("Unsupported array format: {n} Addr")
            }
            (n, _) => {
                let ids = (0..n).map(|i| format_ident!("{ident}{i}"));
                quote! {
                    #ident: [#(#ids),*]
                }
            }
        };
        let mut mods = self
            .modifiers
            .values()
            .flat_map(|x| x.iter())
            .map(|x| x.list_tokens())
            .peekable();
        if mods.peek().is_some() {
            let all = iter::once(tokens).chain(mods);
            tokens = quote! {
                #(#all),*
            }
        }
        tokens
    }
}

pub fn modifiers_to_parser_tokens(mods: &[OpArgument]) -> TokenStream {
    // Anatomy of a parser
    // 1 Parser creation: create the parser that will match the input text
    // 2 OptionalPermutation(all mods): parser that matches any permutation of the parsers
    // 3 Result destructuring: destructure the results of parsing the permutations into Option<R> where R is the result
    // 4 Result processing: Transform the result from Option<R> to the real modifier
    // 5 Object creation
    if mods.is_empty() {
        return quote! { () };
    }

    let parser_tokens = mods.iter().map(|x| {
        let array_len = x.array_len;

        // THERE MUST BE NO OPTIONAL PARSERS!
        // Optional parsers break OptionalPermutation
        let single_tokens = x.parse_tokens_no_default("", "");
        let t = match array_len {
            0 => single_tokens,
            n => {
                let ts = iter::repeat(single_tokens).take(n);
                let map_fn = fn_tuple_to_arr(n);
                quote! {
                    (#(#ts),*).and().map(#map_fn)
                }
            }
        };
        t as TokenStream
    });

    match mods.len() {
        1 => {
            if mods[0].is_optional() {
                let remove_opt =
                    mods[0].parse_tokens_remove_optional(&format_ident!("x"));
                quote! { #(#parser_tokens)*.opt().map(|x| #remove_opt) }
            } else {
                quote! { #(#parser_tokens)* }
            }
        }
        _ => {
            let destructure = modifiers_to_destructure_tokens(mods);
            let map_tokens = mods
                .iter()
                .map(|x| x.parse_tokens_remove_optional(&x.ident));
            quote! {
                __p::OptionalPermutation((#(#parser_tokens,)* )).and_then(move |#destructure| {
                    Ok((#(#map_tokens), *))
                })
            }
        }
    }
}

pub fn modifiers_to_destructure_tokens(mods: &[OpArgument]) -> TokenStream {
    let tokens = mods.iter().map(|x| &x.ident);
    match mods.len() {
        0 => quote! { () },
        1 => quote! { #(#tokens)* },
        _ => quote! { (#(#tokens),*) },
    }
}

fn type_is_bool(ty: &Type) -> bool {
    matches!(ty, Type::Path(TypePath {
        qself: None,
        path,
        ..
    }) if path.is_ident("bool"))
}

fn only_ws(data: &str) -> bool {
    data.chars().all(|c| WS_CHARS.contains(&c))
}

fn maybe_delimited(
    prefix: &str,
    parser: TokenStream,
    postfix: &str,
) -> TokenStream {
    match (prefix, postfix) {
        ("", "") => parser,
        ("", a) => {
            let after = maybe_fuzzy(a);
            quote! { __p::terminated(#parser, #after)}
        }
        (a, "") => {
            let before = maybe_fuzzy(a);
            quote! { __p::preceded(#before, #parser)}
        }
        (a, b) if only_ws(a) && only_ws(b) => quote! { #parser.ws() },
        (a, b) => {
            let a = maybe_fuzzy(a);
            let b = maybe_fuzzy(b);
            quote! { __p::delimited(#a, #parser, #b) }
        }
    }
}

fn maybe_fuzzy(data: &str) -> TokenStream {
    if only_ws(data) {
        quote! {
            __p::whitespace
        }
    } else if data.contains(WS_CHARS) {
        quote! {
            __p::fuzzy_tag(#data)
        }
    } else {
        quote! {
            __p::tag(#data)
        }
    }
}
