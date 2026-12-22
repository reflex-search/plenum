//! Splits Rust source into tokens and comments, so rules never match inside strings or prose.

use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    Ident(String),
    /// A string literal, unescaped just enough to read it as text.
    Str(String),
    /// A number, character or lifetime: never interesting to a rule.
    Other,
    Punct(char),
}

#[derive(Debug, Clone)]
pub struct Token {
    pub kind: Kind,
    pub line: usize,
}

impl Token {
    pub fn is(&self, c: char) -> bool {
        self.kind == Kind::Punct(c)
    }

    pub fn ident(&self) -> Option<&str> {
        match &self.kind {
            Kind::Ident(name) => Some(name),
            _ => None,
        }
    }

    pub fn text(&self) -> Option<&str> {
        match &self.kind {
            Kind::Str(text) => Some(text),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommentKind {
    Plain,
    ItemDoc,
    ModuleDoc,
}

#[derive(Debug, Clone)]
pub struct Comment {
    pub kind: CommentKind,
    pub line: usize,
    pub lines: usize,
}

struct Cursor {
    chars: Vec<char>,
    at: usize,
    line: usize,
}

impl Cursor {
    fn peek(&self, ahead: usize) -> char {
        self.chars.get(self.at + ahead).copied().unwrap_or('\0')
    }

    fn done(&self) -> bool {
        self.at >= self.chars.len()
    }

    fn bump(&mut self) -> char {
        let c = self.peek(0);
        self.at += 1;
        if c == '\n' {
            self.line += 1;
        }
        c
    }

    fn bump_while(&mut self, keep: impl Fn(char) -> bool) -> String {
        let mut out = String::new();
        while !self.done() && keep(self.peek(0)) {
            out.push(self.bump());
        }
        out
    }

    fn quoted(&mut self) -> String {
        let mut out = String::new();
        self.bump();
        while !self.done() && self.peek(0) != '"' {
            let c = self.bump();
            if c != '\\' {
                out.push(c);
                continue;
            }
            match self.bump() {
                '\n' => drop(self.bump_while(char::is_whitespace)),
                'n' | 't' | 'r' => out.push(' '),
                other => out.push(other),
            }
        }
        self.bump();
        out
    }

    fn raw_quoted(&mut self) -> String {
        let hashes = self.bump_while(|c| c == '#').len();
        self.bump();
        let mut out = String::new();
        while !self.done() {
            if self.peek(0) == '"' && (1..=hashes).all(|n| self.peek(n) == '#') {
                self.at += hashes + 1;
                break;
            }
            out.push(self.bump());
        }
        out
    }

    fn block_comment(&mut self) {
        let mut depth = 0;
        while !self.done() {
            match (self.peek(0), self.peek(1)) {
                ('/', '*') => depth += 1,
                ('*', '/') => depth -= 1,
                _ => {
                    self.bump();
                    continue;
                }
            }
            self.at += 2;
            if depth == 0 {
                break;
            }
        }
    }

    fn char_or_lifetime(&mut self) {
        self.bump();
        if self.peek(0) == '\\' {
            self.at += 2;
            self.bump_while(|c| c != '\'');
            self.bump();
        } else if self.peek(1) == '\'' {
            self.bump();
            self.bump();
        } else {
            self.bump_while(is_word);
        }
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn comment_kind(opening: &str) -> CommentKind {
    let starts = |prefix| opening.starts_with(prefix);
    if starts("//!") || starts("/*!") {
        CommentKind::ModuleDoc
    } else if (starts("///") && !starts("////"))
        || (starts("/**") && !starts("/***") && !starts("/**/"))
    {
        CommentKind::ItemDoc
    } else {
        CommentKind::Plain
    }
}

pub fn lex(source: &str) -> (Vec<Token>, Vec<Comment>) {
    let mut cur = Cursor { chars: source.chars().collect(), at: 0, line: 1 };
    let mut tokens = Vec::new();
    let mut comments: Vec<Comment> = Vec::new();
    while !cur.done() {
        let (c, line) = (cur.peek(0), cur.line);
        if c.is_whitespace() {
            cur.bump();
            continue;
        }
        if c == '/' && matches!(cur.peek(1), '/' | '*') {
            let opening: String = (0..4).map(|n| cur.peek(n)).collect();
            if cur.peek(1) == '/' {
                cur.bump_while(|c| c != '\n');
            } else {
                cur.block_comment();
            }
            let (kind, lines) = (comment_kind(&opening), cur.line - line + 1);
            match comments.last_mut() {
                Some(last) if last.kind == kind && last.line + last.lines == line => {
                    last.lines += lines;
                }
                _ => comments.push(Comment { kind, line, lines }),
            }
            continue;
        }
        let kind = if c == '"' {
            Kind::Str(cur.quoted())
        } else if c == '\'' {
            cur.char_or_lifetime();
            Kind::Other
        } else if c.is_ascii_digit() {
            cur.bump_while(is_word);
            if cur.peek(0) == '.' && cur.peek(1).is_ascii_digit() {
                cur.bump();
                cur.bump_while(is_word);
            }
            Kind::Other
        } else if is_word(c) {
            let word = cur.bump_while(is_word);
            let raw = matches!(word.as_str(), "r" | "br" | "cr");
            let hashes = (0..256).take_while(|n| cur.peek(*n) == '#').count();
            if raw && cur.peek(hashes) == '"' {
                Kind::Str(cur.raw_quoted())
            } else if word == "r" && hashes == 1 {
                cur.bump();
                Kind::Ident(cur.bump_while(is_word))
            } else if matches!(word.as_str(), "b" | "c") && cur.peek(0) == '"' {
                Kind::Str(cur.quoted())
            } else if word == "b" && cur.peek(0) == '\'' {
                cur.char_or_lifetime();
                Kind::Other
            } else {
                Kind::Ident(word)
            }
        } else {
            Kind::Punct(cur.bump())
        };
        tokens.push(Token { kind, line });
    }
    (tokens, comments)
}

/// Index just past the bracket that closes the one at `open`.
pub fn skip_group(tokens: &[Token], open: usize) -> usize {
    let mut depth = 0usize;
    for (i, token) in tokens.iter().enumerate().skip(open) {
        match token.kind {
            Kind::Punct('(' | '[' | '{') => depth += 1,
            Kind::Punct(')' | ']' | '}') => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return i + 1;
                }
            }
            _ => {}
        }
    }
    tokens.len()
}

/// True when the tokens inside `#[...]` compile the item only for tests or proofs.
pub fn is_test_attribute(body: &[Token]) -> bool {
    let words: Vec<&str> = body.iter().filter_map(Token::ident).collect();
    match words.as_slice() {
        ["test"] | ["tokio", "test", ..] | ["cfg", "test" | "kani"] => true,
        ["cfg", "all", rest @ ..] => {
            rest.iter().any(|w| matches!(*w, "test" | "kani"))
                && !rest.iter().any(|w| matches!(*w, "any" | "not"))
        }
        _ => false,
    }
}

fn item_end(tokens: &[Token], start: usize) -> usize {
    const ITEMS: &[&str] = &[
        "pub", "fn", "mod", "use", "struct", "enum", "impl", "const", "static", "type", "trait",
        "async", "extern", "unsafe", "let",
    ];
    let is_item = tokens.get(start).and_then(Token::ident).is_some_and(|w| ITEMS.contains(&w));
    let mut i = start;
    while i < tokens.len() {
        match tokens[i].kind {
            Kind::Punct('{') => return skip_group(tokens, i),
            Kind::Punct('(' | '[') => i = skip_group(tokens, i),
            Kind::Punct(';') => return i + 1,
            Kind::Punct(',') if !is_item => return i + 1,
            Kind::Punct('}' | ')' | ']') => return i,
            _ => i += 1,
        }
    }
    i
}

pub struct Split {
    pub code: Vec<Token>,
    pub test_lines: BTreeSet<usize>,
    /// Names from `#[cfg(test)] mod name;`, whose files hold only test code.
    pub test_modules: Vec<String>,
}

/// Separates shipped code from code compiled only for tests or proofs.
pub fn split_tests(tokens: &[Token]) -> Split {
    let mut split =
        Split { code: Vec::new(), test_lines: BTreeSet::new(), test_modules: Vec::new() };
    let mut i = 0;
    while i < tokens.len() {
        let inner = tokens[i].is('#') && tokens.get(i + 1).is_some_and(|t| t.is('!'));
        let open = i + 1 + usize::from(inner);
        if !(tokens[i].is('#') && tokens.get(open).is_some_and(|t| t.is('['))) {
            split.code.push(tokens[i].clone());
            i += 1;
            continue;
        }
        let close = skip_group(tokens, open);
        if !is_test_attribute(&tokens[open + 1..close - 1]) {
            split.code.extend_from_slice(&tokens[i..close]);
            i = close;
            continue;
        }
        let mut item = close;
        while tokens.get(item).is_some_and(|t| t.is('#')) {
            item = skip_group(tokens, item + 1);
        }
        let end = if inner { tokens.len() } else { item_end(tokens, item) };
        if let Some(m) = (item..end).find(|&j| tokens[j].ident() == Some("mod")) {
            if tokens.get(m + 2).is_some_and(|t| t.is(';')) {
                split.test_modules.extend(tokens[m + 1].ident().map(str::to_string));
            }
        }
        if end > i {
            split.test_lines.extend(tokens[i].line..=tokens[end - 1].line);
        }
        i = end;
    }
    split
}
