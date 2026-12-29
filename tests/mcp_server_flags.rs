//! The `plenum mcp` flags that a tool call cannot override: `--locked` and the ceilings.

#![allow(
    clippy::as_conversions,
    clippy::disallowed_macros,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code"
)]
#![cfg(feature = "sqlite")]

use serde_json::{json, Value};
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

/// A project with the databases `app` and `other`, and two servers that nobody listens on.
struct Project {
    root: PathBuf,
}

impl Project {
    fn new(tag: &str) -> Self {
        let root = std::env::temp_dir().join(format!("plenum-flags-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(".plenum")).expect("create project");
        let project = Self { root };
        for (name, table) in [("app", "users"), ("other", "secrets")] {
            let sql = format!(
                "CREATE TABLE {table} (id INTEGER PRIMARY KEY, name TEXT);
                 INSERT INTO {table} (name) VALUES ('a'), ('b'), ('c');"
            );
            rusqlite::Connection::open(project.path(&format!("{name}.db")))
                .and_then(|db| db.execute_batch(&sql))
                .expect("seed database");
        }
        let server = |database: &str| {
            json!({
                "engine": "postgres", "host": "127.0.0.1", "port": 1, "user": "u",
                "password": "p", "database": database
            })
        };
        let config = json!({
            "connections": {
                "app": { "engine": "sqlite", "file": project.path("app.db") },
                "other": { "engine": "sqlite", "file": project.path("other.db") },
                "one-database": server("d"),
                "any-database": server("*")
            },
            "default": "other"
        });
        std::fs::write(project.path(".plenum/config.json"), config.to_string()).expect("config");
        project
    }

    fn path(&self, name: &str) -> String {
        self.root.join(name).to_str().expect("utf-8 path").to_string()
    }

    fn config(&self) -> String {
        std::fs::read_to_string(self.path(".plenum/config.json")).expect("config")
    }

    fn run(&self, flags: &[&str], requests: &[Value]) -> Output {
        let mut child = Command::new(env!("CARGO_BIN_EXE_plenum"))
            .arg("mcp")
            .args(flags)
            .current_dir(&self.root)
            .env("HOME", self.path("home"))
            .env("XDG_CONFIG_HOME", self.path("home"))
            .env("PLENUM_FLAGS_DSN", format!("sqlite:{}", self.path("app.db")))
            .env("PLENUM_FLAGS_ANY_DSN", "postgres://u:p@127.0.0.1:1/*")
            .env("PLENUM_FLAGS_DUCKDB", format!("duckdb:{}", self.path("app.duckdb")))
            .env("PLENUM_FLAGS_MEMORY", "duckdb::memory:")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn plenum mcp");
        let mut stdin = child.stdin.take().expect("stdin");
        for request in requests {
            let _ = writeln!(stdin, "{request}");
        }
        drop(stdin);
        child.wait_with_output().expect("output")
    }

    fn results(&self, flags: &[&str], requests: &[(&str, Value)]) -> Vec<Value> {
        let requests: Vec<Value> = requests
            .iter()
            .enumerate()
            .map(|(id, (method, params))| {
                let mut params = params.clone();
                params["_meta"] = json!({
                    "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                    "io.modelcontextprotocol/clientCapabilities": {}
                });
                json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
            })
            .collect();
        let output = self.run(flags, &requests);
        let results: Vec<Value> = String::from_utf8(output.stdout.clone())
            .expect("utf-8")
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).expect("JSON")["result"].take())
            .collect();
        assert_eq!(results.len(), requests.len(), "{output:?}");
        results
    }

    fn call(&self, flags: &[&str], tool: &str, arguments: &Value) -> Outcome {
        self.calls(flags, &[(tool, arguments.clone())]).remove(0)
    }

    fn calls(&self, flags: &[&str], calls: &[(&str, Value)]) -> Vec<Outcome> {
        let requests: Vec<_> = calls
            .iter()
            .map(|(tool, arguments)| {
                ("tools/call", json!({ "name": tool, "arguments": arguments }))
            })
            .collect();
        self.results(flags, &requests).iter().map(Outcome::new).collect()
    }

    fn tools(&self, flags: &[&str]) -> Vec<Value> {
        let listed = self.results(flags, &[("tools/list", json!({}))]).remove(0);
        listed["tools"].as_array().expect("tools").clone()
    }

