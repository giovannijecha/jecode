use super::*;
use crate::test_support::Directory;
use crate::tools::OUTPUT_LIMIT;

fn read(root: &Path, arguments: &Value) -> Result<Value, String> {
    super::read(root, arguments, &crate::cancel::Cancellation::default())
}

fn arguments(entries: &[(&str, &str)]) -> Value {
    Value::Object(
        entries
            .iter()
            .map(|(key, value)| ((*key).into(), Value::string(*value)))
            .collect(),
    )
}

fn edit_arguments(path: &str, old: &str, new: &str) -> Value {
    Value::object([
        ("path", Value::string(path)),
        (
            "edits",
            Value::Array(vec![Value::object([
                ("old_text", Value::string(old)),
                ("new_text", Value::string(new)),
            ])]),
        ),
    ])
}

#[test]
fn cancellation_preserves_files_before_write_or_edit_installation() {
    let directory = Directory::new();
    let root = fs::canonicalize(directory.path()).unwrap();
    fs::write(root.join("source.txt"), "original").unwrap();
    let cancellation = Cancellation::default();
    cancellation.cancel();
    let write = write_with_change(
        &root,
        &arguments(&[("path", "source.txt"), ("content", "replacement")]),
        &cancellation,
    );
    let edit = edit_with_change(
        &root,
        &edit_arguments("source.txt", "original", "replacement"),
        &cancellation,
    );
    assert!(write.unwrap_err().contains("cancelled"));
    assert!(edit.unwrap_err().contains("cancelled"));
    assert_eq!(
        fs::read_to_string(root.join("source.txt")).unwrap(),
        "original"
    );
    assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
}

#[test]
fn file_change_is_captured_only_after_successful_text_modification() {
    let directory = Directory::new();
    let root = fs::canonicalize(directory.path()).unwrap();
    let (result, created) = write_with_change(
        &root,
        &arguments(&[("path", "source.txt"), ("content", "one\ntwo\n")]),
        &Cancellation::default(),
    )
    .unwrap();
    assert_eq!(result.get("status"), Some(&Value::string("created")));
    assert_eq!(result.get("bytes"), Some(&Value::number(8)));
    let created = created.unwrap();
    assert!(created.created);
    assert_eq!((created.added, created.removed), (2, 0));
    let (_, edit_change) = edit_with_change(
        &root,
        &edit_arguments("source.txt", "two", "three"),
        &Cancellation::default(),
    )
    .unwrap();
    let edit_change = edit_change.unwrap();
    assert_eq!((edit_change.added, edit_change.removed), (1, 1));
    let (mismatch, change) = edit_with_change(
        &root,
        &edit_arguments("source.txt", "missing", "x"),
        &Cancellation::default(),
    )
    .unwrap();
    assert!(mismatch.get("error").is_some());
    assert!(change.is_none());
}

#[test]
fn replacing_binary_content_keeps_write_available_without_claiming_a_creation() {
    let directory = Directory::new();
    let root = fs::canonicalize(directory.path()).unwrap();
    fs::write(root.join("binary"), [0, 255]).unwrap();
    let (result, change) = write_with_change(
        &root,
        &arguments(&[("path", "binary"), ("content", "text\n")]),
        &Cancellation::default(),
    )
    .unwrap();
    assert_eq!(result.get("status"), Some(&Value::string("replaced")));
    assert_eq!(result.get("bytes"), Some(&Value::number(5)));
    assert!(change.is_none());
    assert_eq!(fs::read_to_string(root.join("binary")).unwrap(), "text\n");
}

#[test]
fn oversized_previous_text_does_not_prevent_a_write_or_claim_a_diff() {
    let directory = Directory::new();
    let root = fs::canonicalize(directory.path()).unwrap();
    fs::write(root.join("large.txt"), "x".repeat(MAX_DIFF_BYTES + 1)).unwrap();
    let (result, change) = write_with_change(
        &root,
        &arguments(&[("path", "large.txt"), ("content", "replacement\n")]),
        &Cancellation::default(),
    )
    .unwrap();
    assert_eq!(result.get("status"), Some(&Value::string("replaced")));
    assert_eq!(result.get("bytes"), Some(&Value::number(12)));
    assert!(change.is_none());
    assert_eq!(
        fs::read_to_string(root.join("large.txt")).unwrap(),
        "replacement\n"
    );
}

