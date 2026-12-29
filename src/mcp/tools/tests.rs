use super::*;
use crate::commands::connection::Selection;

fn object(value: &Value) -> Map<String, Value> {
    value.as_object().unwrap().clone()
}

fn argument_names(schema: &Value) -> Vec<String> {
    schema["properties"].as_object().unwrap().keys().cloned().collect()
}

fn ceilings() -> Ceilings {
    Ceilings {
        max_rows: NonZeroUsize::new(100),
        max_bytes: NonZeroUsize::new(5000),
        timeout_ms: NonZeroU64::new(2000),
    }
}

/// When this fails for a new argument, decide whether it can reach another database. If it cannot,
/// add it to `arguments_when_locked`; if it can, or in doubt, add it to the list here.
#[test]
fn a_locked_server_refuses_exactly_the_arguments_that_reach_another_database() {
    let selection = argument_names(&input_schema::<Selection>().unwrap());
    let with_selection = |more: &[&str]| {
        let mut names: Vec<_> = more.iter().map(ToString::to_string).collect();
        names.extend(selection.clone());
        names.sort();
        names
    };
    for (tool, refused) in [
        (
            Tool::Introspect,
            with_selection(&["diff_against", "diff_against_project_path", "target_database"]),
        ),
        (Tool::Query, with_selection(&["target_database"])),
        (
            Tool::Connect,
            argument_names(&Tool::Connect.schema().unwrap())
                .into_iter()
                .filter(|name| name != "timeout_ms")
                .collect(),
        ),
    ] {
        let kept = tool.arguments_when_locked();
        let (taken, left): (Vec<_>, Vec<_>) = argument_names(&tool.schema().unwrap())
            .into_iter()
            .partition(|name| kept.contains(&name.as_str()));
        assert_eq!(left, refused, "{}", tool.name());
        assert_eq!(taken, kept, "{} has every argument it keeps", tool.name());
    }
}

#[test]
fn a_rejected_value_is_described_but_never_repeated() {
    for (arguments, name, expected) in [
        (json!({ "password": 12345 }), "password", "a string"),
        (json!({ "port": 70000 }), "port", "u16"),
        (json!({ "engine": "12345" }), "engine", "`postgres`"),
    ] {
        let parsed = Server::default().parse::<QueryInput>(Tool::Query, object(&arguments));
        let error = parsed.err().unwrap().message();
        assert!(error.contains(name) && error.contains(expected), "{error}");
        assert!(!error.contains("12345") && !error.contains("70000"), "{error}");
    }
}

#[test]
fn connect_save_rejects_invalid_location() {
    let arguments = json!({ "save": "cloud", "engine": "sqlite", "file": "/tmp/x.db" });
    let parsed = Server::default().parse::<ConnectInput>(Tool::Connect, object(&arguments));
    let error = parsed.err().unwrap().message();
    assert!(error.contains("local") && error.contains("global"), "{error}");
}

#[test]
fn a_call_gets_the_ceilings_it_omits_and_keeps_the_limits_it_gives() {
    let limits = |input: &QueryInput| (input.max_rows, input.max_bytes, input.timeout_ms);

    let mut omitted = QueryInput::default();
    ceilings().apply(&mut omitted).unwrap();
    assert_eq!(limits(&omitted), (Some(100), Some(5000), Some(2000)));

    let mut given = QueryInput {
        max_rows: Some(100),
        max_bytes: Some(0),
        timeout_ms: Some(1),
        ..QueryInput::default()
    };
    ceilings().apply(&mut given).unwrap();
    assert_eq!(limits(&given), (Some(100), Some(0), Some(1)));

    let mut unlimited = QueryInput::default();
    Ceilings::default().apply(&mut unlimited).unwrap();
    assert_eq!(limits(&unlimited), (None, None, None));
}

#[test]
fn asking_for_more_than_a_ceiling_fails_and_names_it() {
    for (input, name, ceiling) in [
        (QueryInput { max_rows: Some(101), ..QueryInput::default() }, "max_rows", "100"),
        (QueryInput { max_bytes: Some(5001), ..QueryInput::default() }, "max_bytes", "5000"),
        (QueryInput { timeout_ms: Some(2001), ..QueryInput::default() }, "timeout_ms", "2000"),
    ] {
        let mut input = input;
        let error = ceilings().apply(&mut input).unwrap_err();
        assert_eq!(error.error_code(), "INVALID_INPUT");
        assert!(error.message().contains(name) && error.message().contains(ceiling), "{error}");
    }
}

#[test]
fn a_tool_says_what_it_does_and_an_argument_only_a_default_it_has() {
    for (tool, name) in [
        (Tool::Introspect, "describe_schema"),
        (Tool::Query, "SQL"),
        (Tool::Connect, "write_access"),
    ] {
        for locked in [false, true] {
            assert!(tool.description(locked).contains(name), "{name}, locked: {locked}");
        }
    }

    let schema = Tool::Introspect.schema().unwrap();
    assert_eq!(schema["properties"]["list_tables"]["default"], false);
    assert_eq!(schema["properties"]["engine"].get("default"), None);
}
