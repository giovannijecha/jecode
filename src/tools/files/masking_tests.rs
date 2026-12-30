use crate::{
    json::Value,
    test_support::Directory,
    tools::{OUTPUT_LIMIT, Tools},
};
use std::fs;

#[test]
fn read_masks_both_sides_of_a_raw_page_boundary() {
    let root = Directory::new();
    let tools = Tools::new(root.path()).unwrap();
    let secret = "fixture-left-🦀-right-boundary-token";
    tools.outputs().redactor().add_secret(secret.into());
    let left = "a".repeat(OUTPUT_LIMIT - "1: ".len() - "fixture-left".len());
    let source = format!("{left}{secret} normal neighbor\r\nnext line\n");
    let path = root.path().join("page.txt");
    fs::write(&path, &source).unwrap();

    let first = tools.execute("read", r#"{"path":"page.txt"}"#);
    let next = OUTPUT_LIMIT - "1: ".len();
    assert_eq!(first.get("next_byte_offset"), Some(&Value::number(next)));
    assert_eq!(first.get("bytes_returned"), Some(&Value::number(next)));
    assert_eq!(first.get("next_offset"), Some(&Value::number(1)));
    assert_eq!(first.get("partial_line"), Some(&Value::Bool(true)));
    let shown = first.get("content").unwrap().as_str().unwrap();
    assert_eq!(
        shown.strip_prefix(&format!("1: {left}")),
        Some("[redacted]")
    );

    let second = tools.execute(
        "read",
        &format!(r#"{{"path":"page.txt","offset":1,"byte_offset":{next}}}"#),
    );
    assert_eq!(
        second.get("content").and_then(Value::as_str),
        Some("1:  normal neighbor\r\n2: next line\n")
    );
    assert_eq!(second.get("byte_offset"), Some(&Value::number(next)));
    assert_eq!(
        second.get("bytes_returned"),
        Some(&Value::number(source.len() - next))
    );
    assert_eq!(second.get("truncated"), Some(&Value::Bool(false)));
    assert_eq!(fs::read_to_string(path).unwrap(), source);
}

#[test]
fn search_masks_both_preview_edges_without_moving_the_hit() {
    let root = Directory::new();
    let tools = Tools::new(root.path()).unwrap();
    let secret = "fixture-edge-LEFT-and-RIGHT-token";
    tools.outputs().redactor().add_secret(secret.into());
    // Preview is 1 KiB centered on the match midpoint (1000 + 3 = 1003):
    // window [491..1515].
    let mut line = format!("{}{secret} normal neighbor ", "x".repeat(479));
    line.push_str(&"x".repeat(1000 - line.len()));
    line.push_str("needle");
    line.push_str(&"x".repeat(1496 - line.len()));
    line.push_str(secret);
    line.push('\n');
    fs::write(root.path().join("preview.txt"), line).unwrap();
    let result = tools.execute(
        "search",
        r#"{"path":"preview.txt","query":"needle","context":0}"#,
    );
    let hits = crate::test_support::search_hits(&result);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].get("match_byte_offset"), Some(&Value::number(1000)));
    assert_eq!(hits[0].get("byte_offset"), Some(&Value::number(491)));
    assert_eq!(hits[0].get("text_truncated"), Some(&Value::Bool(true)));
    let text = hits[0].get("text").unwrap().as_str().unwrap();
    assert!(text.starts_with(" normal neighbor "), "{}", &text[..30]);
    assert!(text.ends_with("[redacted]"));
}

#[test]
fn rejected_edits_mask_head_and_tail_cuts_and_keep_original_coordinates() {
    let root = Directory::new();
    let tools = Tools::new(root.path()).unwrap();
    let secret = "fixture-context-boundary-token";
    tools.outputs().redactor().add_secret(secret.into());
    let path = root.path().join("context.txt");
    for limit in [4096, 8192] {
        let prefix = format!("normal head {}", "x".repeat(limit - 24));
        let tail = "y".repeat(4080);
        let middle = "x".repeat(if limit == 8192 {
            crate::file_change::MAX_DIFF_BYTES
        } else {
            64
        });
        let source = format!("{prefix}{secret}{middle}{secret}{tail} normal tail\n");
        fs::write(&path, &source).unwrap();
        let result = tools.execute(
            "edit",
            r#"{"path":"context.txt","edits":[{"old_text":"not found","new_text":"unused"}]}"#,
        );
        assert_eq!(
            result.get("current_bytes"),
            Some(&Value::number(source.len()))
        );
        assert_eq!(result.get("context_complete"), Some(&Value::Bool(false)));
        let head = result.get("current_content").unwrap().as_str().unwrap();
        assert_eq!(head.strip_prefix(&prefix), Some("[redacted]"));
        if limit == 4096 {
            assert_eq!(
                result.get("current_tail_byte_offset"),
                Some(&Value::number(source.len() - 4096))
            );
            let end = result.get("current_tail").unwrap().as_str().unwrap();
            assert_eq!(end.strip_prefix(&tail), Some(" normal tail\n"));
        }
        assert_eq!(fs::read_to_string(&path).unwrap(), source);
    }
}

#[test]
fn ambiguous_edit_windows_are_masked_in_the_staged_view() {
    let root = Directory::new();
    let tools = Tools::new(root.path()).unwrap();
    let secret = "fixture-staged-excerpt-boundary-token";
    tools.outputs().redactor().add_secret(secret.into());
    let path = root.path().join("staged.txt");
    // Leave the second anchor fully inside the first 256-byte raw excerpt.
    let between = "x".repeat(140);
    for padding in [0, crate::file_change::MAX_DIFF_BYTES] {
        let source = format!(
            "INSERT BEFORE\nanchor{between}next anchor{}",
            "x".repeat(padding + 256)
        );
        fs::write(&path, &source).unwrap();
        let left = "L".repeat(115);
        let staged = format!("{left}{secret} normal neighbor{}anchor", "x".repeat(71));
        let result = tools.execute(
            "edit",
            &Value::object([
                ("path", Value::string("staged.txt")),
                (
                    "edits",
                    Value::Array(vec![
                        Value::object([
                            ("old_text", Value::string("INSERT BEFORE\nanchor")),
                            ("new_text", Value::string(&staged)),
                        ]),
                        Value::object([
                            ("old_text", Value::string("anchor")),
                            ("new_text", Value::string("unused")),
                        ]),
                    ]),
                ),
            ])
            .encode(),
        );
        assert_eq!(
            result.get("match_context_source"),
            Some(&Value::string("staged"))
        );
        let windows = result.get("match_context").unwrap().as_array().unwrap();
        let first = &windows[0];
        let offset = staged.len() - "anchor".len();
        assert_eq!(
            windows[1].get("offset"),
            Some(&Value::number(staged.len() + between.len() + "next ".len()))
        );
        assert_eq!(first.get("offset"), Some(&Value::number(offset)));
        assert_eq!(
            first.get("excerpt_byte_offset"),
            Some(&Value::number(offset - 96))
        );
        let text = first.get("text").unwrap().as_str().unwrap();
        assert!(text.starts_with(" normal neighbor"), "{}", &text[..30]);
        assert!(text.contains("next anchor"));
        assert_eq!(fs::read_to_string(&path).unwrap(), source);
    }
}