#[test]
fn editing_large_text_preserves_exact_content_without_a_diff_payload() {
    let directory = Directory::new();
    let root = fs::canonicalize(directory.path()).unwrap();
    let original = format!("{}old", "x".repeat(MAX_DIFF_BYTES));
    fs::write(root.join("large.txt"), &original).unwrap();
    let (result, change) = edit_with_change(
        &root,
        &edit_arguments("large.txt", "old", "new"),
        &Cancellation::default(),
    )
    .unwrap();
    assert_eq!(result.get("status"), Some(&Value::string("edited")));
    assert_eq!(result.get("applied"), Some(&Value::number(1)));
    assert!(change.is_none());
    assert_eq!(
        fs::read_to_string(root.join("large.txt")).unwrap(),
        format!("{}new", "x".repeat(MAX_DIFF_BYTES))
    );
}

#[test]
fn reads_ranges_with_original_line_endings_and_replaces_atomically() {
    let directory = Directory::new();
    let root = fs::canonicalize(directory.path()).unwrap();
    write(
        &root,
        &arguments(&[
            ("path", "source.txt"),
            ("content", "first\r\nsecond\r\nthird"),
        ]),
    )
    .unwrap();
    let result = read(
        &root,
        &Value::object([
            ("path", Value::string("source.txt")),
            ("offset", Value::number(2)),
            ("limit", Value::number(1)),
        ]),
    )
    .unwrap();
    assert_eq!(
        result.get("content").unwrap().as_str(),
        Some("2: second\r\n")
    );
    assert_eq!(result.get("next_offset").unwrap().as_usize(), Some(3));
    edit(
        &root,
        &edit_arguments("source.txt", "first\r\nsecond", "updated"),
    )
    .unwrap();
    assert_eq!(
        fs::read_to_string(root.join("source.txt")).unwrap(),
        "updated\r\nthird"
    );
    write(
        &root,
        &arguments(&[("path", "source.txt"), ("content", "replacement")]),
    )
    .unwrap();
    assert_eq!(
        fs::read_to_string(root.join("source.txt")).unwrap(),
        "replacement"
    );
    assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
}

#[test]
fn ambiguous_and_missing_edits_preserve_the_original_file() {
    let directory = Directory::new();
    let root = fs::canonicalize(directory.path()).unwrap();
    fs::write(root.join("source.txt"), "aaaa").unwrap();
    for old in ["aa", "missing", ""] {
        let failure = edit(&root, &edit_arguments("source.txt", old, "changed"));
        assert!(failure.is_err() || failure.as_ref().unwrap().get("error").is_some());
        if let Ok(result) = failure {
            assert_eq!(
                result.get("outcome").and_then(Value::as_str),
                Some("not_started")
            );
            assert_eq!(
                result.get("current_content").and_then(Value::as_str),
                Some("aaaa")
            );
        }
        assert_eq!(fs::read_to_string(root.join("source.txt")).unwrap(), "aaaa");
    }
    assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
}

#[test]
fn rejected_edits_return_bounded_literal_utf8_context_without_touching_the_file() {
    let directory = Directory::new();
    let root = fs::canonicalize(directory.path()).unwrap();
    let original = format!("HEAD\r\n{}\r\nTAIL", "Ω-日本\"\\".repeat(3000));
    fs::write(root.join("source.txt"), &original).unwrap();
    let result = edit(&root, &edit_arguments("source.txt", "missing", "changed")).unwrap();
    assert!(result.get("error").is_some());
    assert_eq!(result.get("context_complete"), Some(&Value::Bool(false)));
    let head = result
        .get("current_content")
        .and_then(Value::as_str)
        .unwrap();
    let tail = result.get("current_tail").and_then(Value::as_str).unwrap();
    let offset = result
        .get("current_tail_byte_offset")
        .and_then(Value::as_usize)
        .unwrap();
    assert!(original.starts_with(head));
    assert_eq!(&original[offset..], tail);
    assert!(head.len() + tail.len() <= 8192);
    assert_eq!(
        fs::read_to_string(root.join("source.txt")).unwrap(),
        original
    );
    assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
}

