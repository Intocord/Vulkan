use std::{borrow::Cow, fmt::Display, num::ParseIntError};

// This "library" is similar to "nom" with some ideas stolen from
// "nom-supreme" and other libraries.
// many, many0, many1 and separated_list are not present and are replaced
// with many_till and separated_list_till, they should perform
// the same thing but be much easier to work with for errors.

pub type PResult<'a, O> = std::result::Result<(&'a str, O), ParseError<'a>>;

pub const COLOR_RESET: &str = "\x1b[m";
pub const COLOR_RED: &str = "\x1b[38;5;1m";
pub const COLOR_PURPLE: &str = "\x1b[35;5;1m";

#[derive(Debug)]
pub enum ErrorKind {
    CustomErr(Cow<'static, str>),
    Expected(&'static str),
    OneOf(&'static str),
    ParseIntError(ParseIntError),
    EndOfInput,
    ExpectedEndOfInput,
}

impl<T> From<T> for ErrorKind
where
    T: Into<Cow<'static, str>>,
{
    fn from(value: T) -> Self {
        ErrorKind::CustomErr(value.into())
    }
}

#[derive(Debug)]
pub struct ParseError<'a> {
    pub input: &'a str,
    pub reason: ErrorKind,
    pub context: Vec<Cow<'static, str>>,
    pub is_unrecoverable: bool,
}

impl<'a> ParseError<'a> {
    pub fn new(input: &'a str, reason: ErrorKind) -> Self {
        ParseError {
            input,
            reason,
            context: Vec::new(),
            is_unrecoverable: false,
        }
    }

    pub fn add_context<T>(&mut self, ctx: T)
    where
        T: Into<Cow<'static, str>>,
    {
        self.context.push(ctx.into());
    }

    #[allow(dead_code)] // Used in tests
    pub fn with_full_text(self, text: &'a str) -> ContextParseError<'a> {
        ContextParseError {
            error: self,
            full_text: text,
        }
    }
}

pub struct ContextParseError<'a> {
    pub error: ParseError<'a>,
    pub full_text: &'a str,
}

impl<'a> Display for ContextParseError<'a> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let err = &self.error;
        let full_input = self.full_text;
        let idx = find_subslice_offset(full_input, err.input)
            .expect("Invalid substr");

        let linei = full_input[0..idx].chars().filter(|c| *c == '\n').count();
        let line = full_input.lines().nth(linei).unwrap();
        let col_idx = find_subslice_offset(full_input, line).unwrap();
        let coli = full_input[col_idx..idx].chars().count();

        let lineis = format!("{linei} ");
        let prefix = format!(
            "{}{COLOR_PURPLE}|{COLOR_RESET}",
            " ".repeat(lineis.chars().count())
        );
        writeln!(f, "{COLOR_PURPLE}line: {linei}\tcol: {coli}{COLOR_RESET}")?;
        writeln!(f, "{COLOR_PURPLE}{lineis}|{COLOR_RESET} {line}")?;
        writeln!(f, "{prefix} {}{COLOR_RED}^{COLOR_RESET}", " ".repeat(coli))?;
        write!(f, "{prefix} {COLOR_RED}")?;
        match &err.reason {
            ErrorKind::CustomErr(reason) => write!(f, "{reason}")?,
            ErrorKind::Expected(e) => write!(f, "Expected tag \"{e}\"")?,
            ErrorKind::OneOf(c) => {
                write!(f, "Expecting one of these characters: '{c}'")?
            }
            ErrorKind::ParseIntError(e) => {
                write!(f, "Error while parsing int: {e}")?
            }
            ErrorKind::EndOfInput => write!(f, "Unexpected Enf of Input")?,
            ErrorKind::ExpectedEndOfInput => {
                write!(f, "No other tokens expected")?
            }
        }
        writeln!(f, "{COLOR_RESET}")?;

        for c in err.context.iter() {
            writeln!(f, "{prefix} - {c}")?;
        }
        Ok(())
    }
}

fn find_subslice_offset(full: &str, sub: &str) -> Option<usize> {
    if full.len() == 0 {
        return Some(0);
    }
    let full_ptr = full.as_ptr() as usize;
    let inner_ptr = sub.as_ptr() as usize;
    let idx = inner_ptr.checked_sub(full_ptr)?;
    if !full.is_char_boundary(idx) {
        return None;
    }
    return Some(idx);
}