    fn locked_to(&self, name: &str) -> Vec<String> {
        ["--project-path", &self.path(""), "--name", name, "--locked"].map(String::from).to_vec()
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

struct Outcome {
    failed: bool,
    data: Value,
}

impl Outcome {
    fn new(result: &Value) -> Self {
        let text = result["content"][0]["text"].as_str().expect("text");
        Self {
            failed: result["isError"].as_bool().expect("isError"),
            data: serde_json::from_str(text).expect("JSON text"),
        }
    }

    fn assert_error(&self, code: &str, mentions: &str) {
        assert!(self.failed, "{}", self.data);
        assert_eq!(self.data["code"], json!(code), "{}", self.data);
        assert!(self.data["message"].as_str().unwrap().contains(mentions), "{}", self.data);
    }
}

fn flags(owned: &[String]) -> Vec<&str> {
    owned.iter().map(String::as_str).collect()
}

fn properties(tool: &Value) -> &serde_json::Map<String, Value> {
    tool["inputSchema"]["properties"].as_object().expect("properties")
}

/// A value of the type that the schema of `name` asks for.
fn value_for(name: &str, schema: &Value) -> Value {
    match (name, schema["type"].as_str().expect("type")) {
        ("save", _) => json!("local"),
        (_, "string") if schema["enum"].is_array() => schema["enum"][0].clone(),
        (_, "string") => json!("other"),
        (_, "number") => json!(1),
        (_, "boolean") => json!(true),
        (_, kind) => panic!("no sample value for {name}: {kind}"),
    }
}

#[test]
fn a_locked_server_refuses_every_argument_it_does_not_list() {
    let project = Project::new("refuses");
    let locked = project.locked_to("app");
    let all = project.tools(&[]);
    let listed = project.tools(&flags(&locked));
    let config = project.config();

    let mut calls = Vec::new();
    let mut refused = Vec::new();
    for (tool, kept) in all.iter().zip(&listed) {
        let name = tool["name"].as_str().unwrap();
        for (argument, schema) in properties(tool) {
            if properties(kept).contains_key(argument) {
                continue;
            }
            let mut arguments = match name {
                "query" => json!({ "sql": "SELECT 1" }),
                "introspect" => json!({ "list_tables": true }),
                _ => json!({}),
            };
            arguments[argument] = value_for(argument, schema);
            calls.push((name, arguments));
            refused.push(argument);
        }
    }
    for expected in [
        "dsn",
        "connection",
        "engine",
        "host",
        "password_env",
        "keychain_service",
        "database",
        "file",
        "ssl_ca",
        "project_path",
        "name",
        "save",
        "diff_against",
        "diff_against_project_path",
        "target_database",
    ] {
        assert!(refused.iter().any(|name| *name == expected), "{expected} is still listed");
    }

    for (outcome, (tool, arguments)) in project.calls(&flags(&locked), &calls).iter().zip(&calls) {
        assert!(outcome.failed, "{tool} {arguments}: {}", outcome.data);
        assert_eq!(outcome.data["code"], json!("CAPABILITY_VIOLATION"), "{tool} {arguments}");
    }
    assert_eq!(project.config(), config, "nothing was saved");
}

#[test]
fn a_locked_server_uses_the_bound_connection() {
    let project = Project::new("works");
    let sql = json!({ "sql": "SELECT name FROM users ORDER BY id", "connection": null });
    let by_name = project.locked_to("app");
    let by_dsn = ["--dsn-env", "PLENUM_FLAGS_DSN", "--locked"];
    for flags in [flags(&by_name), by_dsn.to_vec()] {
        let outcomes = project.calls(
            &flags,
            &[
                ("query", sql.clone()),
                ("introspect", json!({ "list_tables": true, "timeout_ms": 60_000 })),
                ("connect", json!({ "timeout_ms": 60_000 })),
                ("query", json!({ "sql": "DELETE FROM users" })),
            ],
        );
        assert_eq!(outcomes[0].data["rows"], json!([["a"], ["b"], ["c"]]));
        assert_eq!(outcomes[1].data["tables"], json!(["users"]));
        assert!(!outcomes[2].failed, "{}", outcomes[2].data);
        outcomes[3].assert_error("CAPABILITY_VIOLATION", "");
    }
}

#[test]
fn only_a_connection_to_every_database_lets_a_locked_call_choose_one() {
    let project = Project::new("star");
    let one = project.locked_to("one-database");
    let any = project.locked_to("any-database");
    let any_dsn = ["--dsn-env", "PLENUM_FLAGS_ANY_DSN", "--locked"];
    for (flags, allowed) in [(flags(&one), false), (flags(&any), true), (any_dsn.to_vec(), true)] {
        let calls = [
            ("query", json!({ "sql": "SELECT 1", "target_database": "tenant" })),
            ("introspect", json!({ "list_tables": true, "target_database": "tenant" })),
        ];
        for outcome in project.calls(&flags, &calls) {
            if allowed {
                outcome.assert_error("CONNECTION_FAILED", "");
            } else {
                outcome.assert_error("CAPABILITY_VIOLATION", "target_database");
            }
        }
        for tool in &project.tools(&flags)[..2] {
            assert_eq!(properties(tool).contains_key("target_database"), allowed, "{flags:?}");
        }
    }
}

#[test]
fn a_locked_server_does_not_mention_what_it_refuses() {
    let project = Project::new("silent");
    let locked = project.locked_to("app");
    for tool in project.tools(&flags(&locked)) {
        let shown = tool.to_string();
        for word in [
            "'connection'",
            "diff_against",
            "dsn",
            "keychain",
            "one-off",
            "password",
            "project_path",
            "target_database",
            "save",
        ] {
            assert!(!shown.contains(word), "{word}: {shown}");
        }
    }
}

#[test]
fn only_a_connect_that_can_save_is_not_read_only() {
    let project = Project::new("hints");
    let hints = |flags: &[&str]| -> Vec<Value> {
        project.tools(flags).iter().map(|tool| tool["annotations"].clone()).collect()
    };
    let read_only = json!({ "readOnlyHint": true });
    let writes = json!({ "readOnlyHint": false });
    assert_eq!(hints(&[]), [read_only.clone(), read_only.clone(), writes]);
    let locked = project.locked_to("app");
    assert_eq!(hints(&flags(&locked)), [read_only.clone(), read_only.clone(), read_only]);
}

#[test]
fn a_server_with_unusable_flags_does_not_start() {
    let project = Project::new("start");
    let path = project.path("");
    for (flags, mentions) in [
        (vec!["--bogus"], "--bogus"),
        (vec!["--locked"], "--dsn-env"),
        (vec!["--locked", "--name", "app"], "--project-path"),
        (vec!["--locked", "--project-path", &path], "--name"),
        (vec!["--name", "app", "--dsn-env", "PLENUM_FLAGS_DSN"], "--dsn-env"),
        (vec!["--max-rows", "0"], "--max-rows"),
        (vec!["--max-bytes", "0"], "--max-bytes"),
        (vec!["--timeout-ms", "0"], "--timeout-ms"),
        (vec!["--timeout-ms", "soon"], "--timeout-ms"),
    ] {
        let output = project.run(&flags, &[]);
        assert!(!output.status.success(), "{flags:?}: {output:?}");
        assert!(output.stdout.is_empty(), "{flags:?}: {output:?}");
        let envelope: Value = serde_json::from_slice(&output.stderr).expect("one JSON envelope");
        assert_eq!(envelope["ok"], json!(false));
        assert_eq!(envelope["command"], json!("mcp"));
        assert_eq!(envelope["error"]["code"], json!("INVALID_INPUT"), "{envelope}");
        let message = envelope["error"]["message"].as_str().unwrap();
        assert!(message.contains(mentions), "{flags:?}: {message}");
    }
}

#[test]
fn ceilings_bound_every_call() {
    let project = Project::new("ceilings");
    let path = project.path("");
    let flags =
        ["--project-path", &path, "--name", "app", "--max-rows", "2", "--timeout-ms", "900"];
    let sql = "SELECT id FROM users ORDER BY id";
    let outcomes = project.calls(
        &flags,
        &[
            ("query", json!({ "sql": sql })),
            ("query", json!({ "sql": sql, "max_rows": null })),
            ("query", json!({ "sql": sql, "max_rows": 1 })),
            ("query", json!({ "sql": sql, "max_rows": 3 })),
            ("query", json!({ "sql": sql, "timeout_ms": 901 })),
            ("query", json!({ "sql": sql, "max_bytes": 1_000_000 })),
            ("introspect", json!({ "list_tables": true, "timeout_ms": 901 })),
            ("connect", json!({ "timeout_ms": 901 })),
            ("introspect", json!({ "list_tables": true, "timeout_ms": 900 })),
            ("connect", json!({ "save": "local", "name": "new", "engine": "sqlite", "file": "x" })),
        ],
    );
    for outcome in &outcomes[..2] {
        assert_eq!(outcome.data["rows"], json!([[1], [2]]));
        assert_eq!(outcome.data["rows_truncated"], json!(true));
    }
    assert_eq!(outcomes[2].data["rows"], json!([[1]]));
    outcomes[3].assert_error("INVALID_INPUT", "ceiling of 2");
    outcomes[4].assert_error("INVALID_INPUT", "ceiling of 900");
    assert_eq!(outcomes[5].data["rows"], json!([[1], [2]]), "a ceiling not set does not apply");
    outcomes[6].assert_error("INVALID_INPUT", "ceiling of 900");
    outcomes[7].assert_error("INVALID_INPUT", "ceiling of 900");
    assert_eq!(outcomes[8].data["tables"], json!(["users"]));
    assert_eq!(outcomes[9].data["saved"], json!(true), "saving takes no time limit");

    let max_bytes = [&flags[..4], &["--max-bytes", "5"]].concat();
    let outcome = project.call(&max_bytes, "query", &json!({ "sql": sql }));
    assert_eq!(outcome.data["truncated_by"], json!("bytes"), "{}", outcome.data);
}

#[test]
fn the_agent_is_told_the_ceilings() {
    let project = Project::new("told");
    let unlimited = project.tools(&[]);
    let limited = project.tools(&["--max-rows", "50", "--timeout-ms", "7000"]);
    let query = properties(&limited[1]);
    for (tool, name, ceiling) in [
        (query, "max_rows", 50),
        (query, "timeout_ms", 7000),
        (properties(&limited[0]), "timeout_ms", 7000),
        (properties(&limited[2]), "timeout_ms", 7000),
    ] {
        assert_eq!(tool[name]["maximum"], json!(ceiling));
        let description = tool[name]["description"].as_str().unwrap();
        assert!(description.contains(&format!("ceiling is {ceiling}")), "{description}");
    }
    assert_eq!(query["max_bytes"], properties(&unlimited[1])["max_bytes"]);
}

#[test]
fn a_timing_says_when_a_ceiling_cut_the_rows() {
    let project = Project::new("timing");
    let path = project.path("");
    let count = |max_rows: &str| {
        let flags = ["--project-path", &path, "--name", "app", "--max-rows", max_rows];
        let arguments = json!({ "sql": "SELECT id FROM users", "time_only": true });
        let mut data = project.call(&flags, "query", &arguments).data;
        data.as_object_mut().unwrap().remove("execution_ms");
        data
    };
    assert_eq!(count("2"), json!({ "rows_matched": 2, "rows_truncated": true }));
    assert_eq!(count("3"), json!({ "rows_matched": 3 }));
}

fn queries<'a>(statements: &[String]) -> Vec<(&'a str, Value)> {
    statements.iter().map(|sql| ("query", json!({ "sql": sql }))).collect()
}

/// `SQLite` needs no setting of its own: nothing it is built with opens a second file. A module
/// that is new here must be shown to read only the bound database before it joins the list.
#[test]
fn sql_on_sqlite_reaches_no_other_file() {
    let project = Project::new("sqlite-files");
    let locked = project.locked_to("app");
    let other = project.path("other.db");
    let statements = [
        format!("ATTACH '{other}' AS o"),
        format!("ATTACH 'file:{other}?mode=ro' AS o"),
        format!("SELECT * FROM '{other}'"),
        format!("SELECT * FROM \"file:{other}?mode=ro\".secrets"),
        format!("SELECT * FROM '{other}'.secrets"),
        format!("SELECT readfile('{other}')"),
        format!("SELECT * FROM fsdir('{other}')"),
        format!("SELECT * FROM csv('{other}')"),
        format!("SELECT load_extension('{other}')"),
        format!("SELECT * FROM pragma_table_info('secrets', '{other}')"),
        format!("SELECT * FROM dbstat('{other}')"),
        format!("CREATE VIRTUAL TABLE temp.t USING csv(filename='{other}')"),
        format!("VACUUM INTO '{other}.copy'"),
    ];
    for (outcome, sql) in
        project.calls(&flags(&locked), &queries(&statements)).iter().zip(&statements)
    {
        let found_nothing = outcome.data["rows"].as_array().is_some_and(Vec::is_empty);
        assert!(outcome.failed || found_nothing, "{sql}: {}", outcome.data);
    }

    let sql = "SELECT group_concat(name, ' ' ORDER BY name) FROM pragma_module_list
               WHERE name NOT LIKE 'pragma_%'";
    let modules = project.call(&flags(&locked), "query", &json!({ "sql": sql }));
    let known = "dbstat fts3 fts3tokenize fts4 fts4aux fts5 fts5vocab rtree rtree_i32";
    assert_eq!(modules.data["rows"], json!([[known]]));
}

#[cfg(feature = "duckdb")]
mod duckdb_files {
    use super::*;

