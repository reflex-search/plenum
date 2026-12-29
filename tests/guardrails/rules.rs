//! The project rules clippy cannot express, each a function from sources to violations.

use crate::lexer::{lex, skip_group, split_tests, Comment, CommentKind, Kind, Split, Token};
use std::collections::BTreeMap;
use std::fmt;

/// Lowest layer first. A module may import only from groups before its own.
pub const LAYERS: &[&[&str]] = &[
    &["error"],
    &["output"],
    &["capability"],
    &["engine"],
    &["config"],
    &["commands"],
    &["mcp"],
    &["main", "bin"],
];

/// Folders under `src/engine/`, one per database.
const ENGINES: &[&str] = &["sqlite", "postgres", "mysql", "duckdb", "clickhouse"];

/// Who may opt out of a clippy ban with `#[expect]`: the module that owns the effect.
const EFFECT_OWNERS: &[(&str, &[&str])] = &[
    (
        "disallowed_methods",
        &[
            "src/config/store.rs",
            "src/config/credentials.rs",
            "src/output.rs",
            "src/mcp",
            "src/bin/",
            "src/engine/file_access.rs",
        ],
    ),
    ("disallowed_types", &[]),
    ("disallowed_macros", &[]),
    ("print_stdout", &["src/output.rs", "src/mcp", "src/bin/"]),
    ("print_stderr", &["src/main.rs", "src/commands/connect/", "src/bin/"]),
];

pub const MAX_CODE_LINES: usize = 600;
pub const MAX_ITEM_DOC_LINES: usize = 5;
pub const MAX_MODULE_DOC_LINES: usize = 10;

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Violation {
    pub path: String,
    pub line: usize,
    pub rule: &'static str,
    pub fix: String,
}

impl fmt::Display for Violation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}: [{}] {}", self.path, self.line, self.rule, self.fix)
    }
}

pub struct Source {
    path: String,
    raw: String,
    comments: Vec<Comment>,
    split: Split,
}

impl Source {
    fn flag(&self, line: usize, rule: &'static str, fix: impl Into<String>) -> Violation {
        Violation { path: self.path.clone(), line, rule, fix: fix.into() }
    }

    fn code(&self) -> &[Token] {
        &self.split.code
    }

    fn module(&self) -> Vec<String> {
        let inner = self.path.trim_start_matches("src/").trim_end_matches(".rs");
        let mut parts: Vec<String> = inner.split('/').map(str::to_string).collect();
        if parts.last().is_some_and(|p| p == "mod") || parts == ["lib"] {
            parts.pop();
        }
        parts
    }

    fn is_under(&self, folder: &str) -> bool {
        self.path.starts_with(&format!("{folder}/")) || self.path == format!("{folder}.rs")
    }
}

/// Every file under `src/`; files reached only through `#[cfg(test)] mod x;` keep no code.
pub struct Tree {
    files: Vec<Source>,
    root_exports: BTreeMap<String, Vec<String>>,
}

impl Tree {
    pub fn new(files: impl IntoIterator<Item = (String, String)>) -> Self {
        let mut files: Vec<Source> = files
            .into_iter()
            .map(|(path, raw)| {
                let (tokens, comments) = lex(&raw);
                Source { path, raw, comments, split: split_tests(&tokens) }
            })
            .collect();
        files.sort_by(|a, b| a.path.cmp(&b.path));

        let test_only: Vec<String> = files
            .iter()
            .flat_map(|file| {
                let mut module = file.module();
                if module == ["main"] {
                    module.clear();
                }
                file.split.test_modules.iter().map(move |name| {
                    let folder = module.iter().fold("src".to_string(), |at, m| format!("{at}/{m}"));
                    format!("{folder}/{name}")
                })
            })
            .collect();
        for file in &mut files {
            if test_only.iter().any(|folder| file.is_under(folder)) {
                file.split.code.clear();
                file.split.test_lines = (1..=file.raw.lines().count()).collect();
            }
        }

        let mut root_exports = BTreeMap::new();
        for file in files.iter().filter(|f| f.path == "src/lib.rs") {
            for used in paths(file) {
                if let (Some(alias), Some(target)) = (used.alias, used.absolute) {
                    root_exports.insert(alias, target);
                }
            }
        }
        Self { files, root_exports }
    }