/// A parser takes in input a string, parses something
/// and returns a tuple containing the remaining data and the
/// parsed object (Parser::O)
///
/// Parsers can fail if the input string cannot be parsed into
/// the expected object, when they do, they return a ParseError
/// object describing the failure.
///
/// Parsers can be joined by using the .and construct, p1.and(p2)
/// would crate a parser that calls p1 first, then p2, returning
/// both the parsed objects. If one of the parsers returns an error
/// the parser returns the error.
///
/// Alternatives can be constructed using the .or construct, p1.or(p2)
/// Will try the parser p1 and, if it fails to parse the content,
/// it will parse the same original text with parser p2.
/// Obviously both parsers must parse the same type of object.
///
/// Errors are recoverable (backtrackable) by default, eg. if a parser
/// fails to parse an object a father parser can try to use other parsers.
/// This can be managed with the `is_unrecoverable` option in ParseError.
///
/// Parsers are inherently single functions, so it is possible to only
/// write even basic constructs with `impl FnMut`. Most constructs have
/// been written with structures and explicit trait impls to help compiler
/// performance as composition of impl trait is currently not handled
/// efficiently: https://github.com/rust-lang/rust/issues/137636
pub trait Parser<'a>: Sized {
    type O;

    fn parse(&self, input: &'a str) -> PResult<'a, Self::O>;

    fn or<B: Parser<'a, O = Self::O>>(self, other: B) -> ParseOr<(Self, B)> {
        ParseOr((self, other))
    }

    fn and<B: Parser<'a>>(self, other: B) -> ParseAnd<(Self, B)> {
        ParseAnd((self, other))
    }

    fn and_then<R>(
        self,
        map: impl Fn(Self::O) -> Result<R, ErrorKind>,
    ) -> impl Fn(&'a str) -> PResult<'a, R> {
        move |input| {
            let (remaining, parsed) = self.parse(input)?;
            let parsed = map(parsed).map_err(|e| ParseError::new(input, e))?;
            Ok((remaining, parsed))
        }
    }

    fn and_then_unrecoverable<R>(
        self,
        map: impl Fn(Self::O) -> Result<R, ErrorKind>,
    ) -> impl Fn(&'a str) -> PResult<'a, R> {
        move |input| {
            let (remaining, parsed) = self.parse(input)?;
            let parsed = map(parsed).map_err(|e| {
                let mut e = ParseError::new(input, e);
                e.is_unrecoverable = true;
                e
            })?;
            Ok((remaining, parsed))
        }
    }

    fn map<R>(
        self,
        fun: impl Fn(Self::O) -> R,
    ) -> impl Fn(&'a str) -> PResult<'a, R> {
        move |input| match self.parse(input) {
            Ok((rem, data)) => Ok((rem, fun(data))),
            Err(x) => Err(x),
        }
    }

    fn repeat<const N: usize>(
        self,
    ) -> impl Fn(&'a str) -> PResult<'a, [Self::O; N]> {
        move |mut input| {
            let mut arr = Vec::with_capacity(N);
            for _ in 0..N {
                let (rest, x) = self.parse(input)?;
                arr.push(x);
                input = rest;
            }
            Ok((input, arr.try_into().map_err(|_| ()).unwrap()))
        }
    }

    fn opt(self) -> impl Fn(&'a str) -> PResult<'a, Option<Self::O>> {
        move |input| match self.parse(input) {
            Ok((rem, data)) => Ok((rem, Some(data))),
            Err(x) if x.is_unrecoverable => Err(x),
            Err(_) => Ok((input, None)),
        }
    }

    fn ws(self) -> impl Fn(&'a str) -> PResult<'a, Self::O> {
        delimited(whitespace, self, whitespace)
    }

    fn mark_unrecoverable(self) -> impl Fn(&'a str) -> PResult<'a, Self::O> {
        move |input| match self.parse(input) {
            Ok(x) => Ok(x),
            Err(mut x) => {
                x.is_unrecoverable = true;
                Err(x)
            }
        }
    }

    fn add_context<T>(
        self,
        ctx: impl Fn() -> T,
    ) -> impl Fn(&'a str) -> PResult<'a, Self::O>
    where
        T: Into<Cow<'static, str>>,
    {
        move |input| match self.parse(input) {
            Ok(x) => Ok(x),
            Err(mut x) => {
                x.add_context(ctx());
                Err(x)
            }
        }
    }
}

impl<'a, B, T> Parser<'a> for T
where
    T: Fn(&'a str) -> PResult<'a, B>,
{
    type O = B;

    fn parse(&self, input: &'a str) -> PResult<'a, Self::O> {
        self(input)
    }
}

impl<'a> Parser<'a> for () {
    type O = ();

    fn parse(&self, input: &'a str) -> PResult<'a, Self::O> {
        Ok((input, ()))
    }
}

pub trait WithDefaultParser: Sized {
    fn parse(input: &str) -> PResult<'_, Self>;
}

pub struct AndParser<A, B>(A, B);

impl<'a, A, B> Parser<'a> for AndParser<A, B>
where
    A: Parser<'a>,
    B: Parser<'a>,
{
    type O = (A::O, B::O);

    fn parse(&self, input: &'a str) -> PResult<'a, Self::O> {
        let (input, x) = self.0.parse(input)?;
        let (input, y) = self.1.parse(input)?;

        Ok((input, (x, y)))
    }
}

pub fn take_while<'a>(
    f: impl Fn(char) -> bool,
) -> impl Fn(&'a str) -> PResult<'a, &'a str> {
    move |input: &'a str| {
        let boundary = input.char_indices().find(|(_, x)| !f(*x));
        let split_idx = match boundary {
            Some(x) => x.0,
            None => input.len(),
        };
        let (captured, rest) = input.split_at(split_idx);
        Ok((rest, captured))
    }
}

pub fn take_while1<'a>(
    f: impl Fn(char) -> bool,
) -> impl Fn(&'a str) -> PResult<'a, &'a str> {
    let parser = take_while(f);
    move |input: &'a str| match parser.parse(input) {
        Ok((_r, m)) if m.len() == 0 => Err(ParseError::new(
            input,
            ErrorKind::Expected("take_while1 failed"),
        )),
        x => x,
    }
}

pub fn tag<'a>(tag: &'static str) -> impl Fn(&'a str) -> PResult<'a, &'a str> {
    move |input| {
        if !input.starts_with(tag) {
            return Err(ParseError::new(input, ErrorKind::Expected(tag)));
        }
        let (matched, rest) = input.split_at(tag.len());
        Ok((rest, matched))
    }
}

pub fn fuzzy_tag<'a>(
    tag: &'static str,
) -> impl Fn(&'a str) -> PResult<'a, &'a str> {
    move |input| {
        let mut iti = input.char_indices().peekable();
        let mut itt = tag.chars().peekable();

        let is_ws = |c| " \t".contains(c);
        while let Some(to_match) = itt.next() {
            if is_ws(to_match) {
                // Drain white-spaces from both iterators
                while itt.next_if(|c| is_ws(*c)).is_some() {}
                while iti.next_if(|(_, c)| is_ws(*c)).is_some() {}
            } else if !matches!(iti.next(), Some((_, x)) if x == to_match) {
                return Err(ParseError::new(
                    input,
                    ErrorKind::Expected(tag.trim()),
                ));
            }
        }
        // Get byte offset of the first non-parsed char
        let start_next = iti.next().map(|(i, _)| i).unwrap_or(input.len());

        let (matched, rest) = input.split_at(start_next);
        Ok((rest, matched))
    }
}

pub fn many_till<'a, P, T>(
    p: P,
    t: T,
) -> impl Fn(&'a str) -> PResult<'a, (Vec<P::O>, T::O)>
where
    P: Parser<'a>,
    T: Parser<'a>,
{
    move |input: &'a str| {
        let mut r = Vec::new();
        let mut cur_input = input;
        let (rem, term) = loop {
            // If the terminator matches, terminate
            match t.parse(cur_input) {
                Ok(x) => break x,
                Err(e) if e.is_unrecoverable => return Err(e),
                Err(_) => {}
            };

            // Otherwise try the main parser.
            let (rem, x) = match p.parse(cur_input) {
                Ok(x) => x,
                Err(e) => return Err(e),
            };
            r.push(x);
            cur_input = rem;
        };
        Ok((rem, (r, term)))
    }
}

pub fn many_terminated<'a, P, T>(
    p: P,
    t: T,
) -> impl Fn(&'a str) -> PResult<'a, Vec<P::O>>
where
    P: Parser<'a>,
    T: Parser<'a>,
{
    many_till(p, t).map(|(a, _)| a)
}

pub fn separated_list_till<'a, P, S, T>(
    parser: P,
    separator: S,
    terminator: T,
) -> impl Fn(&'a str) -> PResult<'a, (Vec<P::O>, T::O)>
where
    P: Parser<'a>,
    S: Parser<'a>,
    T: Parser<'a>,
{
    move |input: &'a str| {
        let mut r = Vec::new();
        let mut cur_input = input;
        let (rem, term) = loop {
            match terminator.parse(cur_input) {
                Ok(t) => break t,
                Err(e) if e.is_unrecoverable => return Err(e),
                Err(_) => {}
            }

            let (rem, x) = match parser.parse(cur_input) {
                Ok(x) => x,
                Err(e) => return Err(e),
            };
            r.push(x);
            cur_input = rem;

            match terminator.parse(cur_input) {
                Ok(t) => break t,
                Err(e) if e.is_unrecoverable => return Err(e),
                Err(_) => {}
            }

            let rem = match separator.parse(rem) {
                Ok((rem, _)) => rem,
                Err(e) => return Err(e),
            };
            cur_input = rem;
        };
        Ok((rem, (r, term)))
    }
}

pub fn separated_list_terminated<'a, P, S, T>(
    parser: P,
    separator: S,
    terminator: T,
) -> impl Fn(&'a str) -> PResult<'a, Vec<P::O>>
where
    P: Parser<'a>,
    S: Parser<'a>,
    T: Parser<'a>,
{
    separated_list_till(parser, separator, terminator).map(|(a, _)| a)
}

pub fn one_of<'a>(
    chars: &'static str,
) -> impl Fn(&'a str) -> PResult<'a, &'a str> {
    move |input: &'a str| {
        let Some(first) = input.chars().next() else {
            return Err(ParseError::new(input, ErrorKind::EndOfInput));
        };
        if input.len() == 0 || !chars.contains(first) {
            return Err(ParseError::new(input, ErrorKind::OneOf(chars)));
        }
        let (matched, rest) = input.split_at(first.len_utf8());
        Ok((rest, matched))
    }
}

pub fn whitespace(input: &str) -> PResult<'_, &str> {
    take_while(|c| " \t".contains(c)).parse(input)
}

