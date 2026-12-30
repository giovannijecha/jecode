use super::*;
use crate::test_support::Directory;
use std::fs;

fn fixture() -> (Directory, std::path::PathBuf) {
    let directory = Directory::new();
    let root = fs::canonicalize(directory.path()).unwrap();
    (directory, root)
}

pub(super) fn put(root: &Path, path: &str, content: impl AsRef<[u8]>) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

fn run<const N: usize>(root: &Path, name: &str, fields: [(&str, Value); N]) -> Value {
    execute(root, name, &Value::object(fields), &Cancellation::default()).unwrap()
}

pub(super) fn paths<'a>(value: &'a Value, key: &str) -> Vec<&'a str> {
    value
        .get(key)
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry.get("path").unwrap().as_str().unwrap())
        .collect()
}

#[test]
fn list_pages_shallower_entries_before_descendants() {
    let (_directory, root) = fixture();
    for path in ["z.txt", "src/b.rs", "src/a.rs", "a.txt"] {
        put(&root, path, "source");
    }
    let first = run(
        &root,
        "list",
        [
            ("recursive", Value::Bool(true)),
            ("limit", Value::number(2)),
        ],
    );
    assert_eq!(paths(&first, "entries"), ["a.txt", "src"]);
    assert_eq!(first.get("next_offset"), Some(&Value::number(3)));
    assert_eq!(first.get("complete"), Some(&Value::Bool(false)));
    let second = run(
        &root,
        "list",
        [
            ("recursive", Value::Bool(true)),
            ("offset", Value::number(3)),
        ],
    );
    assert_eq!(paths(&second, "entries"), ["z.txt", "src/a.rs", "src/b.rs"]);
    assert_eq!(second.get("complete"), Some(&Value::Bool(true)));
    assert_eq!(second.get("next_offset"), Some(&Value::Null));
    let entries = second.get("entries").unwrap().as_array().unwrap();
    assert!(entries[0].get("depth").is_none());
    assert_eq!(entries[1].get("depth"), Some(&Value::number(2)));
    let shallow = run(&root, "list", []);
    assert_eq!(paths(&shallow, "entries"), ["a.txt", "src", "z.txt"]);
    let scoped = run(&root, "list", [("path", Value::string("src"))]);
    assert_eq!(paths(&scoped, "entries"), ["src/a.rs", "src/b.rs"]);
    let direct = &scoped.get("entries").unwrap().as_array().unwrap()[0];
    assert!(direct.get("depth").is_none());
    assert_eq!(direct.get("size"), Some(&Value::number(6)));
}

#[test]
fn compact_list_resumes_at_the_first_entry_outside_the_byte_budget() {
    let (_directory, root) = fixture();
    // Stay below the entry limit but exceed a page even with implicit depth.
    let suffix = "界".repeat(77);
    let names: Vec<_> = (0..250).map(|i| format!("{i:03}{suffix}")).collect();
    for name in &names {
        put(&root, name, "");
    }
    let page = |offset| {
        run(
            &root,
            "list",
            [("offset", offset), ("limit", Value::number(500))],
        )
    };
    let first = page(Value::number(1));
    assert_eq!(first.get("truncated"), Some(&Value::Bool(true)));
    let second = page(first.get("next_offset").unwrap().clone());
    assert_eq!(second.get("complete"), Some(&Value::Bool(true)));
    for result in [&first, &second] {
        assert!(result.encode().len() <= crate::tools::OUTPUT_LIMIT);
        assert_eq!(result.get("skipped"), Some(&Value::object([])));
    }
    let mut listed = paths(&first, "entries");
    listed.extend(paths(&second, "entries"));
    assert_eq!(listed, names);
}

