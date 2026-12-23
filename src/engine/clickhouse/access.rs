//! Which rights to write the connected user holds.

use std::collections::BTreeSet;

use super::connect::Session;
use super::{introspect, sql};
use crate::capability::dialects;
use crate::capability::token::{after, lex, Kind, Token};
use crate::engine::{DatabaseType, Right, WriteAccess};
use crate::error::Result;

/// Privileges that change nothing beyond the session, or nothing by themselves. Any other name
/// counts as able to write, also one that lets the server write to a file or to another server.
const READS: &[&str] = &[
    "CHECK",
    "CLUSTER",
    "CREATE ARBITRARY TEMPORARY TABLE",
    "CREATE TEMPORARY TABLE",
    "INTROSPECTION",
    "NONE",
    "READ",
    "SELECT",
    "SHOW",
    "TABLE ENGINE",
    "USAGE",
    "addressToLine",
    "addressToLineWithInlines",
    "addressToSymbol",
    "demangle",
    "dictGet",
    "displaySecretsInShowAndSelect",
];

/// Reads grants only. A failure makes the answer unknown, not the connection test fail.
pub(super) async fn write_access(session: &Session) -> WriteAccess {
    let mut rights = BTreeSet::new();
    if let Err(e) = add_write_rights(session, &mut rights).await {
        rights.insert(Right::Unclear(e.message()));
    }
    WriteAccess::from_rights(rights)
}

/// The list with the roles' rights leaves out the roles themselves, which the other one names.
async fn add_write_rights(session: &Session, rights: &mut BTreeSet<Right>) -> Result<()> {
    for query in [sql::GRANTS, sql::GRANTS_WITH_ROLES] {
        for row in introspect::names(session, query, &[]).await? {
            let unknown = || vec![Right::Unclear("a grant has an unknown form".to_string())];
            rights.extend(read_grant(&row).unwrap_or_else(unknown));
        }
    }
    Ok(())
}

/// The rights to write in one row of `SHOW GRANTS`, or `None` when it has no certain reading. A
/// `REVOKE` only narrows a grant that is listed too.
pub(super) fn read_grant(row: &str) -> Option<Vec<Right>> {
    let mut tokens = lex(row, dialects(DatabaseType::ClickHouse).first()?).ok()?;
    tokens.retain(|token| token.kind != Kind::Space);
    if after(&tokens, &["REVOKE"]).is_some() {
        return Some(Vec::new());
    }
    let grant = after(&tokens, &["GRANT"])?;
    let (grant, grantee) = grant.split_at(grant.iter().rposition(|token| token.is_word("TO"))?);
    let may_pass_on = grantee.len() > 2 && grantee.last()?.is_word("OPTION");
    let Some(on) = grant.iter().position(|token| token.is_word("ON")) else {
        let roles = text_of(row, grant)?;
        let administered = Right::Server(format!("ADMIN OPTION on role {roles}"));
        return Some(may_pass_on.then_some(administered).into_iter().collect());
    };
    let (privileges, scope) = grant.split_at(on);
    let scope = text_of(row, scope.get(1..)?)?;

    let mut rights = Vec::new();
    let mut in_columns = false;
    for privilege in privileges.split(|token| {
        in_columns = token.is_symbol("(") || in_columns && !token.is_symbol(")");
        !in_columns && token.is_symbol(",")
    }) {
        let words = privilege.iter().take_while(|token| token.kind == Kind::Word).count();
        let (name, columns) = privilege.split_at(words);
        let name = text_of(row, name)?;
        let columns = text_of(row, columns).unwrap_or_default();
        if !READS.contains(&name) && !privilege.first()?.is_word("SHOW") {
            rights.push(judge(name, scope, columns));
        }
    }
    if may_pass_on {
        rights.push(judge("GRANT OPTION", scope, ""));
    }
    Some(rights)
}

fn judge(privilege: &str, scope: &str, columns: &str) -> Right {
    let right = format!("{privilege} on {scope}{columns}");
    if matches!(scope, "*" | "*.*") {
        Right::Server(right)
    } else {
        Right::Object(right)
    }
}

/// The part of `row` that `tokens` cover, or `None` when there are none.
fn text_of<'a>(row: &'a str, tokens: &[Token]) -> Option<&'a str> {
    let last = tokens.last()?;
    row.get(tokens.first()?.start..last.start + last.text.len())
}