pub fn wsnewl(input: &str) -> PResult<'_, &str> {
    take_while(|c| " \t\n\r".contains(c)).parse(input)
}

pub fn newl(input: &str) -> PResult<'_, &str> {
    tag("\n").or(tag("\r\n")).parse(input)
}

// This parser returns Ok(()), if it matches the end of input,
// It returns a ParseError in every other case.
pub fn eoi(input: &str) -> PResult<'_, ()> {
    if input.is_empty() {
        Ok(("", ()))
    } else {
        Err(ParseError::new(input, ErrorKind::ExpectedEndOfInput))
    }
}

pub fn line_comment<'a>(
    start: &'static str,
) -> impl Fn(&'a str) -> PResult<'a, &'a str> {
    tag(start)
        .and(take_while(|c| c != '\n'))
        .map(|(_tag, comm)| comm)
}

pub fn parse_int(input: &str) -> PResult<'_, (bool, (&str, &str))> {
    let hexp = tag("0x").and(take_while(|c| c.is_ascii_hexdigit()));
    let octp = tag("0o").and(take_while(|c| c.is_digit(8)));
    let binp = tag("0b").and(take_while(|c| c.is_digit(2)));
    let norm = take_while(char::is_numeric).map(|x| ("", x));

    one_of("+-")
        .opt()
        .map(|x| x != Some("-"))
        .and(hexp.or(octp).or(binp).or(norm))
        .parse(input)
}