    fn each(&self, rule: impl Fn(&Source) -> Vec<Violation>) -> Vec<Violation> {
        self.files.iter().flat_map(rule).collect()
    }
}

fn is_engine_folder(path: &str) -> bool {
    path.strip_prefix("src/engine/").is_some_and(|rest| rest.contains('/'))
}

struct PathUse {
    line: usize,
    /// Segments as written, with `use` groups expanded.
    written: Vec<String>,
    /// Segments from the crate root, when the path is anchored to this crate.
    absolute: Option<Vec<String>>,
    /// The name a `use` introduces.
    alias: Option<String>,
}

fn paths(file: &Source) -> Vec<PathUse> {
    let tokens = file.code();
    let is_path_sep = |i: usize| {
        tokens.get(i).is_some_and(|t| t.is(':')) && tokens.get(i + 1).is_some_and(|t| t.is(':'))
    };
    let base = if file.path == "src/main.rs" { Vec::new() } else { file.module() };
    let mut inline_modules: Vec<(String, usize)> = Vec::new();
    let mut found = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        inline_modules.retain(|(_, end)| i < *end);
        let mut module = base.clone();
        module.extend(inline_modules.iter().map(|(name, _)| name.clone()));
        let Some(word) = tokens[i].ident() else {
            i += 1;
            continue;
        };
        let mut leaves = Vec::new();
        if word == "mod" && tokens.get(i + 2).is_some_and(|t| t.is('{')) {
            if let Some(name) = tokens[i + 1].ident() {
                inline_modules.push((name.to_string(), skip_group(tokens, i + 2)));
            }
            i += 3;
            continue;
        } else if word == "use" && !tokens.get(i + 1).is_some_and(|t| t.is('<')) {
            i = use_tree(tokens, i + 1, &[], &mut leaves);
        } else {
            let line = tokens[i].line;
            let mut written = vec![word.to_string()];
            i += 1;
            while is_path_sep(i) {
                let Some(next) = tokens.get(i + 2).and_then(Token::ident) else { break };
                written.push(next.to_string());
                i += 3;
            }
            if written.len() > 1 {
                leaves.push((line, written, None));
            }
        }
        found.extend(leaves.into_iter().map(|(line, written, alias)| PathUse {
            line,
            absolute: resolve(&written, &module),
            written,
            alias,
        }));
    }
    found
}

type Leaf = (usize, Vec<String>, Option<String>);

/// Expands one `use` tree starting at `i` into its leaves; returns the index after it.
fn use_tree(tokens: &[Token], mut i: usize, prefix: &[String], leaves: &mut Vec<Leaf>) -> usize {
    let mut path = prefix.to_vec();
    let mut line = tokens.get(i).map_or(0, |t| t.line);
    while let Some(token) = tokens.get(i) {
        match &token.kind {
            Kind::Punct(':') => i += 1,
            Kind::Punct('*') => {
                path.push("*".to_string());
                i += 1;
            }
            Kind::Punct('{') => {
                let end = skip_group(tokens, i);
                i += 1;
                while i + 1 < end {
                    i = use_tree(tokens, i, &path, leaves);
                    if tokens.get(i).is_some_and(|t| t.is(',')) {
                        i += 1;
                    }
                }
                return end;
            }
            Kind::Ident(word) if word == "as" => {
                let alias = tokens.get(i + 1).and_then(Token::ident).map(str::to_string);
                leaves.push((line, path, alias));
                return i + 2;
            }
            Kind::Ident(word) => {
                if word != "self" || path.is_empty() {
                    path.push(word.clone());
                }
                line = token.line;
                i += 1;
            }
            _ => break,
        }
    }
    if path.len() > prefix.len() || !path.is_empty() {
        let alias = path.last().cloned();
        leaves.push((line, path, alias));
    }
    i
}

