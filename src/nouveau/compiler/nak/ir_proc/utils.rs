use proc_macro2::{Span, TokenStream};
use syn::spanned::Spanned;
use syn::*;

pub fn fn_tuple_to_arr(len: usize) -> TokenStream {
    let alphabet = "abcdefghijklmnopqrstuxyvz";
    assert!(alphabet.len() >= len, "too many values to convert");
    let names1 = alphabet[0..len].chars().map(|x| format_ident!("{}", x));
    let names2 = names1.clone();

    quote! {
        |(#(#names1,)*)| [#(#names2,)*]
    }
}

pub struct AssignExpr(pub Expr);

impl AssignExpr {
    pub fn into_lit_str(self) -> syn::Result<LitStr> {
        match self.0 {
            Expr::Lit(ExprLit {
                lit: Lit::Str(val), ..
            }) => Ok(val),
            _ => Err(syn::Error::new(self.0.span(), "Expected string literal")),
        }
    }

    pub fn into_expr(self) -> Expr {
        self.0
    }
}

pub enum RawArg {
    Ident(Ident),
    Literal(LitStr),
    Assign(Ident, AssignExpr),
}

impl RawArg {
    pub fn span(&self) -> Span {
        match self {
            RawArg::Literal(x) => x.span(),
            RawArg::Ident(x) | RawArg::Assign(x, _) => x.span(),
        }
    }
}

impl syn::parse::Parse for RawArg {
    fn parse(input: syn::parse::ParseStream) -> syn::Result<Self> {
        if input.peek(syn::LitStr) {
            return Ok(RawArg::Literal(input.parse()?));
        }
        let ident = input.parse()?;
        if !input.peek(Token![=]) {
            return Ok(RawArg::Ident(ident));
        }
        input.parse::<Token![=]>()?;
        let val = input.parse::<Expr>()?;
        Ok(RawArg::Assign(ident, AssignExpr(val)))
    }
}

#[derive(Debug)]
pub struct DisplayArgs {
    pub format: LitStr,
}

impl syn::parse::Parse for DisplayArgs {
    fn parse(input: syn::parse::ParseStream) -> syn::Result<Self> {
        let mut format = None;

        for arg in
            syn::punctuated::Punctuated::<RawArg, Token![,]>::parse_terminated(
                input,
            )?
            .into_iter()
        {
            match arg {
                RawArg::Assign(f, fmt) if f == "format" => {
                    format = Some(fmt.into_lit_str()?);
                }
                x => {
                    return Err(syn::Error::new(x.span(), "Unhandled argument"))
                }
            }
        }
        if format.is_none() {
            return Err(input.error("Cannot find format"));
        }

        Ok(DisplayArgs {
            format: format.unwrap(),
        })
    }
}

pub struct FormatResult {
    pub tags: Vec<String>,
    pub formats: Vec<String>,
}

pub fn parse_custom_format(
    fmt: &str,
) -> std::result::Result<FormatResult, &'static str> {
    // Format should be "A{}B"
    // where: A and C can contain {{ or }} (escaped brackets)

    // Equivalent to the regex ^(?:\{\{|[^{])*(\{[^{}]*\}) compiled by hand
    // (don't want to include the whole regex crate just for this)
    // Fortunately it compiles down to only three states
    enum State {
        Zero,  // Outside of group
        Phar,  // Parsed {, may be either an escape {{ or a print group {}
        Group, // We are definitely inside a group,
    }
    let mut state: State = State::Zero;
    let mut start_group_idx = 0usize;
    let mut tag_start = 0usize;

    let mut tags = Vec::new();
    let mut formats = Vec::new();

    let unformat = |x: &str| x.replace("{{", "{").replace("}}", "}");

    let mut end_group = |start: usize,
                         end: usize|
     -> std::result::Result<State, &'static str> {
        tags.push(unformat(&fmt[tag_start..start]));
        formats.push(fmt[start..end].to_string());
        tag_start = end;
        Ok(State::Zero)
    };

    for (idx, c) in fmt.char_indices() {
        use State::*;
        state = match (state, c) {
            (Zero, '{') => {
                start_group_idx = idx;
                Phar
            }
            (Zero, _) => Zero,
            (Phar, '{') => Zero, // Escaped
            (Phar, '}') => end_group(start_group_idx, idx + c.len_utf8())?, // Group finished!
            (Phar, _) => Group,
            (Group, '{') => return Err("Cannot nest prints"),
            (Group, '}') => end_group(start_group_idx, idx + c.len_utf8())?,
            (Group, _) => Group,
        };
    }
    if !matches!(state, State::Zero) {
        return Err("Invalid format, (missing escape end?)");
    }
    if tag_start != fmt.len() {
        // We need to push the part AFTER the last fmt group
        tags.push(unformat(&fmt[tag_start..]));
    }
    Ok(FormatResult { tags, formats })
}