pub fn delimited<'a, A, B, C>(
    prefix: A,
    parser: B,
    postfix: C,
) -> impl Fn(&'a str) -> PResult<'a, B::O>
where
    A: Parser<'a>,
    B: Parser<'a>,
    C: Parser<'a>,
{
    prefix.and(parser).and(postfix).map(|((_, b), _)| b)
}

pub struct PrecededParser<A, B> {
    prefix: A,
    parser: B,
    is_unique: bool,
}

impl<'a, A, B> Parser<'a> for PrecededParser<A, B>
where
    A: Parser<'a>,
    B: Parser<'a>,
{
    type O = B::O;

    fn parse(&self, input: &'a str) -> PResult<'a, Self::O> {
        let (input, _parsd) = self.prefix.parse(input)?;
        let (input, data) = match self.parser.parse(input) {
            Ok(x) => x,
            Err(mut x) if self.is_unique => {
                x.is_unrecoverable = true;
                return Err(x);
            }
            Err(x) => return Err(x),
        };
        Ok((input, data))
    }
}

pub fn preceded<'a, A, B>(prefix: A, parser: B) -> PrecededParser<A, B>
where
    A: Parser<'a>,
    B: Parser<'a>,
{
    PrecededParser {
        prefix,
        parser,
        is_unique: false,
    }
}

pub fn preceded_unique<'a, A, B>(prefix: A, parser: B) -> PrecededParser<A, B>
where
    A: Parser<'a>,
    B: Parser<'a>,
{
    // Can mark inner parser unrecoverable since the prefix is UNIQUE
    // we cannot backtrack and search for other solutions
    PrecededParser {
        prefix,
        parser,
        is_unique: true,
    }
}

pub fn terminated<'a, A, B>(
    parser: A,
    postfix: B,
) -> impl Fn(&'a str) -> PResult<'a, A::O>
where
    A: Parser<'a>,
    B: Parser<'a>,
{
    parser.and(postfix).map(|(a, _b)| a)
}

/// This parser first finds a subset of input to parse (using take_while or similar)
/// Then calls another parser, limiting the second parser on the selected
/// input
pub fn parse_within<'a, A, B>(
    limiter: A,
    parser: B,
) -> impl Fn(&'a str) -> PResult<'a, B::O>
where
    A: Parser<'a, O = &'a str>,
    B: Parser<'a>,
{
    move |input| {
        let (rest, selected) = limiter.parse(input)?;

        let (otrest, res) = parser.parse(selected)?;
        if !otrest.is_empty() {
            return Err(ParseError::new(otrest, ErrorKind::ExpectedEndOfInput));
        }

        Ok((rest, res))
    }
}

pub trait ParseOrExt<'a>: Sized {
    fn or(self) -> ParseOr<Self>;
}

pub trait ParseAndExt<'a>: Sized {
    fn and(self) -> ParseAnd<Self>;
}