fn resolve(written: &[String], module: &[String]) -> Option<Vec<String>> {
    let (first, rest) = written.split_first()?;
    let known = |name: &str| LAYERS.iter().any(|group| group.contains(&name));
    match first.as_str() {
        "crate" | "plenum" => Some(rest.to_vec()),
        "self" | "super" => {
            let supers = written.iter().take_while(|s| *s == "super").count();
            let kept = module.len().checked_sub(supers)?;
            let rest = &written[supers.max(1)..];
            Some(module[..kept].iter().chain(rest).cloned().collect())
        }
        name if module.is_empty() && known(name) => Some(written.to_vec()),
        _ => None,
    }
}

fn rank(module: &str) -> Option<usize> {
    LAYERS.iter().position(|group| group.contains(&module))
}

pub fn layers(tree: &Tree) -> Vec<Violation> {
    const RULE: &str = "layers";
    let order: Vec<String> = LAYERS.iter().map(|group| group.join(" = ")).collect();
    let order = order.join(" < ");
    tree.each(|file| {
        let module = file.module();
        let Some(own) = module.first() else { return Vec::new() };
        let Some(own_rank) = rank(own) else {
            return vec![file.flag(
                1,
                RULE,
                format!(
                    "module `{own}` has no layer. Put the code in an existing module; if it truly \
                     is a new one, add it to LAYERS in tests/guardrails/rules.rs ({order})"
                ),
            )];
        };
        let mut found = Vec::new();
        for used in paths(file) {
            let Some(mut target) = used.absolute else { continue };
            if let Some(real) = target.first().and_then(|name| tree.root_exports.get(name)) {
                if rank(&target[0]).is_none() {
                    target.clone_from(real);
                }
            }
            let Some(first) = target.first() else { continue };
            let top_layer = Some(own_rank) >= rank("mcp");
            if first == "*" && !top_layer {
                found.push(file.flag(
                    used.line,
                    RULE,
                    "glob import of the crate root hides which layer is used. Import each name \
                     from the module that defines it, e.g. `use crate::error::Result`",
                ));
            }
            let allowed_up = own == "capability" && target == ["engine", "DatabaseType"];
            match rank(first) {
                Some(target_rank) if first != own && target_rank >= own_rank && !allowed_up => {
                    found.push(file.flag(
                        used.line,
                        RULE,
                        format!(
                            "`{own}` must not use `{}`: a module may use only layers before its \
                             own ({order}). Pass the value in as an argument, or move the shared \
                             type down into `{own}` or below",
                            used.written.join("::"),
                        ),
                    ));
                }
                _ => {}
            }
        }
        found
    })
}

pub fn engine_isolation(tree: &Tree) -> Vec<Violation> {
    const RULE: &str = "engine-isolation";
    tree.each(|file| {
        let module = file.module();
        if module == ["engine"] {
            return Vec::new();
        }
        let own_engine = module.get(1).filter(|_| is_engine_folder(&file.path));
        if own_engine.is_some_and(|name| !ENGINES.contains(&name.as_str())) {
            return vec![file.flag(
                1,
                RULE,
                "folders under src/engine/ are engines. Add a new engine to ENGINES in \
                 tests/guardrails/rules.rs; put engine-neutral code in a file, src/engine/<name>.rs",
            )];
        }
        let foreign = |name: &str| ENGINES.contains(&name) && own_engine.is_none_or(|e| e != name);
        let fix = if own_engine.is_some() {
            "Engines never name each other: write this engine's own copy, or move an engine-neutral \
             type to src/engine/mod.rs"
        } else {
            "Only src/engine/mod.rs picks an engine: call engine::validate_connection, \
             engine::introspect, engine::execute or engine::execute_sql"
        };
        let mut found = Vec::new();
        for used in paths(file) {
            let through_engine =
                used.written.windows(2).any(|pair| pair[0] == "engine" && foreign(&pair[1]));
            let resolved = used
                .absolute
                .is_some_and(|p| p.len() > 1 && p[0] == "engine" && foreign(&p[1]));
            let by_name = own_engine.is_some() && foreign(&used.written[0]);
            if through_engine || resolved || by_name {
                let name = used.written.join("::");
                found.push(file.flag(used.line, RULE, format!("`{name}` names a concrete engine. {fix}")));
            }
        }
        for token in file.code() {
            let Some(name) = token.ident() else { continue };
            let engine = name.strip_suffix("Engine").map(str::to_lowercase);
            if engine.is_some_and(|e| foreign(&e)) {
                found.push(file.flag(token.line, RULE, format!("`{name}` is a concrete engine type. {fix}")));
            }
        }
        found.sort();
        found.dedup_by_key(|v| v.line);
        found
    })
}

