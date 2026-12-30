use super::*;

#[test]
#[ignore = "requires a real interactive Windows console and manual keyboard input"]
fn interactive_windows_smoke() {
    let directory = Directory::new();
    fs::write(
        directory.path().join("fixture.txt"),
        (1..=80)
            .map(|n| format!("fixture line {n}\n"))
            .collect::<String>(),
    )
    .unwrap();
    let fixture = HttpFixture::new(vec![
            (
                200,
                completion(
                    "I will inspect the fixture.",
                    vec![
                        tool_call(
                            "read-1",
                            "read",
                            Value::object([("path", Value::string("fixture.txt"))]),
                        ),
                    ],
                ),
            ),
            (
                200,
                completion(
                    "\n  \n",
                    vec![
                        tool_call(
                            "write-1",
                            "write",
                            Value::object([
                                ("path", Value::string("generated.rs")),
                                ("content", Value::string("fn fixture() {\n    println!(\"before\");\n}\n")),
                            ]),
                        ),
                    ],
                ),
            ),
            (
                200,
                completion(
                    "",
                    vec![
                        tool_call(
                            "edit-1",
                            "edit",
                            Value::object([
                                ("path", Value::string("generated.rs")),
                                (
                                    "edits",
                                    Value::Array(vec![Value::object([
                                        ("old_text", Value::string("before")),
                                        ("new_text", Value::string("after")),
                                    ])]),
                                ),
                            ]),
                        ),
                    ],
                ),
            ),
            (
                200,
                completion(
                    "",
                    vec![
                        tool_call(
                            "execute-1",
                            "execute",
                            crate::test_support::execute_args(&[
                                "out:stdout fixture\n", "err:stderr fixture\n", "sleep:2000",
                            ]),
                        ),
                    ],
                ),
            ),
            (
                200,
                completion(
                    "",
                    vec![
                        tool_call("error-1", "execute", crate::test_support::execute_args(&[
                            "err:fixture command failed\n", "exit:7",
                        ])),
                    ],
                ),
            ),
            (200, completion(
                "# Tool fixture completed\nThe tool output stays compact.\n\n```rust\nlet value = 1;\n\nprintln!(\"verified\");\n```\n\nSend a second task to inspect conversation scrolling.",
                vec![])),
            (200, completion(
                &format!("# Fixture verified\n\nAll four tools returned captured results.\nOne fixture command intentionally exited with **code 7**.\n\n- Inspect the compact tool previews above.\n- Scroll the conversation with the wheel or Page Up/Down.\n- Browse prompt history with Up/Down.\n\n```rust\nfn fixture() {{\n    let max_requests = 40;\n    println!(\"verified\"); // display fixture\n}}\n```\n\n{}",
                    "This later paragraph keeps the original Trace receipts in the conversation history.\n\n".repeat(30)),
                vec![])),
        ]);
    let agent = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(directory.path()).unwrap(),
    );
    agent.modes().set(crate::mode::Mode::Full).unwrap();
    launch(
        agent,
        config(&directory),
        None,
        Default::default(),
        None,
        Default::default(),
    )
    .unwrap();
    assert_eq!(fixture.finish().len(), 7);
    assert!(
        fs::read_to_string(directory.path().join("generated.rs"))
            .unwrap()
            .contains("after")
    );
    let exports: Vec<_> = fs::read_dir(directory.path())
        .unwrap()
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("JECODE-SESSION-")
        })
        .collect();
    assert!(!exports.is_empty(), "use /export during the smoke test");
    let text = fs::read_to_string(exports.last().unwrap().path()).unwrap();
    assert!(!text.contains("isolated-fixture-key"));
    let export = json::parse(&text).unwrap();
    let success = exported_execution(&export, "execute-1", 0);
    let failure = exported_execution(&export, "error-1", 7);
    for (result, stream, expected) in [
        (&success, "stdout", "stdout fixture\n"),
        (&success, "stderr", "stderr fixture\n"),
        (&failure, "stderr", "fixture command failed\n"),
    ] {
        assert_eq!(
            result.get(stream).unwrap().get("head"),
            Some(&Value::string(expected))
        );
    }
    assert!(
        text.contains("fixture line 80"),
        "exports keep captured output beyond the preview"
    );
}
