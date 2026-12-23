//! Splits SQL text into tokens. Knows how text is quoted, not what it means.
//!
//! Text that cannot be split with certainty is an error, so callers refuse it.

/// How `"..."` reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DoubleQuotes {
    Name,
    /// A name too, but the server reads backslash escapes in quoted names, so one that has a
    /// backslash is refused.
    PlainName,
    BackslashText,
}

/// What `$`, `:`, `@`, `#` and letter-prefixed quotes introduce.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sigils {
    /// `$` cannot start a token.
    Plain,
    /// `$1`, `$tag$...$tag$`, `E'...'` and `U&"..."`.
    Postgres,
    /// `$name`, `:name`, `@name` and `#name` variables.
    Sqlite,
    /// `$tag$...$tag$`.
    ClickHouse,
}

/// Which comment forms exist beside `/* */`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Comments {
    /// `--` always starts a comment.
    Standard,
    /// `#`, `--` before whitespace, and `/*!`, `/*M!`, `/*+`, which the server may run.
    MySql,
    /// `--`, `//`, and `#` before a space or `!`. Any other `#` is an error.
    ClickHouse,
}

/// The lexical rules of one engine under one server setting.
#[derive(Debug, Clone, Copy)]
pub struct Dialect {
    pub backslash_text: bool,
    pub double_quotes: DoubleQuotes,
    /// Name delimiters beside `"`.
    pub name_quotes: &'static [u8],
    pub sigils: Sigils,
    pub comments: Comments,
    pub digit_led_names: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Space,
    Comment,
    Word,
    QuotedName,
    Text,
    Number,
    Parameter,
    Symbol,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token<'a> {
    pub kind: Kind,
    pub text: &'a str,
    pub start: usize,
}

/// Why and where the text could not be split.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LexError {
    pub at: usize,
    pub reason: &'static str,
}

const UNCLOSED: &str = "quoted text does not end, or ends differently depending on server \
                        settings (write a quote inside text as '')";

impl Token<'_> {
    #[must_use]
    pub fn is_word(&self, word: &str) -> bool {
        self.kind == Kind::Word && self.text.eq_ignore_ascii_case(word)
    }

    #[must_use]
    pub fn is_one_of(&self, words: &[&str]) -> bool {
        words.iter().any(|word| self.is_word(word))
    }

    #[must_use]
    pub fn is_symbol(&self, symbol: &str) -> bool {
        self.kind == Kind::Symbol && self.text == symbol
    }

    #[must_use]
    pub const fn is_name(&self) -> bool {
        matches!(self.kind, Kind::Word | Kind::QuotedName)
    }

    /// The name without delimiters, folded to upper case.
    #[must_use]
    pub fn folded(&self) -> String {
        self.text.trim_matches(['"', '`', '\'', '[', ']']).to_lowercase().to_uppercase()
    }
}

/// Split `sql` into tokens that cover it exactly.
///
/// # Errors
/// When any part of `sql` has no certain reading in `dialect`.
pub fn lex<'a>(sql: &'a str, dialect: &Dialect) -> Result<Vec<Token<'a>>, LexError> {
    let bytes = sql.as_bytes();
    if let Some(at) = bytes.iter().position(|&byte| byte == 0) {
        return Err(LexError { at, reason: "NUL byte" });
    }
    let mut tokens = Vec::new();
    let mut start = 0;
    let mut after_escape_text = false;
    while let Some(rest @ [_, ..]) = bytes.get(start..) {
        let refuse = |reason| LexError { at: start, reason };
        let (kind, length) = next_token(rest, dialect).map_err(refuse)?;
        let end = start + length;
        let Some(text) = sql.get(start..end) else {
            return Err(refuse("token splits a character"));
        };
        match kind {
            Kind::Space | Kind::Comment => {}
            Kind::Text if after_escape_text => {
                return Err(refuse("escape string continued by a second literal"));
            }
            Kind::Word if !text.chars().all(|c| c.is_ascii() || c.is_alphanumeric()) => {
                return Err(refuse("unquoted character that is not a letter or digit"));
            }
            _ => after_escape_text = kind == Kind::Text && text.starts_with(['e', 'E']),
        }
        tokens.push(Token { kind, text, start });
        start = end;
    }
    Ok(tokens)
}

/// `words` stripped from the front of `tokens`, or `None` when they are not there.
#[must_use]
pub fn after<'t, 'a>(tokens: &'t [Token<'a>], words: &[&str]) -> Option<&'t [Token<'a>]> {
    let (head, rest) = tokens.split_at_checked(words.len())?;
    head.iter().zip(words).all(|(token, word)| token.is_word(word)).then_some(rest)
}