pub fn plain_comments(tree: &Tree) -> Vec<Violation> {
    tree.each(|file| {
        let plain = file.comments.iter().filter(|c| c.kind == CommentKind::Plain);
        plain
            .map(|c| {
                file.flag(
                    c.line,
                    "plain-comment",
                    "delete this comment. If it says what the code does, rename the code until it \
                     does not need saying; if it warns of a hazard, make it the name of a test that \
                     fails when the hazard returns; if callers need it, make it a short `///` doc",
                )
            })
            .collect()
    })
}

pub fn doc_length(tree: &Tree) -> Vec<Violation> {
    tree.each(|file| {
        let mut found = Vec::new();
        for c in &file.comments {
            let max = match c.kind {
                CommentKind::Plain => continue,
                CommentKind::ItemDoc => MAX_ITEM_DOC_LINES,
                CommentKind::ModuleDoc => MAX_MODULE_DOC_LINES,
            };
            if c.lines > max {
                found.push(file.flag(
                    c.line,
                    "doc-length",
                    format!(
                        "this doc comment has {} lines, the limit is {max}. Keep only what the \
                         signature cannot say; prove behaviour with tests instead of describing it",
                        c.lines
                    ),
                ));
            }
        }
        found
    })
}

/// Reads whole lines, because a tag is equally stale in a comment, a string or a test name.
pub fn ticket_tags(tree: &Tree) -> Vec<Violation> {
    tree.each(|file| {
        let lines = file.raw.lines().enumerate();
        lines
            .filter_map(|(n, line)| {
                let tag = find_tag(line)?;
                Some(file.flag(
                    n + 1,
                    "ticket-tag",
                    format!(
                        "remove `{tag}`: tickets and phases belong in the commit message, where \
                         `git blame` finds them"
                    ),
                ))
            })
            .collect()
    })
}

fn find_tag(line: &str) -> Option<String> {
    let lower = line.to_lowercase();
    ["ref-", "ref_", "phase "].iter().find_map(|marker| {
        lower.match_indices(marker).find_map(|(at, _)| {
            let starts_word =
                !lower[..at].chars().next_back().is_some_and(|c| c.is_ascii_alphanumeric());
            let digits: String =
                lower[at + marker.len()..].chars().take_while(char::is_ascii_digit).collect();
            (starts_word && !digits.is_empty()).then(|| format!("{marker}{digits}").to_uppercase())
        })
    })
}

const STATEMENTS: &[&str] = &[
    "SELECT",
    "INSERT",
    "UPDATE",
    "DELETE",
    "MERGE",
    "REPLACE",
    "CREATE",
    "DROP",
    "ALTER",
    "TRUNCATE",
    "WITH",
    "EXPLAIN",
    "SHOW",
    "DESCRIBE",
    "DESC",
    "PRAGMA",
    "CALL",
    "COPY",
    "ATTACH",
    "DETACH",
    "BEGIN",
    "START",
    "COMMIT",
    "ROLLBACK",
    "SAVEPOINT",
    "RELEASE",
    "GRANT",
    "REVOKE",
    "VACUUM",
    "ANALYZE",
    "SET",
    "RESET",
    "USE",
    "LOAD",
    "INSTALL",
    "KILL",
    "LOCK",
    "VALUES",
];
const CLAUSES: &[&str] = &[
    "FROM",
    "WHERE",
    "AND",
    "OR",
    "LIMIT",
    "OFFSET",
    "ORDER",
    "GROUP",
    "HAVING",
    "JOIN",
    "LEFT",
    "INNER",
    "UNION",
    "INTO",
    "RETURNING",
    "FOR",
];

