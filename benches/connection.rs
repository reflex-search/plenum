//! Cost of opening and validating a connection.

#![allow(
    clippy::as_conversions,
    clippy::disallowed_macros,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::expect_used,
    clippy::panic,
    clippy::print_stderr,
    clippy::print_stdout,
    clippy::unwrap_used,
    reason = "test code"
)]

use criterion::{black_box, criterion_group, criterion_main, Criterion};
use plenum::{ConnectionConfig, DatabaseEngine, Deadline};

#[cfg(feature = "sqlite")]
use plenum::engine::sqlite::SqliteEngine;

#[cfg(feature = "sqlite")]
fn bench_sqlite_connection_validation(c: &mut Criterion) {
    let temp_file = std::env::temp_dir().join("bench_connection.db");
    let _ = std::fs::remove_file(&temp_file);

    {
        use rusqlite::Connection;
        let _conn = Connection::open(&temp_file).expect("Failed to create database");
    }

    let config = ConnectionConfig::sqlite(temp_file.clone());

    let runtime = tokio::runtime::Runtime::new().unwrap();

    c.bench_function("sqlite_validate_connection", |b| {
        b.iter(|| {
            let result = runtime.block_on(SqliteEngine::validate_connection(
                black_box(&config),
                Deadline::default(),
            ));
            assert!(result.is_ok());
            result
        });
    });

    let _ = std::fs::remove_file(&temp_file);
}

#[cfg(feature = "sqlite")]
criterion_group!(benches, bench_sqlite_connection_validation);

#[cfg(not(feature = "sqlite"))]
criterion_group!(benches,);

criterion_main!(benches);