/// Whether `tokens` is one of `starts` followed by something `accepts` takes.
pub fn matches_any(
    tokens: &[Token],
    starts: &[&[&str]],
    accepts: impl Fn(&[Token]) -> bool,
) -> bool {
    starts.iter().any(|start| after(tokens, start).is_some_and(&accepts))
}

/// Folded names that are directly followed by `(`.
pub fn called_names<'t>(tokens: &'t [Token<'_>]) -> impl Iterator<Item = String> + 't {
    tokens.windows(2).filter_map(|pair| match pair {
        [name, open] if open.is_symbol("(") && (name.is_name() || name.kind == Kind::Text) => {
            Some(name.folded())
        }
        _ => None,
    })
}

fn at(bytes: &[u8], index: usize) -> u8 {
    bytes.get(index).copied().unwrap_or(0)
}

fn skip(bytes: &[u8], mut index: usize, wanted: impl Fn(u8) -> bool) -> usize {
    while index < bytes.len() && wanted(at(bytes, index)) {
        index += 1;
    }
    index
}

const fn starts_name(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_' || byte >= 0x80
}

const fn continues_name(byte: u8) -> bool {
    starts_name(byte) || byte.is_ascii_digit() || byte == b'$'
}

const fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}

/// The kind and length of the token that `bytes`, which must not be empty, starts with.
pub(super) fn next_token(bytes: &[u8], dialect: &Dialect) -> Result<(Kind, usize), &'static str> {
    let (first, second) = (at(bytes, 0), at(bytes, 1));

    if is_space(first) {
        return Ok((Kind::Space, skip(bytes, 0, is_space)));
    }
    if first == b'/' && second == b'*' {
        return block_comment(bytes, dialect.comments);
    }
    if starts_line_comment(bytes, dialect.comments) {
        let end = skip(bytes, 0, |byte| byte != b'\n' && byte != b'\r');
        if at(bytes, end) == b'\r' && at(bytes, end + 1) != b'\n' {
            return Err("line comment contains a bare carriage return");
        }
        return Ok((Kind::Comment, end));
    }
    if first == b'\'' {
        return quoted(bytes, 0, dialect.backslash_text, Kind::Text);
    }
    if first == b'"' && dialect.double_quotes == DoubleQuotes::BackslashText {
        return quoted(bytes, 0, true, Kind::Text);
    }
    if first == b'"' || dialect.name_quotes.contains(&first) {
        if first != b'[' {
            let (kind, end) = quoted(bytes, 0, false, Kind::QuotedName)?;
            let escaped = dialect.double_quotes == DoubleQuotes::PlainName
                && bytes.iter().take(end).any(|&byte| byte == b'\\');
            return if escaped { Err("quoted name with a backslash") } else { Ok((kind, end)) };
        }
        let close = bytes.iter().position(|&byte| byte == b']').ok_or(UNCLOSED)?;
        return Ok((Kind::QuotedName, close + 1));
    }
    if first.is_ascii_digit() || first == b'.' && second.is_ascii_digit() {
        let (kind, end) = number(bytes, dialect.digit_led_names)?;
        if dialect.sigils == Sigils::ClickHouse && bytes.iter().take(end).any(|&b| b == b'$') {
            return Err("dollar sign in a name that starts with a digit");
        }
        return Ok((kind, end));
    }
    if let Some(token) = sigil(bytes, dialect.sigils) {
        return token;
    }
    if starts_name(first) {
        return Ok((Kind::Word, skip(bytes, 0, continues_name)));
    }
    let lone_hash = first == b'#' && dialect.comments == Comments::ClickHouse;
    if first.is_ascii_punctuation() && !matches!(first, b'\\' | b'`' | b'$') && !lone_hash {
        return Ok((Kind::Symbol, 1));
    }
    Err("character with no certain meaning here")
}

fn starts_line_comment(bytes: &[u8], comments: Comments) -> bool {
    let dashes = at(bytes, 0) == b'-' && at(bytes, 1) == b'-';
    match comments {
        Comments::Standard => dashes,
        Comments::MySql => {
            at(bytes, 0) == b'#' || dashes && matches!(at(bytes, 2), 0..=b' ' | 0x7f)
        }
        Comments::ClickHouse => {
            dashes || matches!(bytes, [b'/', b'/', ..] | [b'#', b' ' | b'!', ..])
        }
    }
}

fn block_comment(bytes: &[u8], comments: Comments) -> Result<(Kind, usize), &'static str> {
    let (third, fourth) = (at(bytes, 2), at(bytes, 3));
    if comments == Comments::MySql
        && (matches!(third, b'!' | b'+') || third == b'M' && fourth == b'!')
    {
        return Err("comment that the server may execute");
    }
    let mut index = 2;
    while let Some(&byte) = bytes.get(index) {
        match (byte, at(bytes, index + 1)) {
            (b'*', b'/') => return Ok((Kind::Comment, index + 2)),
            (b'/', b'*') => return Err("nested comment"),
            _ => index += 1,
        }
    }
    Err("comment does not end")
}