fn first_word(text: &str) -> &str {
    let text = text.trim_start();
    let end = text.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(text.len());
    &text[..end]
}

/// SQL starts with an upper-case keyword and goes on like SQL, unlike "EXPLAIN failed: {e}".
fn looks_like_sql(text: &str) -> bool {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.contains("SELECT ") && text.contains(" FROM ") {
        return true;
    }
    let word = first_word(&text);
    if !STATEMENTS.contains(&word) && !CLAUSES.contains(&word) {
        return false;
    }
    let rest = &text[text.find(word).unwrap_or(0) + word.len()..];
    let Some(rest) = rest.strip_prefix(' ') else { return false };
    let next = rest.chars().next().unwrap_or('{');
    let is_call = rest.split_once('(').is_some_and(|(name, _)| name == first_word(rest));
    !next.is_ascii_lowercase()
        || is_call
        || [" = ", " FROM ", " INTO ", " SET ", " VALUES "].iter().any(|part| text.contains(part))
}

pub fn sql_text(tree: &Tree) -> Vec<Violation> {
    const MACROS: &[&str] = &["format", "format_args", "write", "writeln", "concat"];
    tree.each(|file| {
        let is_builder = is_engine_folder(&file.path) && file.path.ends_with("/sql.rs");
        if is_builder || file.is_under("src/capability") {
            return Vec::new();
        }
        let tokens = file.code();
        let at = |i: usize, c: char| tokens.get(i).is_some_and(|t| t.is(c));
        let mut found = Vec::new();
        for (i, token) in tokens.iter().enumerate() {
            let line = match &token.kind {
                Kind::Ident(name) if MACROS.contains(&name.as_str()) && at(i + 1, '!') => {
                    let body = &tokens[i + 2..skip_group(tokens, i + 2)];
                    body.iter().filter_map(Token::text).any(looks_like_sql).then_some(token.line)
                }
                Kind::Ident(name) if name == "push_str" && at(i + 1, '(') => {
                    let text = tokens.get(i + 2).and_then(Token::text);
                    text.is_some_and(looks_like_sql).then_some(token.line)
                }
                Kind::Str(text) if looks_like_sql(text) => {
                    let converted = at(i + 1, '.') && at(i + 3, '(') && at(i + 4, ')');
                    let next = if converted { i + 5 } else { i + 1 };
                    at(next, '+').then_some(token.line)
                }
                _ => None,
            };
            found.extend(line.map(|line| {
                file.flag(
                    line,
                    "sql-text",
                    "SQL is assembled from text here. Add a typed builder to this engine's \
                     src/engine/<engine>/sql.rs that quotes identifiers and literals, and call it",
                )
            }));
        }
        found
    })
}

pub fn sql_classification(tree: &Tree) -> Vec<Violation> {
    const INSPECT: &[&str] = &[
        "starts_with",
        "ends_with",
        "contains",
        "strip_prefix",
        "strip_suffix",
        "find",
        "rfind",
        "matches",
        "split_once",
        "eq_ignore_ascii_case",
    ];
    const FOLD: &[&str] =
        &["to_uppercase", "to_lowercase", "to_ascii_uppercase", "to_ascii_lowercase"];
    tree.each(|file| {
        if file.is_under("src/capability") {
            return Vec::new();
        }
        let tokens = file.code();
        let at = |i: usize, c: char| tokens.get(i).is_some_and(|t| t.is(c));
        let mut found = Vec::new();
        for (i, token) in tokens.iter().enumerate() {
            let hit = match &token.kind {
                Kind::Ident(name) if i > 0 && at(i - 1, '.') && at(i + 1, '(') => {
                    let args = &tokens[i + 2..skip_group(tokens, i + 1)];
                    let inspects = INSPECT.contains(&name.as_str());
                    let keyword = args.iter().filter_map(Token::text).any(starts_with_keyword);
                    (inspects && keyword)
                        || ((inspects || FOLD.contains(&name.as_str()))
                            && receiver_is_sql(tokens, i - 1))
                }
                Kind::Str(text) if STATEMENTS.contains(&text.as_str()) => {
                    let before = |a, b| i > 1 && at(i - 2, a) && at(i - 1, b);
                    let pattern = (i > 0 && at(i - 1, '|')) || at(i + 1, '|');
                    let compared = before('=', '=') || before('!', '=');
                    pattern || compared || at(i + 1, '=') || at(i + 1, '!')
                }
                _ => false,
            };
            if hit {
                found.push(file.flag(
                    token.line,
                    "sql-classification",
                    "SQL text is inspected here. Only src/capability decides what a statement is: \
                     take a ReadOnlySql and ask it, or add the fact you need to its checker",
                ));
            }
        }
        found.dedup_by_key(|v| v.line);
        found
    })
}

