use super::*;

#[test]
fn large_paste_is_one_element_with_a_stable_label_and_the_original_payload() {
    let body = "β👩🏽‍💻 @README.md $review\r\n".repeat(48);
    let expected = body.replace("\r\n", "\n");
    let mut editor = draft("left右");
    editor.cursor = 4;
    assert!(editor.compose(&body, false));
    assert_eq!(shown(&editor, 80), [" Paste · 48 lines "]);
    assert_eq!(shown(&editor, 8).len(), 1);
    assert_eq!(editor.prompt(), format!("left{expected}右"));
    assert_eq!(editor.attachments.len(), 0);
    let saved = crate::tui::drafts::draft(&editor);
    assert_eq!(saved.text, editor.prompt().text);
    assert_eq!(saved.cursor, 4 + expected.len());
    let mut backward = editor.clone();
    press(&mut backward, BACKSPACE, 0);
    assert_eq!(backward.prompt(), "left右");
    press(&mut editor, LEFT, 0);
    assert_eq!(editor.cursor, 4);
    press(&mut editor, DELETE, 0);
    assert_eq!(editor, backward);
}

#[test]
fn word_edits_stop_between_adjacent_blocks_and_attachments() {
    let body = "日".repeat(1000);
    let mut editor = draft(&body);
    editor.attach(image());
    assert!(editor.compose(&body, false));
    press(&mut editor, LEFT, CTRL);
    assert_eq!(editor.cursor, MARKER.len_utf8() * 2);
    press(&mut editor, BACKSPACE, CTRL);
    assert!(editor.attachments.is_empty());
    assert_eq!(editor.prompt(), body.repeat(2));
    press(&mut editor, DELETE, CTRL);
    assert_eq!(editor.prompt(), body);
}

#[test]
fn an_appended_combining_mark_does_not_swallow_the_block_on_backspace() {
    let body = "X".repeat(1000);
    let mut editor = draft(&body);
    let block_end = editor.cursor;
    typed(&mut editor, "\u{301}");
    let layout = editor.layout(80, true);
    assert!(
        layout.rows[0]
            .positions
            .iter()
            .any(|&(byte, _)| byte == block_end)
    );
    press(&mut editor, BACKSPACE, 0);
    assert_eq!(editor.prompt(), body);
    assert_eq!(editor.cursor, block_end);
}

#[test]
fn visible_references_do_not_merge_with_the_hidden_edges_of_a_paste() {
    let body = "X".repeat(1000);
    let mut editor = draft(&body);
    assert!(editor.compose("@file", false));
    editor.cursor = 0;
    assert!(editor.compose("$review", false));
    assert_eq!(editor.prompt().text, format!("$review {body} @file"));
    press(&mut editor, DELETE, 0);
    assert_eq!(references(&editor.prompt().text), ["$review", "@file"]);
    assert_eq!(editor.cursor, "$review ".len());
}

#[test]
fn literal_sigil_pastes_beside_a_block_keep_their_exact_text() {
    let body = "X".repeat(1000);
    let mut editor = draft(&body);
    assert!(editor.compose("$5.00 @file", false));
    editor.cursor = 0;
    assert!(editor.compose("@", false));
    assert_eq!(editor.prompt().text, format!("@{body}$5.00 @file"));
}

#[test]
fn mixed_markers_keep_file_order_and_paste_text_after_replacement() {
    let first = "first\n".repeat(8);
    let second = "🦀".repeat(1000);
    let mut editor = draft(&first);
    editor.attach(image());
    editor.cursor = 0;
    editor.attach(image());
    assert!(editor.compose(&second, false));
    assert_eq!(
        shown(&editor, 80),
        [
            " Image ",
            " Paste · 1 line ",
            " Paste · 8 lines ",
            " Image "
        ]
    );
    assert_eq!(
        editor.prompt().text,
        format!("{MARKER}{second}{first}{MARKER}")
    );
    assert!(editor.splice(0, editor.cursor, "é"));
    assert_eq!(editor.prompt().text, format!("é{first}{MARKER}"));
    assert_eq!(editor.attachments, [image()]);
    assert_eq!(shown(&editor, 80), [" Paste · 8 lines ", " Image "]);
    let sent = editor.take();
    assert_eq!(sent.text, format!("é{first}{MARKER}"));
    assert_eq!(sent.attachments, [image()]);
    assert_eq!(editor, Editor::default());
}

#[test]
fn folded_payload_counts_towards_the_limit_and_ordinary_text_never_folds() {
    let mut editor = draft(&"x".repeat(LIMIT));
    assert!(!editor.compose("x", true));
    assert!(!editor.compose(&"x".repeat(1000), false));
    assert_eq!(editor.prompt().text.len(), LIMIT);
    assert!(editor.splice(0, editor.cursor, "ok"));
    assert_eq!(editor.prompt(), "ok");
    let text = "typed\n".repeat(12);
    assert!(editor.compose(&text, true));
    assert!(editor.compose("a\nb", false));
    assert!(shown(&editor, 80).is_empty());
    editor.replace("Paste · 48 lines".into());
    press(&mut editor, BACKSPACE, 0);
    assert_eq!(editor.prompt(), "Paste · 48 line");
}

#[test]
fn folding_preserves_reference_boundaries_and_never_conceals_commands() {
    let mut editor = draft("@README.md");
    let text = "suffix\n".repeat(10);
    assert!(editor.compose(&text, false));
    assert!(editor.folded());
    assert_eq!(editor.prompt().text, format!("@README.md {text}"));
    let mut prefixed = draft("x");
    assert!(prefixed.compose(&format!("/mode full{}", "\n".repeat(10)), false));
    assert!(!prefixed.folded());
}