/// Text or a name whose opening quote is at `open`; a doubled quote stays inside.
fn quoted(
    bytes: &[u8],
    open: usize,
    backslash: bool,
    kind: Kind,
) -> Result<(Kind, usize), &'static str> {
    let quote = at(bytes, open);
    let mut index = open + 1;
    while let Some(&byte) = bytes.get(index) {
        if byte == b'\\' && backslash {
            index += 2;
        } else if byte != quote {
            index += 1;
        } else if at(bytes, index + 1) == quote {
            index += 2;
        } else {
            return Ok((kind, index + 1));
        }
    }
    Err(UNCLOSED)
}

fn number(bytes: &[u8], digit_led_names: bool) -> Result<(Kind, usize), &'static str> {
    let digits = |from: usize| {
        let mut index = from;
        while at(bytes, index).is_ascii_digit()
            || at(bytes, index) == b'_' && index > from && at(bytes, index + 1).is_ascii_digit()
        {
            index += 1;
        }
        index
    };
    let mut end = digits(0);
    let mut may_be_name = digit_led_names;
    if at(bytes, end) == b'.' {
        end = digits(end + 1);
        may_be_name = false;
    } else if matches!(bytes, [b'0', b'x' | b'X' | b'o' | b'O' | b'b' | b'B', ..]) {
        let hex = skip(bytes, 2, |byte| byte.is_ascii_hexdigit() || byte == b'_');
        if hex > 2 && !continues_name(at(bytes, hex)) {
            return Ok((Kind::Number, hex));
        }
    }
    if matches!(at(bytes, end), b'e' | b'E') {
        let exponent = if matches!(at(bytes, end + 1), b'+' | b'-') { end + 2 } else { end + 1 };
        if at(bytes, exponent).is_ascii_digit() {
            end = digits(exponent);
            may_be_name = false;
        }
    }
    if !continues_name(at(bytes, end)) && at(bytes, end) != b'.' {
        return Ok((Kind::Number, end));
    }
    if may_be_name {
        return Ok((Kind::Word, skip(bytes, 0, continues_name)));
    }
    Err("number runs into the text after it")
}

/// A token introduced by a sigil or a letter prefix, or `None` when there is none here.
fn sigil(bytes: &[u8], sigils: Sigils) -> Option<Result<(Kind, usize), &'static str>> {
    match (sigils, bytes) {
        (Sigils::Postgres, [b'e' | b'E', b'\'', ..]) => Some(quoted(bytes, 1, true, Kind::Text)),
        (Sigils::Postgres, [b'u' | b'U', b'&', b'"', ..]) => {
            Some(Err("name written with unicode escapes"))
        }
        (Sigils::Postgres, [b'$', ..]) => Some(dollar(bytes)),
        (Sigils::ClickHouse, [b'$', ..]) => {
            Some(dollar_quoted(bytes, |byte| byte.is_ascii_alphanumeric() || byte == b'_'))
        }
        (Sigils::Sqlite, [b'$' | b':' | b'@' | b'#', next, ..]) if continues_name(*next) => {
            let end = skip(bytes, 1, continues_name);
            let suffixed = matches!((at(bytes, end), at(bytes, end + 1)), (b'(', _) | (b':', b':'));
            Some(if suffixed {
                Err("variable name with a suffix")
            } else {
                Ok((Kind::Parameter, end))
            })
        }
        _ => None,
    }
}

fn dollar(bytes: &[u8]) -> Result<(Kind, usize), &'static str> {
    if at(bytes, 1).is_ascii_digit() {
        let end = skip(bytes, 1, |byte| byte.is_ascii_digit());
        if continues_name(at(bytes, end)) {
            return Err("parameter runs into the text after it");
        }
        return Ok((Kind::Parameter, end));
    }
    dollar_quoted(bytes, |byte| continues_name(byte) && byte != b'$')
}

fn dollar_quoted(bytes: &[u8], in_tag: impl Fn(u8) -> bool) -> Result<(Kind, usize), &'static str> {
    let tag_end = skip(bytes, 1, in_tag);
    if at(bytes, tag_end) != b'$' {
        return Err("dollar sign that starts neither a parameter nor quoted text");
    }
    let (delimiter, body) = bytes.split_at(tag_end + 1);
    body.windows(delimiter.len())
        .position(|window| window == delimiter)
        .map(|offset| (Kind::Text, offset + 2 * delimiter.len()))
        .ok_or("dollar-quoted text does not end")
}