fn starts_with_keyword(text: &str) -> bool {
    const LOWER: &[&str] =
        &["select", "insert", "update", "delete", "create", "drop", "alter", "truncate", "pragma"];
    let word = first_word(text);
    let is_clause = matches!(word, "INTO" | "FROM" | "WHERE" | "RETURNING" | "FOR" | "LIMIT");
    STATEMENTS.contains(&word) || is_clause || LOWER.contains(&text.trim())
}

/// Walks a method chain back from the dot at `dot`, looking for a variable that holds SQL.
fn receiver_is_sql(tokens: &[Token], dot: usize) -> bool {
    let mut depth = 0usize;
    for token in tokens[..dot].iter().rev() {
        match &token.kind {
            Kind::Punct(')' | ']') => depth += 1,
            Kind::Punct('(' | '[') if depth > 0 => depth -= 1,
            _ if depth > 0 => {}
            Kind::Punct('.' | '?') => {}
            Kind::Ident(name) => {
                let named = |w: &str| {
                    name == w
                        || name.ends_with(&format!("_{w}"))
                        || name.starts_with(&format!("{w}_"))
                };
                if ["sql", "query", "statement"].into_iter().any(named) {
                    return true;
                }
            }
            _ => return false,
        }
    }
    false
}

pub fn file_size(tree: &Tree) -> Vec<Violation> {
    tree.each(|file| {
        let lines = file.raw.lines().count() - file.split.test_lines.len();
        if lines <= MAX_CODE_LINES {
            return Vec::new();
        }
        vec![file.flag(
            1,
            "file-size",
            format!(
                "{lines} lines outside tests, the limit is {MAX_CODE_LINES}. Split it into a folder \
                 of modules, one per responsibility, so a reader can load one without the rest"
            ),
        )]
    })
}

/// Clippy accepts `#![allow]` and any `#[expect]`; this decides who may use them.
pub fn lint_escapes(tree: &Tree) -> Vec<Violation> {
    const RULE: &str = "lint-escape";
    tree.each(|file| {
        let tokens = file.code();
        let mut found = Vec::new();
        for i in 0..tokens.len() {
            let inner = tokens.get(i + 1).is_some_and(|t| t.is('!'));
            let open = i + 1 + usize::from(inner);
            if !tokens[i].is('#') || !tokens.get(open).is_some_and(|t| t.is('[')) {
                continue;
            }
            let body = &tokens[open + 1..skip_group(tokens, open)];
            let words: Vec<&str> = body.iter().filter_map(Token::ident).collect();
            if words.starts_with(&["cfg_attr", "test"]) {
                continue;
            }
            let line = tokens[i].line;
            if words.contains(&"allow") {
                found.push(file.flag(
                    line,
                    RULE,
                    "`allow` hides a lint for good. Fix the code; if \
                    that is impossible, use `#[expect(lint, reason = \"...\")]` on the one item",
                ));
            } else if words.contains(&"expect") && inner {
                found.push(file.flag(
                    line,
                    RULE,
                    "`#![expect]` covers a whole module. Put \
                    `#[expect(lint, reason = \"...\")]` on the one item that needs it",
                ));
            } else if words.contains(&"expect") {
                for (lint, owners) in EFFECT_OWNERS {
                    let owned = owners.iter().any(|owner| file.path.starts_with(owner));
                    if words.contains(lint) && !owned {
                        let owners = if owners.is_empty() {
                            "no file".to_string()
                        } else {
                            owners.join(", ")
                        };
                        found.push(file.flag(
                            line,
                            RULE,
                            format!(
                                "only {owners} may expect `{lint}`. Call a function that file \
                                 already offers, or add one there"
                            ),
                        ));
                    }
                }
            }
        }
        found
    })
}