pub struct ParseOr<T: Sized>(T);

macro_rules! impl_parse_or {
    ($x:ident, $($xn:ident),*) => {

        impl<'a, $x $(, $xn)*> Parser<'a> for ParseOr<($x, $($xn),*)> where $x: Parser<'a>, $($xn: Parser<'a, O = $x::O>), * {
            type O = $x::O;

            fn parse(&self, input: &'a str) -> PResult<'a, Self::O> {
                impl_parse_or_inner!{self input, 0, $x $(, $xn)*}
            }
        }
        impl<'a, $x $(, $xn)*> ParseOrExt<'a> for ($x, $($xn),*) where $x: Parser<'a>, $($xn: Parser<'a, O = $x::O>), * {
            fn or(self) -> ParseOr<Self> {
                ParseOr(self)
            }
        }

        impl_parse_or!{$($xn), *}
    };
    ($x:ident) => {};
}
macro_rules! impl_parse_or_inner {
    ($self:tt $input:tt, $i:tt, $fcount:ident, $($count:ident),*) => {
        match $self.0.$i.parse($input) {
            Err(e) if !e.is_unrecoverable => {}
            x => return x,
        }

        impl_parse_or_inner_succ!{$self $input, $i, $($count), *}
    };
    ($self:tt $input:tt, $i:tt, $last:ident) => {
        $self.0.$i.parse($input)
    };
}

