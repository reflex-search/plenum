//! What `SQLite` keeps only in the text of `CREATE TABLE` and `CREATE INDEX`: checks, generated
//! columns and indexed expressions.
//!
//! The server has accepted the text, `CHECK` and `AS` are reserved words, and an expression is
//! always in parentheses. So one of these words directly inside the table's own parentheses can
//! only start a check or the expression of a generated column.

use crate::capability::dialects;
use crate::capability::token::{lex, Kind, Token};
use crate::engine::{CheckConstraintInfo, DatabaseType};
use crate::error::{PlenumError, Result};

#[derive(Debug, Default)]
pub(super) struct Definition {
    pub checks: Vec<CheckConstraintInfo>,
    /// The expression of each generated column, in column order.
    pub generated: Vec<String>,
}

fn tokens<'a>(owner: &str, text: &'a str) -> Result<Vec<Token<'a>>> {
    let mut tokens = Vec::new();
    for dialect in dialects(DatabaseType::SQLite) {
        tokens = lex(text, dialect).map_err(|error| {
            PlenumError::engine_error(
                "sqlite",
                format!(
                    "Cannot read the CREATE statement of '{owner}': {} at byte {}",
                    error.reason, error.at
                ),
            )
        })?;
    }
    tokens.retain(|token| !matches!(token.kind, Kind::Space | Kind::Comment));
    Ok(tokens)
}

/// The parts of an index as its text writes them: what stands between the commas directly inside
/// the first parentheses.
pub(super) fn index_parts(index: &str, text: &str) -> Result<Vec<String>> {
    let mut parts = Vec::new();
    let mut depth = 0_usize;
    let mut start = 0;
    for token in tokens(index, text)? {
        let closes = token.is_symbol(")");
        if depth == 1 && (closes || token.is_symbol(",")) {
            parts.push(text.get(start..token.start).unwrap_or_default().trim().to_string());
            start = token.start + 1;
            if closes {
                break;
            }
        } else if closes {
            depth = depth.saturating_sub(1);
        } else if token.is_symbol("(") {
            depth += 1;
            if depth == 1 {
                start = token.start + 1;
            }
        }
    }
    Ok(parts)
}

pub(super) fn read(table: &str, text: &str) -> Result<Definition> {
    let tokens = tokens(table, text)?;
    let mut found = Definition::default();
    let mut depth = 0_usize;
    let mut opened = 0;
    for (index, token) in tokens.iter().enumerate() {
        if token.is_symbol("(") {
            depth += 1;
            if depth == 2 {
                opened = index;
            }
        }
        if !token.is_symbol(")") {
            continue;
        }
        depth = depth.saturating_sub(1);
        if depth != 1 {
            continue;
        }
        let Some([before @ .., word, open]) = tokens.get(..=opened) else { continue };
        let expression = text.get(open.start + 1..token.start).unwrap_or_default().trim();
        if word.is_word("AS") {
            found.generated.push(expression.to_string());
        }
        if word.is_word("CHECK") {
            let name = match before {
                [.., constraint, name] if constraint.is_word("CONSTRAINT") => unquote(name.text),
                _ => format!("check_{table}_{}", found.checks.len()),
            };
            found.checks.push(CheckConstraintInfo { name, expression: expression.to_string() });
        }
    }
    Ok(found)
}

/// The name that `SQLite` reads in `text`, which may be delimited by any of its quotes.
fn unquote(text: &str) -> String {
    let inner = |quote: char| text.strip_prefix(quote)?.strip_suffix(quote);
    for quote in ['"', '`', '\''] {
        if let Some(name) = inner(quote) {
            return name.replace(&format!("{quote}{quote}"), &quote.to_string());
        }
    }
    text.trim_start_matches('[').trim_end_matches(']').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checks(text: &str) -> Vec<(String, String)> {
        let found = read("t", text).expect("read").checks;
        found.into_iter().map(|check| (check.name, check.expression)).collect()
    }

    fn pairs(expected: &[(&str, &str)]) -> Vec<(String, String)> {
        expected.iter().map(|(name, text)| (name.to_string(), text.to_string())).collect()
    }

    #[test]
    fn checks_are_found_only_where_sqlite_reads_one() {
        let text = "CREATE TABLE \"check (a)\" (
            a INT CHECK (a > (1 + 2)) NOT NULL, -- CHECK (no)
            \"check\" DECIMAL(10, 2) DEFAULT (1) CONSTRAINT positive check(\"check\" > 0),
            b TEXT DEFAULT 'CHECK (no)' CHECK (b <> ')' /* ) */ AND b <> '('),
            c INT REFERENCES other (a) CONSTRAINT ignored CONSTRAINT used CHECK (c IN (1, 2)),
            CONSTRAINT 'it''s' CHECK (a <> c), CONSTRAINT [x y] CHECK (1), CHECK (2)
        ) STRICT";
        let expected = [
            ("check_t_0", "a > (1 + 2)"),
            ("positive", "\"check\" > 0"),
            ("check_t_2", "b <> ')' /* ) */ AND b <> '('"),
            ("used", "c IN (1, 2)"),
            ("it's", "a <> c"),
            ("x y", "1"),
            ("check_t_6", "2"),
        ];
        assert_eq!(checks(text), pairs(&expected));
    }

    #[test]
    fn generated_expressions_are_in_column_order() {
        let text = "CREATE TABLE t (\"as\" INT, b INT GENERATED ALWAYS AS (\"as\" * 2) STORED, \
                    c TEXT AS ('AS (no)' || b), d INT CHECK (d > CAST(b AS INT)))";
        let found = read("t", text).expect("read");
        assert_eq!(found.generated, ["\"as\" * 2", "'AS (no)' || b"]);
        assert_eq!(checks(text), pairs(&[("check_t_0", "d > CAST(b AS INT)")]));
    }

    #[test]
    fn text_without_one_reading_is_an_error_that_names_the_table() {
        let error = read("t", "CREATE TABLE t (a INT CHECK (a > 1)) /* open").expect_err("error");
        assert!(error.message().contains("'t'"), "{}", error.message());
    }
}