const DOC_ROOTS: &[&str] =
    &["src/", "tests/", "scripts/", "benches/", "examples/", "schemas/", ".github/", ".cargo/"];

/// Paths a Markdown file names, including those drawn as a `├──` tree under a `folder/` line.
fn named_paths(text: &str) -> Vec<(usize, String)> {
    let in_path = |c: char| c.is_alphanumeric() || "_./{},*-".contains(c);
    let mut found = Vec::new();
    let mut tree_path: Vec<String> = Vec::new();
    let mut tree_indent = 0;
    for (n, line) in text.lines().enumerate() {
        if let Some((branch, name)) = line.split_once("── ") {
            let name = name.split_whitespace().next().unwrap_or("");
            let column = branch.chars().count().saturating_sub(1 + tree_indent);
            if !tree_path.is_empty() && branch.trim_end().ends_with(['├', '└']) {
                tree_path.truncate(1 + column / 4);
                tree_path.push(name.trim_end_matches('/').to_string());
                found.push((n + 1, tree_path.join("/")));
                continue;
            }
        }
        tree_path.clear();
        let folder = line.trim();
        if DOC_ROOTS.iter().any(|root| folder.starts_with(root)) && folder.ends_with('/') {
            tree_path = vec![folder.trim_end_matches('/').to_string()];
            tree_indent = line.chars().take_while(|c| c.is_whitespace()).count();
        }
        for word in line.split(|c: char| !in_path(c)) {
            let word = word.trim_end_matches(['.', ',']);
            let is_doc = word
                .strip_suffix(".md")
                .is_some_and(|name| !name.is_empty() && !name.contains('/'));
            if is_doc || DOC_ROOTS.iter().any(|root| word.starts_with(root)) {
                found.extend(expand_braces(word).into_iter().map(|path| (n + 1, path)));
            }
        }
    }
    found
}

fn expand_braces(word: &str) -> Vec<String> {
    let parts = word.split_once('{').and_then(|(head, rest)| {
        let (choices, tail) = rest.split_once('}')?;
        Some((head, choices, tail))
    });
    let Some((head, choices, tail)) = parts else { return vec![word.to_string()] };
    choices.split(',').flat_map(|choice| expand_braces(&format!("{head}{choice}{tail}"))).collect()
}

pub fn doc_paths(path: &str, text: &str, exists: impl Fn(&str) -> bool) -> Vec<Violation> {
    let mut found = Vec::new();
    for (line, named) in named_paths(text) {
        let fixed = named.split('*').next().unwrap_or("");
        let fixed =
            if named.contains('*') { fixed.rsplit_once('/').map_or("", |p| p.0) } else { fixed };
        if !exists(fixed) {
            found.push(Violation {
                path: path.to_string(),
                line,
                rule: "doc-path",
                fix: format!(
                    "`{named}` does not exist. Update the text to the current path, or delete the \
                     sentence if what it describes is gone"
                ),
            });
        }
    }
    found
}

/// Links that start with `/` are not checked: the changelog has some to a private issue tracker.
pub fn doc_links(path: &str, text: &str, exists: impl Fn(&str) -> bool) -> Vec<Violation> {
    let mut found = Vec::new();
    for (n, line) in text.lines().enumerate() {
        for link in line.split("](").skip(1) {
            let target = link.split([')', '#', ' ']).next().unwrap_or("");
            let relative = !target.is_empty() && !target.contains(':') && !target.starts_with('/');
            if relative && !exists(target) {
                found.push(Violation {
                    path: path.to_string(),
                    line: n + 1,
                    rule: "doc-link",
                    fix: format!("`{target}` does not exist. Link to the current file, or add it"),
                });
            }
        }
    }
    found
}