macro_rules! impl_parse_or_inner_succ {
    ($self:tt $input:tt, 0, $($rest:ident),*) => { impl_parse_or_inner!($self $input, 1, $($rest),*) };
    ($self:tt $input:tt, 1, $($rest:ident),*) => { impl_parse_or_inner!($self $input, 2, $($rest),*) };
    ($self:tt $input:tt, 2, $($rest:ident),*) => { impl_parse_or_inner!($self $input, 3, $($rest),*) };
    ($self:tt $input:tt, 3, $($rest:ident),*) => { impl_parse_or_inner!($self $input, 4, $($rest),*) };
    ($self:tt $input:tt, 4, $($rest:ident),*) => { impl_parse_or_inner!($self $input, 5, $($rest),*) };
    ($self:tt $input:tt, 5, $($rest:ident),*) => { impl_parse_or_inner!($self $input, 6, $($rest),*) };
    ($self:tt $input:tt, 6, $($rest:ident),*) => { impl_parse_or_inner!($self $input, 7, $($rest),*) };
    ($self:tt $input:tt, 7, $($rest:ident),*) => { impl_parse_or_inner!($self $input, 8, $($rest),*) };
    ($self:tt $input:tt, 8, $($rest:ident),*) => { impl_parse_or_inner!($self $input, 9, $($rest),*) };
}

impl_parse_or! {
    A,
    B,
    C,
    D,
    E,
    F,
    G,
    H
}

pub struct ParseAnd<T: Sized>(T);

macro_rules! impl_parse_and {
    ($x:ident $lx:ident, $($xn:ident $lxn:ident),*) => {
        impl<'a, $x $(, $xn)*> Parser<'a> for ParseAnd<($x, $($xn),*)> where $x: Parser<'a>, $($xn: Parser<'a>), * {
            type O = ($x::O, $($xn::O),*);

            fn parse(&self, input: &'a str) -> PResult<'a, Self::O> {
                let ($lx, $($lxn),*) = &self.0;
                let (input, $lx) = $lx.parse(input)?;
                $(
                    let (input, $lxn) = $lxn.parse(input)?;
                )*
                Ok((input, ($lx, $($lxn),*)))
            }
        }
        impl<'a, $x $(, $xn)*> ParseAndExt<'a> for ($x, $($xn),*) where $x: Parser<'a>, $($xn: Parser<'a>), * {
            fn and(self) -> ParseAnd<Self> {
                ParseAnd(self)
            }
        }

        impl_parse_and!($($xn $lxn), *);
    };
    ($x:ident $lx:ident) => {};
}

impl_parse_and! {
    A a,
    B b,
    C c,
    D d,
    E e,
    F f,
    G g,
    H h
}

// 1-tuple cases, useful for edge-case removal in code generation
impl<'a, A> Parser<'a> for ParseAnd<(A,)>
where
    A: Parser<'a>,
{
    type O = (A::O,);

    fn parse(&self, input: &'a str) -> PResult<'a, Self::O> {
        self.0 .0.parse(input).map(|(r, x)| (r, (x,)))
    }
}
impl<'a, A> ParseAndExt<'a> for (A,)
where
    A: Parser<'a>,
{
    fn and(self) -> ParseAnd<Self> {
        ParseAnd(self)
    }
}
impl<'a, A> Parser<'a> for ParseOr<(A,)>
where
    A: Parser<'a>,
{
    type O = (A::O,);

    fn parse(&self, input: &'a str) -> PResult<'a, Self::O> {
        self.0 .0.parse(input).map(|(r, x)| (r, (x,)))
    }
}
impl<'a, A> ParseOrExt<'a> for (A,)
where
    A: Parser<'a>,
{
    fn or(self) -> ParseOr<Self> {
        ParseOr(self)
    }
}

macro_rules! impl_parse_for_unum {
    ( $( $name:ident ),+ ) => {
        $(impl WithDefaultParser for $name {
            fn parse(input: &str) -> PResult<'_, Self> {
                parse_int.and_then(|(s, (p, n))| {
                    if (!s) {
                        return Err(ErrorKind::Expected("Unsigned integer"));
                    }

                    match p {
                        "0x" => $name::from_str_radix(n, 16),
                        "0o" => $name::from_str_radix(n, 8),
                        "0b" => $name::from_str_radix(n, 2),
                        "" => n.parse(),
                        _ => panic!("Unknown int prefix"),
                    }.map_err(|e| ErrorKind::ParseIntError(e))
                }).parse(input)
            }
        })*
    }
}

macro_rules! impl_parse_for_inum {
    ( $( $name:ident ),+ ) => {
        $(impl WithDefaultParser for $name {
            fn parse(input: &str) -> PResult<'_, Self> {
                parse_int.and_then(|(s, (p, n))| {
                    let n = match p {
                        "0x" => $name::from_str_radix(n, 16),
                        "0o" => $name::from_str_radix(n, 8),
                        "0b" => $name::from_str_radix(n, 2),
                        "" => n.parse(),
                        _ => panic!("Unknown int prefix"),
                    }.map_err(|e| ErrorKind::ParseIntError(e))?;

                    Ok(if s { n } else { -n })
                }).parse(input)
            }
        })*
    }
}

