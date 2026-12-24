use super::*;

#[test]
fn tool_catalog_and_encoded_size_are_reused() {
    assert!(std::ptr::eq(definitions(), definitions()));
    assert_eq!(encoded_size(), definitions().encode().len());
}

#[test]
fn catalog_guidance_matches_the_available_tools() {
    for mode in [Mode::Full, Mode::Inspect] {
        for main in [true, false] {
            for browser in [true, false] {
                let (tools, size) = catalog(main, browser, mode);
                assert_eq!(*size, tools.encode().len());
                let tools = tools.as_array().unwrap();
                let help = |name| {
                    tools
                        .iter()
                        .find(|tool| tool.get("name").and_then(Value::as_str) == Some(name))
                        .and_then(|tool| tool.get("description"))
                        .and_then(Value::as_str)
                };
                let read = tools
                    .iter()
                    .find(|t| t.get("name").and_then(Value::as_str) == Some("read"))
                    .unwrap()
                    .get("parameters")
                    .unwrap();
                assert_eq!(
                    read.get("required"),
                    Some(&Value::Array(vec![Value::string("path")]))
                );
                assert!(read.get("properties").unwrap().get("paths").is_none());
                assert!(
                    !help("steps")
                        .unwrap()
                        .to_ascii_lowercase()
                        .contains("per-file read")
                );
                assert_eq!(help("ask_user").is_some(), main);
                assert_eq!(help("agent").is_some(), main);
                if !main {
                    assert!(!help("steps").unwrap().contains("ask_user"), "{mode:?}");
                }
                let rendered = mode == Mode::Full && browser;
                assert_eq!(help("browser").is_some(), rendered);
                assert_eq!(help("web").unwrap().contains("Use browser"), rendered);
            }
        }
    }
}

#[test]
fn paging_inputs_have_no_schema_maximum() {
    for name in ["read", "list", "search", "browser"] {
        let tool = definitions()
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool.get("name").and_then(Value::as_str) == Some(name))
            .unwrap();
        let limit = tool
            .get("parameters")
            .unwrap()
            .get("properties")
            .unwrap()
            .get("limit")
            .unwrap();
        assert_eq!(limit.get("minimum"), Some(&Value::number(1)), "{name}");
        assert!(limit.get("maximum").is_none(), "{name}");
    }
}

#[test]
fn every_tool_advertises_optional_parallel_boolean() {
    let tools = definitions().as_array().unwrap();
    for tool in tools {
        let name = tool.get("name").and_then(Value::as_str).unwrap();
        // A steps call always runs alone; its steps run in order.
        if name == "steps" {
            continue;
        }
        let parameters = tool.get("parameters").unwrap();
        let parallel = parameters
            .get("properties")
            .unwrap()
            .get("parallel")
            .unwrap();
        assert_eq!(
            parallel.get("type"),
            Some(&Value::string("boolean")),
            "{name}"
        );
        assert!(parallel.get("description").is_none(), "{name}");
        assert!(
            !parameters
                .get("required")
                .and_then(Value::as_array)
                .unwrap()
                .contains(&Value::string("parallel")),
            "{name}"
        );
    }
}

#[test]
fn malformed_parallel_metadata_does_not_execute_a_write() {
    let directory = crate::test_support::Directory::new();
    let tools = crate::tools::Tools::new(directory.path()).unwrap();
    for value in [Value::string("true"), Value::Null] {
        let result = tools.execute(
            "write",
            &Value::object([
                ("path", Value::string("must-not-exist.txt")),
                ("content", Value::string("not written")),
                ("parallel", value),
            ])
            .encode(),
        );
        assert_eq!(
            result.get("error").and_then(Value::as_str),
            Some("parallel must be a boolean")
        );
        assert!(!directory.path().join("must-not-exist.txt").exists());
    }
}

#[test]
fn work_and_description_are_optional_only_for_routine_tools() {
    for tool in definitions().as_array().unwrap() {
        let name = tool.get("name").and_then(Value::as_str).unwrap();
        let parameters = tool.get("parameters").unwrap();
        let properties = parameters.get("properties").unwrap();
        let required = parameters
            .get("required")
            .and_then(Value::as_array)
            .unwrap();
        for field in ["work", "description"] {
            assert!(!required.contains(&Value::string(field)), "{name}: {field}");
        }
        assert_eq!(
            parameters.get("additionalProperties"),
            Some(&Value::Bool(false)),
            "{name}"
        );
        if matches!(
            name,
            "read" | "bash" | "process" | "web" | "browser" | "exec" | "list" | "search"
        ) {
            let work = properties.get("work").unwrap();
            assert_eq!(work.get("type"), Some(&Value::string("string")), "{name}");
            assert!(work.get("description").is_none(), "{name}");
            let description = properties.get("description").unwrap();
            assert_eq!(
                description.get("type"),
                Some(&Value::string("string")),
                "{name}"
            );
            assert!(description.get("description").is_none(), "{name}");
        } else if name == "agent" {
            // Agent events join Work chapters by label; their rows describe themselves.
            let work = properties.get("work").unwrap();
            assert_eq!(work, &string());
            assert!(properties.get("description").is_none());
        } else {
            assert!(properties.get("work").is_none(), "{name}");
            assert!(properties.get("description").is_none(), "{name}");
        }
    }
}