    const BOUND: [&str; 2] = ["--dsn-env", "PLENUM_FLAGS_DUCKDB"];
    const LOCKED: [&str; 3] = ["--dsn-env", "PLENUM_FLAGS_DUCKDB", "--locked"];

    fn project(tag: &str) -> Project {
        let project = Project::new(tag);
        for (name, table) in [("app", "users"), ("other", "secrets")] {
            duckdb::Connection::open(project.path(&format!("{name}.duckdb")))
                .and_then(|db| {
                    db.execute_batch(&format!(
                        "CREATE TABLE {table} (id INTEGER PRIMARY KEY); INSERT INTO {table} VALUES (7);"
                    ))
                })
                .expect("seed duckdb");
        }
        std::fs::write(project.path("notes.csv"), "a,b\n1,2\n").expect("write csv");
        project
    }

    #[test]
    fn only_a_locked_server_keeps_sql_inside_the_database() {
        let project = project("duckdb-files");
        let (csv, other) = (project.path("notes.csv"), project.path("other.duckdb"));
        let statements = [
            format!("SELECT * FROM '{csv}'"),
            format!("SELECT * FROM read_csv('{csv}')"),
            format!("SELECT * FROM read_text('{csv}')"),
            format!("SELECT * FROM read_blob('{other}')"),
            format!("SELECT * FROM glob('{csv}')"),
            format!("SELECT * FROM '{other}'"),
            format!("SELECT * FROM read_duckdb('{other}', table_name = 'secrets')"),
        ];
        for outcome in project.calls(&BOUND, &queries(&statements)) {
            assert_eq!(outcome.data["rows"].as_array().map(Vec::len), Some(1), "{}", outcome.data);
        }
        let mut refused = statements.to_vec();
        refused.push("SELECT * FROM 'http://127.0.0.1:1/notes.csv'".to_string());
        for (outcome, sql) in project.calls(&LOCKED, &queries(&refused)).iter().zip(&refused) {
            assert!(outcome.failed, "{sql}: {}", outcome.data);
            outcome.assert_error("QUERY_FAILED", "disabled");
        }
        let attach = [format!("ATTACH '{other}' AS o")];
        for flags in [&BOUND[..], &LOCKED[..]] {
            project.calls(flags, &queries(&attach))[0].assert_error("CAPABILITY_VIOLATION", "");
        }
    }

