//! Writes `schemas/*.json` from the output types. Run after changing one;
//! `tests/schema_drift.rs` fails until then.

use plenum::{
    ConnectSaveResult, ConnectionInfo, ErrorEnvelope, IntrospectResult, QueryResult,
    SuccessEnvelope,
};
use schemars::schema_for;
use std::fs;

#[expect(clippy::disallowed_methods, reason = "writes the checked-in schemas")]
fn main() -> std::io::Result<()> {
    let schemas: &[(&str, schemars::schema::RootSchema)] = &[
        ("schemas/error_envelope.json", schema_for!(ErrorEnvelope)),
        ("schemas/connect_success.json", schema_for!(SuccessEnvelope<ConnectionInfo>)),
        ("schemas/connect_save_success.json", schema_for!(SuccessEnvelope<ConnectSaveResult>)),
        ("schemas/introspect_success.json", schema_for!(SuccessEnvelope<IntrospectResult>)),
        ("schemas/query_success.json", schema_for!(SuccessEnvelope<QueryResult>)),
    ];

    for (path, schema) in schemas {
        fs::write(path, format!("{}\n", serde_json::to_string_pretty(schema)?))?;
    }
    Ok(())
}