#[test]
fn command_and_process_budgets_advertise_the_same_bounded_preview_contract() {
    for tool in definitions().as_array().unwrap().iter().filter(|tool| {
        matches!(
            tool.get("name").and_then(Value::as_str),
            Some("bash" | "process" | "exec")
        )
    }) {
        let budget = tool
            .get("parameters")
            .unwrap()
            .get("properties")
            .unwrap()
            .get("output_limit_bytes")
            .unwrap();
        assert_eq!(budget.get("minimum"), Some(&Value::number(1)));
        assert!(budget.get("maximum").is_none());
        if tool.get("name").and_then(Value::as_str) == Some("process") {
            let mode = tool
                .get("parameters")
                .unwrap()
                .get("properties")
                .unwrap()
                .get("output_mode")
                .unwrap();
            assert_eq!(
                mode.get("enum"),
                Some(&Value::Array(["next", "tail"].map(Value::string).into()))
            );
        }
    }
}

#[test]
fn edit_schema_advertises_ordered_replacements_for_one_file_or_several() {
    let tools = definitions();
    let edit = &tools.as_array().unwrap()[2];
    let parameters = edit.get("parameters").unwrap();
    // path with edits, or files; the tool reports a call that mixes them.
    assert_eq!(parameters.get("required"), Some(&Value::Array(vec![])));
    assert_eq!(
        parameters.get("additionalProperties"),
        Some(&Value::Bool(false))
    );
    let properties = parameters.get("properties").unwrap();
    assert!(properties.get("old_text").is_none());
    assert!(properties.get("new_text").is_none());
    let replacements = |edits: &Value| {
        assert_eq!(edits.get("minItems"), Some(&Value::number(1)));
        let items = edits.get("items").unwrap();
        assert_eq!(items.get("additionalProperties"), Some(&Value::Bool(false)));
        assert_eq!(
            items.get("required"),
            Some(&Value::Array(vec![
                Value::string("old_text"),
                Value::string("new_text")
            ]))
        );
    };
    replacements(properties.get("edits").unwrap());
    let files = properties.get("files").unwrap();
    assert_eq!(files.get("minItems"), Some(&Value::number(1)));
    assert!(files.get("maxItems").is_none());
    let file = files.get("items").unwrap();
    assert_eq!(
        file.get("required"),
        Some(&Value::Array(vec![
            Value::string("path"),
            Value::string("edits")
        ]))
    );
    replacements(file.get("properties").unwrap().get("edits").unwrap());
}

#[test]
fn provider_regression_unbounded_offsets_have_no_platform_sized_schema_maximum() {
    let tools = definitions();
    let read = &tools.as_array().unwrap()[0];
    let properties = read.get("parameters").unwrap().get("properties").unwrap();
    for name in ["offset", "byte_offset"] {
        let parameter = properties.get(name).unwrap();
        assert!(
            parameter.get("maximum").is_none(),
            "{name} advertises a platform-sized maximum that OpenAI rejects"
        );
        assert_eq!(
            parameter.get("type").and_then(Value::as_str),
            Some("integer")
        );
    }
    assert!(properties.get("limit").unwrap().get("maximum").is_none());
}

#[test]
fn exec_is_appended_without_moving_browser_and_advertises_structured_terminal_input() {
    let tools = definitions().as_array().unwrap();
    assert_eq!(
        tools[6].get("name").and_then(Value::as_str),
        Some("browser")
    );
    let exec = &tools[7];
    assert_eq!(exec.get("name").and_then(Value::as_str), Some("exec"));
    let parameters = exec.get("parameters").unwrap();
    assert_eq!(
        parameters.get("required"),
        Some(&Value::Array(vec![Value::string("executable")]))
    );
    let fields = parameters.get("properties").unwrap();
    assert_eq!(
        fields
            .get("args")
            .unwrap()
            .get("items")
            .unwrap()
            .get("type"),
        Some(&Value::string("string"))
    );
    assert_eq!(
        fields.get("tty").unwrap().get("type"),
        Some(&Value::string("boolean"))
    );
    for field in ["cols", "rows"] {
        assert_eq!(
            fields.get(field).unwrap().get("minimum"),
            Some(&Value::number(1))
        );
        assert_eq!(
            fields.get(field).unwrap().get("maximum"),
            Some(&Value::number(1000))
        );
    }
    assert_eq!(
        fields
            .get("env")
            .unwrap()
            .get("additionalProperties")
            .unwrap()
            .get("type"),
        Some(&Value::Array(vec![
            Value::string("string"),
            Value::string("null")
        ]))
    );
    let process = tools
        .iter()
        .find(|tool| tool.get("name").and_then(Value::as_str) == Some("process"))
        .unwrap();
    let fields = process
        .get("parameters")
        .unwrap()
        .get("properties")
        .unwrap();
    let actions = fields
        .get("action")
        .unwrap()
        .get("enum")
        .unwrap()
        .as_array()
        .unwrap();
    for action in ["write", "resize", "interrupt", "watch", "unwatch"] {
        assert!(actions.contains(&Value::string(action)));
    }
    assert!(
        fields
            .get("key")
            .unwrap()
            .get("enum")
            .unwrap()
            .as_array()
            .unwrap()
            .contains(&Value::string("Ctrl+C"))
    );
}