#[test]
fn file_tools_cannot_traverse_outside_the_root() {
    let directory = Directory::new();
    let workspace = directory.path().join("workspace");
    fs::create_dir(&workspace).unwrap();
    fs::write(directory.path().join("outside.txt"), "untouched").unwrap();
    let root = fs::canonicalize(workspace).unwrap();
    let outside = directory
        .path()
        .join("outside.txt")
        .to_string_lossy()
        .into_owned();
    for path in ["../outside.txt", outside.as_str()] {
        assert!(read(&root, &arguments(&[("path", path)])).is_err());
        assert!(write(&root, &arguments(&[("path", path), ("content", "changed")])).is_err());
        assert!(edit(&root, &edit_arguments(path, "untouched", "changed")).is_err());
    }
    assert!(
        write(
            &root,
            &arguments(&[("path", "../new.txt"), ("content", "changed")])
        )
        .is_err()
    );
    assert!(!directory.path().join("new.txt").exists());
    assert_eq!(
        fs::read_to_string(directory.path().join("outside.txt")).unwrap(),
        "untouched"
    );
}

#[test]
fn invalid_text_is_rejected_and_large_files_are_paged_without_losing_long_lines() {
    let directory = Directory::new();
    let root = fs::canonicalize(directory.path()).unwrap();
    for (name, bytes) in [("binary", vec![0, 1]), ("invalid", vec![0xff])] {
        fs::write(root.join(name), bytes).unwrap();
        assert!(read(&root, &arguments(&[("path", name)])).is_err());
    }
    let content = "🦀".repeat(300_000);
    write(
        &root,
        &arguments(&[("path", "source"), ("content", &content)]),
    )
    .unwrap();
    let mut byte_offset = 0;
    let mut restored = String::new();
    loop {
        let page = read(
            &root,
            &Value::object([
                ("path", Value::string("source")),
                ("offset", Value::number(1)),
                ("byte_offset", Value::number(byte_offset)),
            ]),
        )
        .unwrap();
        let text = page.get("content").and_then(Value::as_str).unwrap();
        assert!(text.len() <= OUTPUT_LIMIT);
        restored.push_str(text.strip_prefix("1: ").unwrap());
        if let Some(next) = page.get("next_byte_offset").and_then(Value::as_usize) {
            assert!(next > byte_offset);
            byte_offset = next;
        } else {
            break;
        }
    }
    assert_eq!(restored, content);
    assert!(
        read(
            &root,
            &Value::object([
                ("path", Value::string("source")),
                ("offset", Value::number(1)),
                ("byte_offset", Value::number(content.len())),
            ]),
        )
        .is_err()
    );
    let editable = format!("{content}\nunique-tail");
    write(
        &root,
        &arguments(&[("path", "large-edit"), ("content", &editable)]),
    )
    .unwrap();
    edit(
        &root,
        &edit_arguments("large-edit", "unique-tail", "updated-tail"),
    )
    .unwrap();
    assert!(
        fs::read_to_string(root.join("large-edit"))
            .unwrap()
            .ends_with("updated-tail")
    );
    fs::write(root.join("empty"), "").unwrap();
    let result = read(&root, &arguments(&[("path", "empty")])).unwrap();
    assert_eq!(result.get("content").unwrap().as_str(), Some(""));
    assert_eq!(result.get("total_lines"), Some(&Value::number(0)));
    assert_eq!(result.get("truncated"), Some(&Value::Bool(false)));
    assert!(result.get("next_offset").is_none());
    assert!(result.get("next_byte_offset").is_none());
    assert!(
        read(
            &root,
            &Value::object([
                ("path", Value::string("source")),
                ("offset", Value::number(0))
            ])
        )
        .is_err()
    );
    assert!(read(&root, &arguments(&[("path", ".")])).is_err());
}

#[test]
fn read_only_files_are_preserved_without_leaving_temporary_files() {
    let directory = Directory::new();
    let root = fs::canonicalize(directory.path()).unwrap();
    let path = root.join("source");
    fs::write(&path, "unchanged").unwrap();
    let original_permissions = fs::metadata(&path).unwrap().permissions();
    let mut read_only = original_permissions.clone();
    read_only.set_readonly(true);
    fs::set_permissions(&path, read_only).unwrap();
    let result = write(
        &root,
        &arguments(&[("path", "source"), ("content", "changed")]),
    );
    fs::set_permissions(&path, original_permissions).unwrap();
    assert!(
        result
            .unwrap()
            .get("error")
            .and_then(Value::as_str)
            .is_some_and(|error| error.contains("read-only"))
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), "unchanged");
    assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
}

#[cfg(unix)]
#[test]
fn symbolic_links_cannot_escape_the_file_tool_root() {
    use std::os::unix::fs::symlink;
    let directory = Directory::new();
    let workspace = directory.path().join("workspace");
    fs::create_dir(&workspace).unwrap();
    fs::write(directory.path().join("outside.txt"), "untouched").unwrap();
    symlink(directory.path().join("outside.txt"), workspace.join("link")).unwrap();
    let root = fs::canonicalize(workspace).unwrap();
    assert!(read(&root, &arguments(&[("path", "link")])).is_err());
    assert!(
        write(
            &root,
            &arguments(&[("path", "link"), ("content", "changed")])
        )
        .is_err()
    );
}

