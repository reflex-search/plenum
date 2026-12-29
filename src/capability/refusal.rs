//! Why a statement is refused, in words that an agent can act on.
//!
//! Every rule returns its reason with its verdict, so the two cannot disagree.

use super::token::{after, called_names, Kind, Token};

/// `Err` holds the reason. It follows "cannot execute this query: ".
pub type Verdict = Result<(), String>;

/// A word that may start a statement, and the rule for the statement.
pub type Statement = (&'static str, fn(&[Token]) -> Verdict);

/// Judge `tokens` by the rule for its first word. Without such a rule it is refused.
pub fn judge(tokens: &[Token], allowed: &[Statement], place: &str) -> Verdict {
    let Some(first) = tokens.first() else { return Err(format!("{place} is missing")) };
    if let Some((_, rule)) = allowed.iter().find(|(word, _)| first.is_word(word)) {
        return rule(tokens);
    }
    let (start, advice) = match first.kind {
        _ if first.is_symbol("(") => (
            "a parenthesis",
            "; remove the parentheses around SELECT, or put the whole statement into \
             SELECT * FROM (...) AS t",
        ),
        _ if first.is_word("TABLE") => {
            (first.text, "; write SELECT * FROM and the name of the table instead")
        }
        _ if first.is_word("VALUES") => (
            first.text,
            "; write SELECT and the values instead, and join several rows with UNION ALL",
        ),
        Kind::Word => (first.text, ""),
        _ => ("something other than a word", ""),
    };
    let allowed: Vec<_> = allowed.iter().map(|(word, _)| *word).collect();
    Err(format!(
        "{place} starts with {start}, which is not a known read statement here (allowed: {}){advice}",
        allowed.join(", ")
    ))
}

pub fn require_more_than_one_word(statement: &[Token]) -> Verdict {
    match statement {
        [_, _, ..] => Ok(()),
        _ => Err(format!("nothing follows {}", first_word(statement))),
    }
}

/// Refuses `words` outside quotes. `functions` are those that are harmless when called.
/// `quoted` writes a word as a quoted name of the engine.
pub fn refuse_words(
    statement: &[Token],
    words: &[&str],
    functions: &[&str],
    quoted: fn(&str) -> String,
) -> Verdict {
    let found = statement.iter().enumerate().find(|(index, token)| {
        let called = statement.get(index + 1).is_some_and(|next| next.is_symbol("("));
        token.is_one_of(words) && !(called && token.is_one_of(functions))
    });
    found.map_or(Ok(()), |(_, token)| {
        Err(format!(
            "it contains the word {}, which is refused everywhere outside quotes; \
             if it is meant as a name, quote it as {}",
            token.text.to_uppercase(),
            quoted(token.text)
        ))
    })
}

pub fn in_double_quotes(name: &str) -> String {
    format!("\"{name}\"")
}

pub fn refuse_row_locks(statement: &[Token], clauses: &[&[&str]]) -> Verdict {
    let has = |clause: &&&[&str]| {
        statement.windows(clause.len()).any(|window| after(window, clause).is_some())
    };
    clauses.iter().find(has).map_or(Ok(()), |clause| {
        Err(format!("it locks rows with {}; leave that clause out", clause.join(" ")))
    })
}

pub fn refuse_functions(statement: &[Token], is_forbidden: impl Fn(&str) -> bool) -> Verdict {
    called_names(statement).find(|name| is_forbidden(name)).map_or(Ok(()), |name| {
        Err(format!(
            "it calls the function {}, which can have side effects or run SQL that this check \
             cannot see",
            name.to_lowercase()
        ))
    })
}

/// For a statement such as `BEGIN` that starts well, but may go on in a way no rule knows.
pub fn require_known_form(statement: &[Token], is_known: bool) -> Verdict {
    if is_known {
        return Ok(());
    }
    Err(format!("this form of {} is not known to be read-only", first_word(statement)))
}

fn first_word<'a>(statement: &[Token<'a>]) -> &'a str {
    statement.first().map_or("", |token| token.text)
}

/// `bare` and `with_argument` say in which forms the pragma only reads.
pub fn refused_pragma(name: &Token, bare: bool, with_argument: bool) -> String {
    let name = name.text;
    let form = match (bare, with_argument) {
        (false, false) => {
            return format!("PRAGMA {name} is not on the list of pragmas that only read");
        }
        (true, false) => format!("PRAGMA {name}"),
        (false, true) => format!("PRAGMA {name}(argument)"),
        (true, true) => format!("PRAGMA {name} or PRAGMA {name}(argument)"),
    };
    format!("this pragma is allowed only in the form {form}")
}