#[test]
fn bash_contract_distinguishes_wait_from_execution_deadline() {
    let tools = definitions();
    let bash = tools
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool.get("name").and_then(Value::as_str) == Some("bash"))
        .unwrap();
    let description = bash.get("description").and_then(Value::as_str).unwrap();
    assert!(description.contains("Jecode's built-in command language"));
    let properties = bash.get("parameters").unwrap().get("properties").unwrap();
    let timeout = properties.get("timeout_seconds").unwrap();
    let wait = properties.get("wait_ms").unwrap();
    assert_eq!(timeout.get("minimum"), Some(&Value::number(1)));
    assert_eq!(wait.get("minimum"), Some(&Value::number(0)));
    assert!(
        timeout
            .get("description")
            .and_then(Value::as_str)
            .unwrap()
            .contains("omitted means no deadline")
    );
    assert!(
        wait.get("description")
            .and_then(Value::as_str)
            .unwrap()
            .contains("does not end the process")
    );
}

#[test]
fn discovery_tools_append_to_the_existing_catalog_with_bounded_arguments() {
    let tools = definitions().as_array().unwrap();
    assert!(tools.iter().all(|tool| tool.get("function").is_none()));
    let names = tools
        .iter()
        .map(|tool| tool.get("name").and_then(Value::as_str).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        names,
        [
            "read",
            "write",
            "edit",
            "bash",
            "process",
            "web",
            "browser",
            "exec",
            "list",
            "search",
            "agent",
            "steps",
            "todo_list",
            "ask_user",
        ]
    );
    for (name, required, context_max) in [
        ("list", Vec::new(), None),
        ("search", vec![Value::string("query")], Some(10)),
    ] {
        let tool = tools
            .iter()
            .find(|tool| tool.get("name").and_then(Value::as_str) == Some(name))
            .unwrap();
        let parameters = tool.get("parameters").unwrap();
        assert_eq!(parameters.get("required"), Some(&Value::Array(required)));
        assert_eq!(
            parameters.get("additionalProperties"),
            Some(&Value::Bool(false))
        );
        let fields = parameters.get("properties").unwrap();
        for field in ["path", "pattern", "work", "description"] {
            assert_eq!(
                fields.get(field).unwrap().get("type"),
                Some(&Value::string("string")),
                "{name}: {field}"
            );
        }
        for field in ["include_hidden", "include_ignored"] {
            assert_eq!(
                fields.get(field).unwrap().get("type"),
                Some(&Value::string("boolean")),
                "{name}: {field}"
            );
        }
        for field in ["offset", "limit"] {
            let value = fields.get(field).unwrap();
            assert_eq!(value.get("type"), Some(&Value::string("integer")));
            assert_eq!(value.get("minimum"), Some(&Value::number(1)));
            assert!(value.get("maximum").is_none());
        }
        if let Some(context_max) = context_max {
            assert!(fields.get("recursive").is_none());
            assert_eq!(
                fields.get("case_sensitive").unwrap().get("type"),
                Some(&Value::string("boolean"))
            );
            assert_eq!(
                fields.get("context").unwrap().get("maximum"),
                Some(&Value::number(context_max))
            );
            assert_eq!(
                fields.get("query").unwrap().get("type"),
                Some(&Value::string("string"))
            );
        } else {
            assert!(fields.get("query").is_none());
            assert_eq!(
                fields.get("recursive").unwrap().get("type"),
                Some(&Value::string("boolean"))
            );
        }
    }
}

#[test]
fn alerts_are_explicit_and_never_advertised_in_inspect() {
    for delegated in [false, true] {
        let full = definitions_for(delegated);
        let inspect = build_definitions(delegated, true, Mode::Inspect);
        for (tools, enabled) in [(full, true), (&inspect, false)] {
            let mut found = 0;
            for tool in tools.as_array().unwrap() {
                let name = tool.get("name").unwrap().as_str().unwrap();
                let properties = tool.get("parameters").unwrap().get("properties").unwrap();
                assert!(properties.get("notify_prefix").is_none());
                let supports = enabled && matches!(name, "bash" | "exec" | "process");
                assert_eq!(properties.get("notify").is_some(), supports, "{name}");
                if supports {
                    found += 1;
                }
                if name == "process" {
                    let actions = properties
                        .get("action")
                        .unwrap()
                        .get("enum")
                        .unwrap()
                        .as_array()
                        .unwrap();
                    for action in ["watch", "unwatch"] {
                        assert_eq!(actions.contains(&Value::string(action)), enabled);
                    }
                }
            }
            assert_eq!(found, if enabled { 3 } else { 0 });
        }
    }
}