#[test]
fn split_numbered_lines_resume_by_line_relative_byte_offset() {
    let source = format!("first\r\n{}\nend", "🦀".repeat(17_000));
    let read = |args| {
        read_text_page(&source, &args, &Cancellation::default(), &Redactor::empty()).unwrap()
    };
    let page = read(Value::object([("offset", Value::number(2))]));
    assert_eq!(page.get("partial_line"), Some(&Value::Bool(true)));
    assert_eq!(page.get("truncated"), Some(&Value::Bool(true)));
    assert_eq!(page.get("next_offset"), Some(&Value::number(2)));
    assert!(page.get("total_lines").is_none());
    assert!(page.get("output_limit_bytes").is_none());
    let preview = page
        .get("content")
        .unwrap()
        .as_str()
        .unwrap()
        .strip_prefix("2: ")
        .unwrap();
    let next = page.get("next_byte_offset").unwrap();
    assert_eq!(next.as_usize(), Some(preview.len()));
    let rest = read(Value::object([
        ("offset", Value::number(2)),
        ("byte_offset", next.clone()),
    ]));
    assert_eq!(rest.get("truncated"), Some(&Value::Bool(false)));
    assert_eq!(rest.get("total_lines"), Some(&Value::number(3)));
    for key in ["partial_line", "next_offset", "next_byte_offset"] {
        assert!(rest.get(key).is_none(), "unexpected {key}");
    }
    let tail = rest.get("content").unwrap().as_str().unwrap();
    let (line2_rest, line3) = tail.split_once('\n').unwrap();
    assert_eq!(
        format!(
            "first\r\n{}{}\n{}",
            preview,
            line2_rest.strip_prefix("2: ").unwrap(),
            line3.strip_prefix("3: ").unwrap()
        ),
        source
    );
}

#[test]
fn large_writes_compare_content_even_when_no_diff_is_captured() {
    let directory = Directory::new();
    let root = fs::canonicalize(directory.path()).unwrap();
    let mut text = "x".repeat(MAX_DIFF_BYTES + 1);
    fs::write(root.join("large.txt"), &text).unwrap();
    let save = |text: &str| {
        write(
            &root,
            &arguments(&[("path", "large.txt"), ("content", text)]),
        )
        .unwrap()
    };
    assert_eq!(save(&text).get("status"), Some(&Value::string("unchanged")));
    assert_eq!(save(&text).get("bytes"), Some(&Value::number(text.len())));
    text.pop();
    text.push('y');
    let replaced = save(&text);
    assert_eq!(replaced.get("status"), Some(&Value::string("replaced")));
    assert_eq!(replaced.get("bytes"), Some(&Value::number(text.len())));
    assert_eq!(fs::read_to_string(root.join("large.txt")).unwrap(), text);
}

#[test]
fn writing_identical_content_skips_disk_replacement_and_reports_unchanged() {
    let directory = Directory::new();
    let root = fs::canonicalize(directory.path()).unwrap();
    let first = write(
        &root,
        &arguments(&[("path", "same.txt"), ("content", "unchanged\n")]),
    )
    .unwrap();
    assert_eq!(first.get("status"), Some(&Value::string("created")));
    assert_eq!(first.get("bytes"), Some(&Value::number(10)));
    let second = write(
        &root,
        &arguments(&[("path", "same.txt"), ("content", "unchanged\n")]),
    )
    .unwrap();
    assert_eq!(second.get("status"), Some(&Value::string("unchanged")));
    assert_eq!(second.get("bytes"), Some(&Value::number(10)));
    assert_eq!(
        fs::read_to_string(root.join("same.txt")).unwrap(),
        "unchanged\n"
    );
}

#[cfg(unix)]
#[test]
fn writing_a_broken_symlink_reports_a_clear_symlink_error() {
    use std::os::unix::fs::symlink;
    let directory = Directory::new();
    let root = fs::canonicalize(directory.path()).unwrap();
    symlink(root.join("missing.txt"), root.join("dangling.txt")).unwrap();
    let error = write(
        &root,
        &arguments(&[("path", "dangling.txt"), ("content", "hello")]),
    )
    .unwrap_err();
    assert!(error.contains("broken symlink"), "{error}");
}