#[test]
fn recursive_list_keeps_project_roots_on_the_first_page() {
    let (_directory, root) = fixture();
    for path in ["index.html", "package.json", "src/spec.json"] {
        put(&root, path, "workspace");
    }
    for index in 0..220 {
        put(
            &root,
            &format!("node_modules/package/file-{index:03}.js"),
            "dependency",
        );
    }
    let arguments = [
        ("recursive", Value::Bool(true)),
        ("include_hidden", Value::Bool(true)),
    ];
    let first = run(&root, "list", arguments.clone());
    let first_paths = paths(&first, "entries");
    assert_eq!(
        &first_paths[..4],
        ["index.html", "node_modules", "package.json", "src"],
        "a descendant subtree must not fill the page before root entries"
    );
    assert!(first_paths.contains(&"src/spec.json"));
    assert_eq!(first_paths.len(), 200);
    let next = first.get("next_offset").unwrap();
    assert_eq!(next, &Value::number(201));
    let [recursive, hidden] = arguments;
    let second = run(&root, "list", [recursive, hidden, ("offset", next.clone())]);
    assert_eq!(second.get("complete"), Some(&Value::Bool(true)));
    let all = first_paths
        .into_iter()
        .chain(paths(&second, "entries"))
        .collect::<Vec<_>>();
    assert_eq!(all.len(), 226);
    assert_eq!(
        all.iter().collect::<std::collections::HashSet<_>>().len(),
        all.len()
    );
}

#[test]
fn discovery_filters_hidden_ignored_files_and_directory_rules_independently() {
    let (_directory, root) = fixture();
    put(&root, ".git/info/exclude", "private.txt\n");
    put(&root, ".gitignore", "*.log\ncache/\nonly-dir/\n");
    put(&root, "src/.gitignore", "!kept.log\n");
    for path in [
        ".secret",
        "public.txt",
        "private.txt",
        "lost.log",
        "cache/data.txt",
        "src/kept.log",
        "src/lost.log",
        "only-dir",
    ] {
        put(&root, path, "needle");
    }
    let listed = run(&root, "list", [("recursive", Value::Bool(true))]);
    assert_eq!(
        paths(&listed, "entries"),
        ["only-dir", "public.txt", "src", "src/kept.log"]
    );
    assert!(
        listed
            .get("skipped")
            .unwrap()
            .get("hidden")
            .unwrap()
            .as_usize()
            .unwrap()
            > 0
    );
    let ignored = run(&root, "list", [("include_ignored", Value::Bool(true))]);
    assert!(paths(&ignored, "entries").contains(&"private.txt"));
    assert!(!paths(&ignored, "entries").contains(&".secret"));
    let hidden = run(&root, "list", [("include_hidden", Value::Bool(true))]);
    assert!(paths(&hidden, "entries").contains(&".secret"));
    assert!(!paths(&hidden, "entries").contains(&"private.txt"));
    assert!(!paths(&hidden, "entries").contains(&".git"));
    let explicit = run(
        &root,
        "search",
        [
            ("path", Value::string("private.txt")),
            ("query", Value::string("needle")),
        ],
    );
    assert_eq!(paths(&explicit, "blocks"), ["private.txt"]);
    let hidden_dir = run(&root, "list", [("path", Value::string(".git"))]);
    assert_eq!(paths(&hidden_dir, "entries"), [".git/info"]);
}

#[test]
fn explicit_globs_are_workspace_relative_and_do_not_prune_unmatched_directories() {
    let (_directory, root) = fixture();
    put(&root, "src/nested/main.rs", "needle");
    put(&root, "src/other.txt", "needle");
    put(&root, "root.rs", "needle");
    let rust = run(
        &root,
        "list",
        [
            ("recursive", Value::Bool(true)),
            ("pattern", Value::string("*.rs")),
        ],
    );
    assert_eq!(paths(&rust, "entries"), ["root.rs", "src/nested/main.rs"]);
    let scoped = run(
        &root,
        "search",
        [
            ("path", Value::string("src")),
            ("pattern", Value::string("src/**/*.rs")),
            ("query", Value::string("needle")),
        ],
    );
    assert_eq!(paths(&scoped, "blocks"), ["src/nested/main.rs"]);
    let empty = run(&root, "list", [("pattern", Value::string("*.none"))]);
    assert!(paths(&empty, "entries").is_empty());
    assert_eq!(empty.get("complete"), Some(&Value::Bool(true)));
}

