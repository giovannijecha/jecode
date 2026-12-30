use super::*;
use crate::test_support::Directory;
use std::fs;

#[cfg(target_os = "linux")]
#[test]
fn search_masks_pseudo_files_that_report_zero_size() {
    let project = Directory::new();
    let source = "/proc/version";
    assert_eq!(fs::metadata(source).unwrap().len(), 0);
    // Use a public procfs string as a synthetic credential matcher.
    let text = "Linux version";
    let mut tools = crate::tools::Tools::new(project.path()).unwrap();
    tools.configure_output(
        project.path().join("output"),
        crate::redact::Redactor::new(text.into()),
    );
    let result = tools.execute(
        "search",
        &Value::object([
            ("path", Value::string(source)),
            ("query", Value::string(text)),
            ("context", Value::number(0)),
        ])
        .encode(),
    );
    assert_eq!(
        result.get("complete"),
        Some(&Value::Bool(true)),
        "{result:?}"
    );
    assert_eq!(result.get("matches_returned"), Some(&Value::number(1)));
    assert!(!result.encode().contains(text));
    assert!(result.encode().contains("[redacted]"));
}

#[test]
fn recursive_list_prunes_excluded_subtrees_before_the_page_limit() {
    let project = Directory::new();
    let root = fs::canonicalize(project.path()).unwrap();
    for directory in ["node_modules/package", "src/node_modules"] {
        fs::create_dir_all(root.join(directory)).unwrap();
    }
    for index in 0..220 {
        fs::write(
            root.join(format!("node_modules/package/file-{index:03}.json")),
            "dependency",
        )
        .unwrap();
    }
    for file in [
        "package.json",
        "src/spec.json",
        "src/output.bak",
        "src/node_modules/example.json",
    ] {
        fs::write(root.join(file), "fixture").unwrap();
    }
    let result = execute(
        &root,
        "list",
        &Value::object([
            ("recursive", Value::Bool(true)),
            ("include_hidden", Value::Bool(true)),
            ("include_ignored", Value::Bool(true)),
            (
                "exclude",
                Value::Array(["node_modules", "src/*.bak"].map(Value::string).into()),
            ),
        ]),
        &Cancellation::default(),
    )
    .unwrap();
    assert_eq!(result.get("complete"), Some(&Value::Bool(true)));
    assert_eq!(result.get("next_offset"), Some(&Value::Null));
    let paths = result
        .get("entries")
        .and_then(Value::as_array)
        .unwrap()
        .iter()
        .map(|entry| entry.get("path").and_then(Value::as_str).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(paths, ["package.json", "src", "src/spec.json"]);

    let scoped = execute(
        &root,
        "list",
        &Value::object([
            ("path", Value::string("node_modules")),
            ("exclude", Value::Array(vec![Value::string("node_modules")])),
        ]),
        &Cancellation::default(),
    )
    .unwrap();
    assert_eq!(scoped.get("entries_returned"), Some(&Value::number(1)));
}

#[test]
fn a_trailing_slash_excludes_only_directories_at_any_depth() {
    let project = Directory::new();
    let root = fs::canonicalize(project.path()).unwrap();
    for directory in ["build/cache", "src/build", "docs/out"] {
        fs::create_dir_all(root.join(directory)).unwrap();
    }
    for file in [
        "build/cache/entry",
        "src/build/entry",
        "src/target",
        "docs/out/page",
    ] {
        fs::write(root.join(file), "fixture").unwrap();
    }
    let result = execute(
        &root,
        "list",
        &Value::object([
            ("recursive", Value::Bool(true)),
            (
                "exclude",
                Value::Array(
                    ["build/", "target/", "docs/out//"]
                        .map(Value::string)
                        .into(),
                ),
            ),
        ]),
        &Cancellation::default(),
    )
    .unwrap();
    let paths = result
        .get("entries")
        .and_then(Value::as_array)
        .unwrap()
        .iter()
        .map(|entry| entry.get("path").and_then(Value::as_str).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(paths, ["docs", "src", "src/target"]);
}

#[test]
fn list_exclude_validates_each_glob() {
    let project = Directory::new();
    let root = fs::canonicalize(project.path()).unwrap();
    for exclude in [
        Value::string("node_modules"),
        Value::Array(vec![Value::Null]),
        Value::Array(vec![Value::string("")]),
        Value::Array(vec![Value::string("/")]),
    ] {
        let failure = execute(
            &root,
            "list",
            &Value::object([("exclude", exclude)]),
            &Cancellation::default(),
        )
        .unwrap_err();
        assert_eq!(failure, "exclude must be an array of nonempty path globs");
    }
}

#[test]
fn a_large_absent_query_cannot_expand_the_result_beyond_the_tool_budget() {
    let project = Directory::new();
    let root = fs::canonicalize(project.path()).unwrap();
    fs::write(project.path().join("source.txt"), "ordinary text\n").unwrap();
    let result = execute(
        &root,
        "search",
        &Value::object([("query", Value::string("x".repeat(70 * 1024)))]),
        &Cancellation::default(),
    )
    .unwrap();
    assert_eq!(result.get("matches_returned"), Some(&Value::number(0)));
    assert_eq!(result.get("complete"), Some(&Value::Bool(true)));
    assert!(result.encode().len() <= super::super::OUTPUT_LIMIT);
}

#[test]
fn complete_preview_at_the_boundary_excludes_line_breaks_from_truncation() {
    for newline in ["\n", "\r\n"] {
        let project = Directory::new();
        let root = fs::canonicalize(project.path()).unwrap();
        fs::write(
            project.path().join("source.txt"),
            format!("{}{}", "x".repeat(1024), newline),
        )
        .unwrap();
        let result = execute(
            &root,
            "search",
            &Value::object([("query", Value::string("x"))]),
            &Cancellation::default(),
        )
        .unwrap();
        let row = crate::test_support::search_hits(&result)[0];
        assert_eq!(row.get("text").and_then(Value::as_str).unwrap().len(), 1024);
        assert!(row.get("text_truncated").is_none());
    }
}

#[test]
fn full_preview_sized_match_after_one_prefix_byte_is_not_truncated() {
    let project = Directory::new();
    let root = fs::canonicalize(project.path()).unwrap();
    let query = format!("{}Z", "a".repeat(1023));
    assert_eq!(query.len(), 1024);
    fs::write(project.path().join("line.txt"), format!("x{query}\n")).unwrap();
    let result = execute(
        &root,
        "search",
        &Value::object([("query", Value::string(&query))]),
        &Cancellation::default(),
    )
    .unwrap();
    let row = crate::test_support::search_hits(&result)[0];
    assert_eq!(row.get("match_byte_offset"), Some(&Value::number(1)));
    assert_eq!(row.get("byte_offset"), Some(&Value::number(1)));
    assert_eq!(
        row.get("text").and_then(Value::as_str),
        Some(query.as_str())
    );
    assert_eq!(row.get("text_truncated"), Some(&Value::Bool(true)));
}

#[test]
fn a_match_too_large_for_one_page_is_returned_clipped_not_refused() {
    // Escaped control characters make each context line encode about six
    // times its length, so one match with context exceeds a page.
    let project = Directory::new();
    let root = fs::canonicalize(project.path()).unwrap();
    let noisy = "\u{1}".repeat(1000);
    let mut text = String::new();
    for _ in 0..10 {
        text.push_str(&noisy);
        text.push('\n');
    }
    text.push_str(&noisy);
    text.push_str("needle\n");
    for _ in 0..10 {
        text.push_str(&noisy);
        text.push('\n');
    }
    fs::write(project.path().join("minified.txt"), text).unwrap();
    let result = execute(
        &root,
        "search",
        &Value::object([
            ("query", Value::string("needle")),
            ("context", Value::number(10)),
        ]),
        &Cancellation::default(),
    )
    .unwrap();
    let blocks = result.get("blocks").and_then(Value::as_array).unwrap();
    assert_eq!(blocks.len(), 1, "{}", result.encode().len());
    assert_eq!(blocks[0].get("path"), Some(&Value::string("minified.txt")));
    let lines = blocks[0].get("lines").unwrap().as_array().unwrap();
    assert_eq!(lines.len(), 21);
    let found = crate::test_support::search_hits(&result)[0];
    assert_eq!(found.get("line"), Some(&Value::number(11)));
    assert_eq!(blocks[0].get("clipped"), Some(&Value::Bool(true)));
    // Context gives way first, so the clipped block still shows the match.
    let shown = found.get("text").and_then(Value::as_str).unwrap();
    assert!(shown.contains("needle"), "{shown:?}");
    for line in lines {
        if line.get("match_byte_offset").is_none() {
            assert_eq!(line.get("text_truncated"), Some(&Value::Bool(true)));
        }
    }
    let read = crate::tools::files::read_page(
        &root.join("minified.txt"),
        &Value::object([
            ("offset", found.get("line").unwrap().clone()),
            (
                "byte_offset",
                found.get("match_byte_offset").unwrap().clone(),
            ),
        ]),
        &Cancellation::default(),
        &crate::redact::Redactor::empty(),
    )
    .unwrap();
    assert!(
        read.get("content")
            .and_then(Value::as_str)
            .unwrap()
            .starts_with("11: needle")
    );
    assert!(result.encode().len() <= super::super::OUTPUT_LIMIT);
}

#[test]
fn page_limits_past_their_maximum_return_a_full_page_instead_of_an_error() {
    let project = Directory::new();
    let root = fs::canonicalize(project.path()).unwrap();
    let lines: String = (1..=2500).map(|line| format!("line {line}\n")).collect();
    fs::write(project.path().join("long.txt"), lines).unwrap();
    let listed = execute(
        &root,
        "list",
        &Value::object([("limit", Value::number(5000))]),
        &Cancellation::default(),
    )
    .unwrap();
    assert_eq!(listed.get("entries_returned"), Some(&Value::number(1)));
    let tools = crate::tools::Tools::new(&root).unwrap();
    let read = tools.execute(
        "read",
        &Value::object([
            ("path", Value::string("long.txt")),
            ("limit", Value::number(5000)),
        ])
        .encode(),
    );
    assert!(read.get("error").is_none(), "{read:?}");
    assert_eq!(read.get("next_offset"), Some(&Value::number(2001)));
}

#[test]
fn discovery_omits_empty_details_but_keeps_zero_sizes_and_page_status() {
    let project = Directory::new();
    let root = fs::canonicalize(project.path()).unwrap();
    fs::create_dir(root.join("dir")).unwrap();
    fs::write(root.join("empty"), "").unwrap();
    fs::write(root.join(".hidden"), "hit").unwrap();
    for name in ["list", "search"] {
        let args = if name == "search" {
            Value::object([("query", Value::string("hit"))])
        } else {
            Value::object([])
        };
        let page = execute(&root, name, &args, &Cancellation::default()).unwrap();
        assert_eq!(
            page.get("skipped"),
            Some(&Value::object([("hidden", Value::number(1))]))
        );
        assert_eq!(page.get("errors_count"), Some(&Value::number(0)));
        assert_eq!(page.get("complete"), Some(&Value::Bool(true)));
        assert_eq!(page.get("truncated"), Some(&Value::Bool(false)));
        assert_eq!(page.get("next_offset"), Some(&Value::Null));
        for key in ["errors", "errors_truncated", "output_limit_bytes"] {
            assert!(page.get(key).is_none(), "unexpected {key}");
        }
        if name == "list" {
            let entries = page.get("entries").unwrap().as_array().unwrap();
            assert_eq!(
                entries[0].get("type").and_then(Value::as_str),
                Some("directory")
            );
            assert!(entries[0].get("size").is_none());
            assert_eq!(entries[1].get("size"), Some(&Value::number(0)));
        }
    }
}

#[test]
fn a_diagnostic_over_budget_still_marks_the_page_incomplete() {
    let project = Directory::new();
    let root = fs::canonicalize(project.path()).unwrap();
    let args = Value::object([]);
    let cancel = Cancellation::default();
    let mut walk = Walk::new(&root, &args, false, false, &cancel).unwrap();
    let page = Page::new(&args, 200, 2000, &walk).unwrap();
    walk.error("file", "x".repeat(walk::ERROR_BYTES));
    let result = page.finish(walk, None).unwrap();
    assert_eq!(result.get("errors_count"), Some(&Value::number(1)));
    assert_eq!(result.get("errors"), Some(&Value::Array(vec![])));
    assert_eq!(result.get("errors_truncated"), Some(&Value::Bool(true)));
    assert_eq!(result.get("truncated"), Some(&Value::Bool(false)));
    assert_eq!(result.get("complete"), Some(&Value::Bool(false)));
}