    #[test]
    fn sql_cannot_undo_the_lock() {
        let project = project("duckdb-settings");
        let settings = json!({ "sql": "SELECT current_setting('enable_external_access'), \
            current_setting('autoload_known_extensions'), \
            current_setting('autoinstall_known_extensions'), \
            current_setting('lock_configuration')" });
        let locked = project.call(&LOCKED, "query", &settings);
        assert_eq!(locked.data["rows"], json!([[false, false, false, true]]), "{}", locked.data);
        let open = project.call(&BOUND, "query", &settings);
        assert_eq!(open.data["rows"], json!([[true, true, true, false]]), "{}", open.data);
    }

    #[test]
    fn a_locked_database_still_answers() {
        let project = project("duckdb-works");
        let slow =
            "SELECT count(*) FROM range(10000000) a, range(10000000) b WHERE a.range = -b.range";
        let outcomes = project.calls(
            &LOCKED,
            &[
                ("query", json!({ "sql": "SELECT id FROM users" })),
                ("introspect", json!({ "list_tables": true })),
                ("introspect", json!({ "table": "users" })),
                ("connect", json!({})),
                ("query", json!({ "sql": slow, "timeout_ms": 500 })),
            ],
        );
        assert_eq!(outcomes[0].data["rows"], json!([[7]]));
        assert_eq!(outcomes[1].data["tables"], json!(["users"]));
        assert!(!outcomes[2].failed && !outcomes[3].failed);
        outcomes[4].assert_error("QUERY_TIMEOUT", "");

        let memory = ["--dsn-env", "PLENUM_FLAGS_MEMORY", "--locked"];
        let sql =
            ["SELECT 1".to_string(), format!("SELECT * FROM '{}'", project.path("notes.csv"))];
        let outcomes = project.calls(&memory, &queries(&sql));
        assert_eq!(outcomes[0].data["rows"], json!([[1]]));
        outcomes[1].assert_error("QUERY_FAILED", "disabled");
    }
}
