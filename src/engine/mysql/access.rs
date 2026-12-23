//! Which rights to write the connected user holds.

use std::collections::BTreeSet;

use mysql_async::prelude::Queryable;
use mysql_async::{Conn, Row};

use super::error::query_error;
use super::sql;
use super::values::column;
use crate::capability::token::{after, lex, Comments, Dialect, DoubleQuotes, Kind, Sigils, Token};
use crate::engine::{Right, WriteAccess};
use crate::error::Result;

/// How the server quotes names in `SHOW GRANTS`. It prints `"` only under `ANSI_QUOTES`.
const QUOTING: Dialect = Dialect {
    backslash_text: false,
    double_quotes: DoubleQuotes::Name,
    name_quotes: b"`",
    sigils: Sigils::Plain,
    comments: Comments::MySql,
    digit_led_names: true,
};

/// Privileges that change nothing beyond the session. Any other name counts as able to write.
const READS: &[&str] = &[
    "CREATE TEMPORARY TABLES",
    "PROCESS",
    "REPLICATION CLIENT",
    "REPLICATION SLAVE",
    "SELECT",
    "SHOW DATABASES",
    "SHOW VIEW",
    "SHOW_ROUTINE",
    "USAGE",
];

/// One row of `SHOW GRANTS`.
#[derive(Debug, PartialEq)]
pub(super) enum Grant {
    Rights(Vec<Right>),
    /// Roles as the server printed them, ready to be used in a statement.
    Roles(String),
}

/// Reads catalogs only. A failure makes the answer unknown, not the connection test fail.
pub(super) async fn write_access(conn: &mut Conn) -> WriteAccess {
    let mut rights = BTreeSet::new();
    if let Err(e) = add_write_rights(conn, &mut rights).await {
        rights.insert(Right::Unclear(e.message()));
    }
    WriteAccess::from_rights(rights)
}

/// Every granted role counts, also when it is not a default role: `SET ROLE` activates it.
async fn add_write_rights(conn: &mut Conn, rights: &mut BTreeSet<Right>) -> Result<()> {
    let roles = add_grants(conn, sql::GRANTS, rights).await?;
    if !roles.is_empty() {
        add_grants(conn, &sql::grants_with_roles(&roles.join(",")), rights).await?;
        for role in first_column(conn, sql::ADMINISTERED_ROLES).await? {
            rights.insert(Right::Server(format!("ADMIN OPTION on role {role}")));
        }
    }
    if rights.is_empty() {
        add_unlisted_rights(conn, !roles.is_empty(), rights).await?;
    }
    Ok(())
}

/// The server also applies grants to other accounts that match the login: the same name with a
/// wider host, and the anonymous user. `SHOW GRANTS` leaves them out. They work only while no role
/// is active.
async fn add_unlisted_rights(
    conn: &mut Conn,
    has_roles: bool,
    rights: &mut BTreeSet<Right>,
) -> Result<()> {
    if has_roles {
        let failed = |e| query_error("deactivate the session's roles", &e);
        conn.query_drop(sql::DEACTIVATE_ROLES).await.map_err(failed)?;
    }
    let effective = first_column(conn, sql::EFFECTIVE_RIGHTS).await?;
    rights.extend(effective.into_iter().map(Right::Object));
    for database in first_column(conn, sql::UNEXPLAINED_DATABASES).await? {
        let text = format!("the grant on database {database} is not in SHOW GRANTS");
        rights.insert(Right::Unclear(text));
    }
    Ok(())
}

/// Adds the rights that `query` lists and returns the roles it lists.
async fn add_grants(
    conn: &mut Conn,
    query: &str,
    rights: &mut BTreeSet<Right>,
) -> Result<Vec<String>> {
    let mut roles = Vec::new();
    for row in first_column(conn, query).await? {
        match read_grant(&row) {
            Some(Grant::Rights(found)) => rights.extend(found),
            Some(Grant::Roles(found)) => roles.push(found),
            None => {
                rights.insert(Right::Unclear("a grant has an unknown form".to_string()));
            }
        }
    }
    Ok(roles)
}

async fn first_column(conn: &mut Conn, query: &str) -> Result<Vec<String>> {
    let failed = |e| query_error("read the user's rights", &e);
    let rows: Vec<Row> = conn.query(query).await.map_err(failed)?;
    rows.iter().map(|row| column(row, 0, "grant")).collect()
}

/// `None` when the row has no certain reading. A `REVOKE` only narrows a grant that is listed too.
pub(super) fn read_grant(row: &str) -> Option<Grant> {
    let mut tokens = lex(row, &QUOTING).ok()?;
    tokens.retain(|token| token.kind != Kind::Space);
    if after(&tokens, &["REVOKE"]).is_some() {
        return Some(Grant::Rights(Vec::new()));
    }
    let grant = after(&tokens, &["GRANT"])?;
    let (names, rest) = grant.split_at(grant.iter().position(|t| t.is_one_of(&["ON", "TO"]))?);
    let rest = match rest {
        [to, ..] if to.is_word("TO") => {
            return Some(Grant::Roles(row.get(names.first()?.start..to.start)?.trim().to_string()))
        }
        [_, rest @ ..] => rest,
        [] => return None,
    };
    let (scope, grantee) = rest.split_at(rest.iter().position(|t| t.is_word("TO"))?);
    let scope: String = scope.iter().map(scope_part).collect();

    let mut rights = Vec::new();
    let mut in_columns = false;
    for right in names.split(|t| {
        in_columns = t.is_symbol("(") || (in_columns && !t.is_symbol(")"));
        !in_columns && t.is_symbol(",")
    }) {
        let words: Vec<&str> =
            right.iter().take_while(|t| t.kind == Kind::Word).map(|t| t.text).collect();
        let columns: Vec<&Token> = right.iter().filter(|t| t.kind == Kind::QuotedName).collect();
        let name = words.join(" ");
        if name.is_empty() {
            return None;
        }
        if columns.is_empty() {
            rights.extend(judge(&name, &scope, &scope));
        }
        for column in columns {
            rights.extend(judge(&name, &scope, &format!("{scope}({})", plain(column))));
        }
    }
    if grantee.windows(2).any(|pair| after(pair, &["GRANT", "OPTION"]).is_some()) {
        rights.extend(judge("GRANT OPTION", &scope, &scope));
    }
    Some(Grant::Rights(rights))
}

/// A stored routine runs with the rights of its author, so `EXECUTE` may or may not write.
fn judge(name: &str, scope: &str, object: &str) -> Option<Right> {
    let text = format!("{name} on {object}");
    match name {
        _ if READS.contains(&name) => None,
        "EXECUTE" => Some(Right::Unclear(text)),
        _ if scope == "*.*" => Some(Right::Server(text)),
        _ => Some(Right::Object(text)),
    }
}

fn scope_part(token: &Token) -> String {
    if token.is_one_of(&["FUNCTION", "PROCEDURE", "TABLE"]) {
        format!("{} ", token.text.to_ascii_lowercase())
    } else {
        plain(token)
    }
}

/// The name without quotes when it reads the same without them.
fn plain(token: &Token) -> String {
    let name = token.text.trim_matches(['`', '"']);
    let is_simple = !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_');
    if is_simple { name } else { token.text }.to_string()
}