impl_parse_for_unum!(u8, u16, u32, u64, usize);
impl_parse_for_inum!(i8, i16, i32, i64, isize);

pub struct Permutation<T>(pub T);

macro_rules! impl_permutation {
    ($id1:tt, $name1:ident, $type1:ident; $($idn:tt, $namen:ident, $typen:ident); +) => {
        impl<'a, $type1: Parser<'a>, $($typen: Parser<'a>), *> Parser<'a> for Permutation<($type1, $($typen), *)> {
            type O = ($type1::O, $($typen::O), *);

            fn parse(&self, mut input: &'a str) -> PResult<'a, Self::O> {
                let mut res = (Option::<$type1::O>::None, $(Option::<$typen::O>::None), *);
                loop {
                    impl_permutation_loop_inner!(res, self, input, $id1, $($idn),*);

                    break match res {
                        (Some($name1), $(Some($namen)), *) => Ok((input, ($name1, $($namen), *))),
                        _ => unreachable!(),
                    }
                }
            }
        }

        impl_permutation!($($idn, $namen, $typen); *);
    };
    ($id1: tt, $name1:ident, $type1:ident) => {};
}

macro_rules! impl_permutation_loop_inner {
    ($res:tt, $self:tt, $input:tt, $it:tt $(, $tail:tt)*) => {
        impl_permutation_loop_inner!($res, $self, $input, $($tail), *);
        if $res.$it.is_none() {
            match $self.0.$it.parse(&$input) {
              Ok((rest, parsed)) => {
                $input = rest;
                $res.$it = Some(parsed);
                continue;
              }
              Err(x) if x.is_unrecoverable => return Err(x),
              Err(_) => {}
            };
        }
    };
    ($res:tt, $self:tt, $input:tt, ) => {};
}

impl_permutation!(
    7, h, H;
    6, g, G;
    5, f, F;
    4, e, E;
    3, d, D;
    2, c, C;
    1, b, B;
    0, a, A
);

pub struct OptionalPermutation<T>(pub T);

macro_rules! impl_permutation_opt {
    ($id1:tt, $name1:ident, $type1:ident; $($idn:tt, $namen:ident, $typen:ident); +) => {
        impl<'a, $type1: Parser<'a>, $($typen: Parser<'a>), *> Parser<'a> for OptionalPermutation<($type1, $($typen), *)> {
            type O = (Option::<$type1::O>, $(Option::<$typen::O>), *);

            fn parse(&self, mut input: &'a str) -> PResult<'a, Self::O> {
                let mut res = (Option::<$type1::O>::None, $(Option::<$typen::O>::None), *);
                loop {
                    impl_permutation_loop_inner!(res, self, input, $id1, $($idn),*);

                    break Ok((input, res))
                }
            }
        }

        impl_permutation_opt!($($idn, $namen, $typen); *);
    };
    ($id1: tt, $name1:ident, $type1:ident) => {};
}
impl_permutation_opt!(
    7, h, H;
    6, g, G;
    5, f, F;
    4, e, E;
    3, d, D;
    2, c, C;
    1, b, B;
    0, a, A
);
