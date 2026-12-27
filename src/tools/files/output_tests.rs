use crate::{
    json::Value,
    redact::Redactor,
    test_support::Directory,
    tools::{OUTPUT_LIMIT, Tools},
};
use std::fs;

fn utf16(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

fn fixture(root: &Directory, stdout: &[u8], stderr: &[u8]) -> (Tools, String, String) {
    let mut tools = Tools::new(root.path()).unwrap();
    tools.configure_output(root.path().join("logs"), Redactor::empty());
    let mut logs = tools.outputs().create().unwrap();
    logs.stdout.write(stdout).unwrap();
    logs.stdout.finish().unwrap();
    logs.stderr.write(stderr).unwrap();
    logs.stderr.finish().unwrap();
    (tools, logs.stdout_ref, logs.stderr_ref)
}

fn read(tools: &Tools, path: &str, encoding: &str, options: &str) -> Value {
    tools.execute(
        "read",
        &format!(r#"{{"path":"{path}","encoding":"{encoding}"{options}}}"#),
    )
}

#[test]
fn command_previews_point_to_recoverable_streams() {
    let root = Directory::new();
    let tools = Tools::new(root.path()).unwrap();
    fs::write(root.path().join("out"), utf16("già\n")).unwrap();
    fs::write(root.path().join("err"), b"pi\xf9\n").unwrap();
    let command = tools.execute("bash", r#"{"command":"cat out; cat err >&2"}"#);
    assert_eq!(
        command.get("exit_code"),
        Some(&Value::number(0)),
        "{command:?}"
    );
    assert!(command.get("encoding_hint").is_some());
    for (stream, encoding, expected) in [
        ("stdout_file", "utf-16le", "1: già\n"),
        ("stderr_file", "windows-1252", "1: più\n"),
    ] {
        let path = command.get(stream).unwrap().as_str().unwrap();
        let result = read(&tools, path, encoding, "");
        assert_eq!(
            result.get("content"),
            Some(&Value::string(expected)),
            "{result:?}"
        );
    }
}

#[test]
fn windows_output_pages_use_saved_stream_coordinates() {
    let root = Directory::new();
    let stdout = utf16("caffè\r\npiù\n");
    let stderr = b"perch\xe9\r\n\x80\n";
    let (tools, out, err) = fixture(&root, &stdout, stderr);
    for (path, encoding, first, second, next) in [
        (&out, "utf-16le", "1: caffè\r\n", "più\n", 14),
        (&err, "windows-1252", "1: perché\r\n", "€\n", 8),
    ] {
        let page = read(&tools, path, encoding, r#", "limit":1"#);
        assert_eq!(page.get("content"), Some(&Value::string(first)), "{page:?}");
        assert_eq!(page.get("bytes_returned"), Some(&Value::number(next)));
        assert_eq!(page.get("next_byte_offset"), Some(&Value::number(next)));
        assert_eq!(page.get("next_offset"), Some(&Value::number(2)));
        assert!(page.get("partial_line").is_none());
        assert!(page.get("total_lines").is_none());
        let line = read(&tools, path, encoding, r#", "offset":2"#);
        assert_eq!(
            line.get("content"),
            Some(&Value::string(format!("2: {second}")))
        );
        assert_eq!(line.get("byte_offset"), Some(&Value::number(next)));
        assert_eq!(line.get("total_lines"), Some(&Value::number(2)));
        let bytes = read(
            &tools,
            path,
            encoding,
            &format!(r#", "byte_offset":{next}, "offset":9"#),
        );
        assert_eq!(bytes.get("content"), Some(&Value::string(second)));
        assert_eq!(bytes.get("offset"), Some(&Value::Null));
        assert_eq!(bytes.get("truncated"), Some(&Value::Bool(false)));
        assert!(bytes.get("next_byte_offset").is_none());
        assert!(bytes.get("next_offset").is_none());
        assert!(bytes.get("total_lines").is_none());
    }
    assert_eq!(
        fs::read(tools.outputs().resolve(&out).unwrap()).unwrap(),
        stdout
    );
    assert_eq!(
        fs::read(tools.outputs().resolve(&err).unwrap()).unwrap(),
        stderr
    );
}

#[test]
fn saved_utf16_pages_mask_across_the_raw_window_with_surrogate_and_bom_offsets() {
    let root = Directory::new();
    let secret = "fixture-🦀-saved-output-token";
    let prefix = "a".repeat(OUTPUT_LIMIT / 2 - 1 - "fixture-🦀-".encode_utf16().count());
    let raw = utf16(&format!("\u{feff}{prefix}{secret} normal neighbor\r\n"));
    let (tools, path, _) = fixture(&root, &raw, &[]);
    // Simulate an existing stream written before this credential was registered.
    tools.outputs().redactor().add_secret(secret.into());
    let first = read(&tools, &path, "utf-16le", "");
    assert_eq!(
        first.get("next_byte_offset"),
        Some(&Value::number(OUTPUT_LIMIT))
    );
    assert_eq!(
        first.get("bytes_returned"),
        Some(&Value::number(OUTPUT_LIMIT))
    );
    assert_eq!(first.get("next_offset"), Some(&Value::number(1)));
    assert_eq!(first.get("partial_line"), Some(&Value::Bool(true)));
    assert_eq!(
        first
            .get("content")
            .unwrap()
            .as_str()
            .unwrap()
            .strip_prefix(&format!("1: {prefix}")),
        Some("[redacted]")
    );
    let second = read(
        &tools,
        &path,
        "utf-16le",
        &format!(r#", "byte_offset":{OUTPUT_LIMIT}"#),
    );
    assert_eq!(
        second.get("content").and_then(Value::as_str),
        Some(" normal neighbor\r\n")
    );
    assert_eq!(
        second.get("bytes_returned"),
        Some(&Value::number(raw.len() - OUTPUT_LIMIT))
    );
    assert_eq!(second.get("truncated"), Some(&Value::Bool(false)));
    assert_eq!(
        fs::read(tools.outputs().resolve(&path).unwrap()).unwrap(),
        raw
    );
}

#[test]
fn byte_pages_ignore_even_the_largest_valid_line_offset() {
    let root = Directory::new();
    let (tools, path, _) = fixture(&root, b"a\nb\n", &[]);
    let page = read(
        &tools,
        &path,
        "utf-8",
        &format!(r#", "byte_offset":0, "offset":{}, "limit":1"#, usize::MAX),
    );
    assert_eq!(page.get("content"), Some(&Value::string("a\n")));
    assert_eq!(page.get("offset"), Some(&Value::Null));
    assert_eq!(page.get("next_byte_offset"), Some(&Value::number(2)));
    assert!(page.get("next_offset").is_none());
}

#[test]
fn utf16_bom_alone_counts_as_bytes_but_not_a_line() {
    let root = Directory::new();
    let (tools, path, _) = fixture(&root, &utf16("\u{feff}"), &[]);
    let page = read(&tools, &path, "utf-16le", "");
    assert_eq!(page.get("bytes_returned"), Some(&Value::number(2)));
    assert_eq!(page.get("total_lines"), Some(&Value::number(0)));
    let past = read(&tools, &path, "utf-16le", r#", "offset":2"#);
    assert!(past.get("error").is_some(), "{past:?}");
}

#[test]
fn utf16_line_seeks_ignore_unaligned_line_feeds_and_count_the_bom() {
    let root = Directory::new();
    let (tools, path, _) = fixture(&root, &utf16("\u{feff}Ċ\u{0a20}🙂\nè"), &[]);
    let first = read(&tools, &path, "utf-16le", r#", "limit":1"#);
    assert_eq!(
        first.get("content"),
        Some(&Value::string("1: Ċ\u{0a20}🙂\n"))
    );
    assert_eq!(first.get("next_byte_offset"), Some(&Value::number(12)));
    let second = read(&tools, &path, "utf-16le", r#", "offset":2"#);
    assert_eq!(second.get("content"), Some(&Value::string("2: è")));
    assert_eq!(second.get("byte_offset"), Some(&Value::number(12)));
    for pos in [1, 8, 16] {
        let page = read(
            &tools,
            &path,
            "utf-16le",
            &format!(r#", "byte_offset":{pos}"#),
        );
        assert!(
            page.get("error")
                .unwrap()
                .as_str()
                .unwrap()
                .contains("byte_offset")
        );
    }
}

#[test]
fn encoding_is_explicit_and_limited_to_saved_output() {
    let root = Directory::new();
    let plain = "è\r\n🙂";
    let (tools, stdout, stderr) = fixture(&root, plain.as_bytes(), b"\x93pi\xf9\x94");
    let default = |path: &str| tools.execute("read", &format!(r#"{{"path":"{path}"}}"#));
    assert_eq!(default(&stdout), read(&tools, &stdout, "utf-8", ""));
    assert!(default(&stderr).get("error").is_some());
    assert_eq!(
        read(&tools, &stderr, "windows-1252", "").get("content"),
        Some(&Value::string("1: “più”"))
    );
    assert!(read(&tools, &stdout, "guess", "").get("error").is_some());
    fs::write(root.path().join("project.txt"), b"caf\xe9").unwrap();
    assert!(default("project.txt").get("error").is_some());
    let rejected = read(&tools, "project.txt", "windows-1252", "");
    assert!(
        rejected
            .get("error")
            .unwrap()
            .as_str()
            .unwrap()
            .contains("output:")
    );
}

#[test]
fn malformed_or_binary_windows_pages_are_not_repaired() {
    for (encoding, bytes, message) in [
        ("utf-16le", &b"a\0b"[..], "UTF-16LE"),
        ("utf-16le", b"\x00\xd8", "UTF-16LE"),
        ("utf-16le", b"\x00\x00", "binary"),
        ("windows-1252", b"\x81", "Windows-1252"),
        ("windows-1252", b"\x01\x02\x03", "binary"),
        ("windows-1252", b"a\x00", "binary"),
    ] {
        let root = Directory::new();
        let (tools, path, _) = fixture(&root, bytes, &[]);
        let result = read(&tools, &path, encoding, "");
        assert!(
            result
                .get("error")
                .and_then(Value::as_str)
                .is_some_and(|s| s.contains(message)),
            "{result:?}"
        );
    }
}

#[test]
fn long_output_resumes_without_splitting_or_replaying_characters() {
    let root = Directory::new();
    let prefix = "a".repeat(OUTPUT_LIMIT / 2 - 2);
    let out = utf16(&format!("\u{feff}{prefix}🙂ò"));
    let err = vec![0x80; OUTPUT_LIMIT / 3 + 5];
    let (tools, stdout, stderr) = fixture(&root, &out, &err);
    for (path, encoding, text, count) in [
        (stdout, "utf-16le", format!("{prefix}🙂ò"), out.len()),
        (stderr, "windows-1252", "€".repeat(err.len()), err.len()),
    ] {
        let first = read(&tools, &path, encoding, "");
        assert_eq!(first.get("partial_line"), Some(&Value::Bool(true)));
        let start = first.get("content").unwrap().as_str().unwrap();
        assert!(start.len() <= OUTPUT_LIMIT);
        let next = first.get("next_byte_offset").unwrap().as_usize().unwrap();
        let last = read(
            &tools,
            &path,
            encoding,
            &format!(r#", "byte_offset":{next}"#),
        );
        let end = last.get("content").unwrap().as_str().unwrap();
        assert_eq!(format!("{start}{end}"), format!("1: {text}"));
        assert_eq!(
            next + last.get("bytes_returned").unwrap().as_usize().unwrap(),
            count
        );
    }
}

#[test]
fn utf16_line_seek_reports_a_truncated_final_code_unit() {
    let root = Directory::new();
    let (tools, path, _) = fixture(&root, b"a\0\n", &[]);
    let page = read(&tools, &path, "utf-16le", r#", "offset":2"#);
    assert_eq!(
        page.get("error"),
        Some(&Value::string(
            "Incomplete UTF-16LE code unit in saved output"
        )),
        "{page:?}"
    );
}