#[test]
fn search_returns_line_context_exact_match_bytes_and_live_pagination() {
    let (_directory, root) = fixture();
    put(
        &root,
        "sample.txt",
        "before\r\nneedle one\r\nbridge\r\nneedle two\r\nafter\r\n",
    );
    let first = run(
        &root,
        "search",
        [
            ("query", Value::string("needle")),
            ("context", Value::number(1)),
            ("limit", Value::number(1)),
        ],
    );
    let lines = first.get("blocks").unwrap().as_array().unwrap()[0]
        .get("lines")
        .unwrap()
        .as_array()
        .unwrap();
    assert_eq!(lines.len(), 3);
    let matched = &lines[1];
    assert_eq!(matched.get("line"), Some(&Value::number(2)));
    assert_eq!(matched.get("match_byte_offset"), Some(&Value::number(0)));
    assert_eq!(matched.get("text"), Some(&Value::string("needle one")));
    assert!(matched.get("text_truncated").is_none());
    assert_eq!(lines[0].get("text"), Some(&Value::string("before")));
    assert_eq!(lines[2].get("line"), Some(&Value::number(3)));
    assert_eq!(first.get("next_offset"), Some(&Value::number(2)));
    // Default context is 0 (matching lines only).
    let default_ctx = run(&root, "search", [("query", Value::string("needle"))]);
    assert_eq!(
        default_ctx.get("blocks").unwrap().as_array().unwrap()[0]
            .get("lines")
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let second = run(
        &root,
        "search",
        [
            ("query", Value::string("needle")),
            ("offset", Value::number(2)),
            ("context", Value::number(1)),
        ],
    );
    assert_eq!(second.get("matches_returned"), Some(&Value::number(1)));
    assert_eq!(
        crate::test_support::search_hits(&second)[0].get("line"),
        Some(&Value::number(4))
    );
    assert_eq!(second.get("complete"), Some(&Value::Bool(true)));
    assert_eq!(second.get("next_offset"), Some(&Value::Null));
}

#[test]
fn search_is_literal_ascii_case_optional_and_retains_unicode() {
    let (_directory, root) = fixture();
    put(&root, "source.txt", "a.*b\nA.*B\naXYZb\nà🙂 NEEDLE\n");
    let literal = run(&root, "search", [("query", Value::string("a.*b"))]);
    assert_eq!(literal.get("matches_returned"), Some(&Value::number(1)));
    let folded = run(
        &root,
        "search",
        [
            ("query", Value::string("a.*b")),
            ("case_sensitive", Value::Bool(false)),
            ("context", Value::number(0)),
        ],
    );
    assert_eq!(folded.get("matches_returned"), Some(&Value::number(2)));
    let unicode = run(
        &root,
        "search",
        [
            ("query", Value::string("à🙂 needle")),
            ("case_sensitive", Value::Bool(false)),
        ],
    );
    assert_eq!(unicode.get("matches_returned"), Some(&Value::number(1)));
    let missing = run(&root, "search", [("query", Value::string("absent"))]);
    assert_eq!(missing.get("matches_returned"), Some(&Value::number(0)));
    assert_eq!(missing.get("complete"), Some(&Value::Bool(true)));
}

#[test]
fn search_supports_exclude_gitignore_case_folding_and_line_relative_offsets() {
    let (_directory, root) = fixture();
    put(&root, ".gitignore", "ignored.txt\n");
    put(&root, "ignored.txt", "fn ignored_123() {}\n");
    put(&root, "vendor/skip.rs", "fn alpha_42() {}\n");
    put(
        &root,
        "code.rs",
        "header\r\n  fn alpha_42() {}\r\n  FN ALPHA_42() {}\r\n",
    );
    let matched = run(
        &root,
        "search",
        [
            ("query", Value::string("fn alpha_42(")),
            ("exclude", Value::Array(vec![Value::string("vendor/")])),
        ],
    );
    assert_eq!(paths(&matched, "blocks"), ["code.rs"]);
    assert_eq!(matched.get("matches_returned"), Some(&Value::number(1)));
    let hit = crate::test_support::search_hits(&matched)[0];
    assert_eq!(hit.get("line"), Some(&Value::number(2)));
    assert_eq!(hit.get("match_byte_offset"), Some(&Value::number(2)));
    let read = super::super::files::read_page(
        &root.join("code.rs"),
        &Value::object([
            ("offset", hit.get("line").unwrap().clone()),
            ("byte_offset", hit.get("match_byte_offset").unwrap().clone()),
        ]),
        &Cancellation::default(),
        &crate::redact::Redactor::empty(),
    )
    .unwrap();
    assert!(
        read.get("content")
            .unwrap()
            .as_str()
            .unwrap()
            .starts_with("2: fn alpha_42()")
    );

    let folded = run(
        &root,
        "search",
        [
            ("query", Value::string("fn alpha_42(")),
            ("case_sensitive", Value::Bool(false)),
            ("exclude", Value::Array(vec![Value::string("vendor/")])),
        ],
    );
    assert_eq!(folded.get("matches_returned"), Some(&Value::number(2)));

    // Removed regex parameter is rejected by the tool contract.
    let tools = crate::tools::Tools::new(&root).unwrap();
    let rejected = tools.execute("search", r#"{"query":"fn","regex":true}"#);
    assert!(rejected.get("error").is_some(), "{rejected:?}");
}

#[test]
fn long_line_search_streams_across_utf8_and_chunk_boundaries_and_can_be_read_again() {
    let (_directory, root) = fixture();
    let source = format!(
        "{}🙂needle{}\n",
        "x".repeat(16 * 1024 - 1),
        "y".repeat(256 * 1024)
    );
    put(&root, "long.txt", &source);
    let result = run(&root, "search", [("query", Value::string("🙂needle"))]);
    assert!(result.encode().len() <= crate::tools::OUTPUT_LIMIT);
    let matched = crate::test_support::search_hits(&result)[0];
    assert_eq!(
        matched.get("match_byte_offset"),
        Some(&Value::number(16 * 1024 - 1))
    );
    assert_eq!(
        matched.get("byte_offset"),
        Some(&Value::number(16 * 1024 - 1 + "🙂needle".len() / 2 - 512))
    );
    assert_eq!(matched.get("text_truncated"), Some(&Value::Bool(true)));
    let text = matched.get("text").unwrap().as_str().unwrap();
    assert!(text.len() <= 1024);
    assert!(text.contains("🙂needle"));
    let read = super::super::files::read_page(
        &root.join("long.txt"),
        &Value::object([
            ("offset", matched.get("line").unwrap().clone()),
            (
                "byte_offset",
                matched.get("match_byte_offset").unwrap().clone(),
            ),
        ]),
        &Cancellation::default(),
        &crate::redact::Redactor::empty(),
    )
    .unwrap();
    assert!(
        read.get("content")
            .unwrap()
            .as_str()
            .unwrap()
            .starts_with("1: 🙂needle")
    );
}

#[test]
fn wide_search_windows_stay_centered_and_locatable_even_on_a_context_line() {
    let (_directory, root) = fixture();
    let prefix = "x".repeat(16 * 1024 - 1);
    for size in [1, 1023, 1024, 1025, 2048, 33000] {
        let query = "A".repeat(size);
        let line = format!("{prefix}{query}{}", "z".repeat(1200));
        put(&root, "wide", format!("{line}\r\n{line}"));
        let result = run(
            &root,
            "search",
            [
                ("query", Value::string(&query)),
                ("context", Value::number(1)),
                ("limit", Value::number(1)),
            ],
        );
        let block = &result.get("blocks").unwrap().as_array().unwrap()[0];
        let lines = block.get("lines").unwrap().as_array().unwrap();
        assert_eq!(lines.len(), 2);
        let start = prefix.len() + size / 2 - 512;
        for (index, row) in lines.iter().enumerate() {
            assert_eq!(row.get("match_byte_offset").is_some(), index == 0);
            let offset = row.get("byte_offset").and_then(Value::as_usize).unwrap();
            assert!(offset.abs_diff(start) <= 1, "size={size}, offset={offset}");
            assert_eq!(
                row.get("text").unwrap().as_str(),
                Some(&line[offset..offset + 1024])
            );
        }
    }
}

#[test]
fn search_pages_by_encoded_budget_and_does_not_hide_invalid_file_tails() {
    let (_directory, root) = fixture();
    let source = format!("needle{}\n", "x".repeat(1600)).repeat(150);
    put(&root, "a.txt", source);
    let first = run(
        &root,
        "search",
        [
            ("query", Value::string("needle")),
            ("context", Value::number(2)),
            ("limit", Value::number(1000)),
        ],
    );
    assert!(first.encode().len() <= crate::tools::OUTPUT_LIMIT);
    assert!(first.get("matches_returned").unwrap().as_usize().unwrap() < 150);
    assert!(first.get("next_offset").unwrap().as_usize().unwrap() > 1);
    put(&root, "binary.bin", b"\0needle");
    put(
        &root,
        "invalid.txt",
        b"needle valid\n\xffbad\nneedle missed\n",
    );
    let partial = run(
        &root,
        "search",
        [
            ("query", Value::string("needle")),
            ("path", Value::string("invalid.txt")),
        ],
    );
    assert_eq!(partial.get("matches_returned"), Some(&Value::number(1)));
    assert_eq!(partial.get("complete"), Some(&Value::Bool(false)));
    assert_eq!(partial.get("errors_count"), Some(&Value::number(1)));
    let binary = run(
        &root,
        "search",
        [
            ("query", Value::string("needle")),
            ("path", Value::string("binary.bin")),
        ],
    );
    assert_eq!(binary.get("matches_returned"), Some(&Value::number(0)));
    assert_eq!(
        binary.get("skipped").unwrap().get("binary"),
        Some(&Value::number(1))
    );
    assert_eq!(binary.get("complete"), Some(&Value::Bool(true)));
}

#[test]
fn invalid_arguments_and_cancellation_fail_without_writing() {
    let (_directory, root) = fixture();
    for (name, arguments) in [
        ("search", Value::object([("query", Value::string(""))])),
        (
            "search",
            Value::object([("query", Value::string("two\nlines"))]),
        ),
        (
            "search",
            Value::object([
                ("query", Value::string("x")),
                ("context", Value::number(11)),
            ]),
        ),
        ("list", Value::object([("limit", Value::number(0))])),
        (
            "list",
            Value::object([("recursive", Value::string("true"))]),
        ),
        ("list", Value::object([("path", Value::string(".."))])),
        ("list", Value::object([("path", Value::string("missing"))])),
    ] {
        assert!(execute(&root, name, &arguments, &Cancellation::default()).is_err());
    }
    let cancel = Cancellation::default();
    cancel.cancel();
    assert!(
        execute(&root, "list", &Value::object([]), &cancel)
            .unwrap_err()
            .contains("cancelled")
    );
    assert!(
        execute(
            &root,
            "search",
            &Value::object([("query", Value::string("needle"))]),
            &cancel
        )
        .unwrap_err()
        .contains("cancelled")
    );
    assert_eq!(fs::read_dir(root).unwrap().count(), 0);
}

#[cfg(unix)]
#[test]
fn recursive_discovery_lists_but_does_not_follow_symlinks_or_special_files() {
    use std::os::unix::fs::symlink;
    let (_directory, root) = fixture();
    let (_outside, outside) = fixture();
    put(&outside, "outside.txt", "needle");
    put(&root, "inside.txt", "needle");
    symlink(&outside, root.join("linked")).unwrap();
    symlink(&root, root.join("cycle")).unwrap();
    let list = run(&root, "list", [("recursive", Value::Bool(true))]);
    assert_eq!(paths(&list, "entries"), ["cycle", "inside.txt", "linked"]);
    let search = run(&root, "search", [("query", Value::string("needle"))]);
    assert_eq!(paths(&search, "blocks"), ["inside.txt"]);
    assert_eq!(
        search.get("skipped").unwrap().get("links"),
        Some(&Value::number(2))
    );
}

#[cfg(windows)]
#[test]
fn recursive_discovery_lists_but_does_not_follow_junctions() {
    let (_directory, root) = fixture();
    let (_outside, outside) = fixture();
    put(&outside, "outside.txt", "needle");
    put(&root, "inside.txt", "needle");
    for (name, target) in [("linked", &outside), ("cycle", &root)] {
        let created = std::process::Command::new("cmd.exe")
            .args(["/c", "mklink", "/J"])
            .arg(root.join(name))
            .arg(target)
            .output()
            .unwrap();
        assert!(created.status.success(), "{created:?}");
    }
    let list = run(&root, "list", [("recursive", Value::Bool(true))]);
    assert_eq!(paths(&list, "entries"), ["cycle", "inside.txt", "linked"]);
    let search = run(&root, "search", [("query", Value::string("needle"))]);
    assert_eq!(paths(&search, "blocks"), ["inside.txt"]);
    assert_eq!(
        search.get("skipped").unwrap().get("links"),
        Some(&Value::number(2))
    );
}
