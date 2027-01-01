use super::*;

mod attachment_tests;
mod layout_tests;
mod paste_tests;

fn image() -> Attachment {
    Attachment {
        id: "fixture".into(),
        name: "test.png".into(),
        media: "image/png".into(),
        size: 12,
        width: Some(1),
        height: Some(1),
        pages: None,
    }
}

fn draft(text: &str) -> Editor {
    let mut editor = Editor::default();
    assert!(editor.compose(text, false));
    editor
}

fn shown(editor: &Editor, width: usize) -> Vec<String> {
    editor
        .layout(width)
        .rows
        .iter()
        .flat_map(|row| {
            row.labels
                .iter()
                .map(|range| row.text[range.clone()].to_owned())
        })
        .collect()
}

fn key(code: u16, modifiers: u8) -> Key {
    Key {
        code,
        modifiers,
        character: 0,
    }
}

#[test]
fn unicode_edits_and_word_controls_preserve_character_boundaries() {
    let mut editor = Editor::default();
    editor.insert("città\r\n🙂 word");
    editor.key(key(8, 4));
    assert_eq!(editor.text, "città\n🙂 ");
    editor.key(key(37, 4));
    assert_eq!(editor.cursor, "città\n".len());
    editor.key(key(46, 0));
    assert_eq!(editor.text, "città\n ");
    editor.key(key(65, 4));
    editor.key(key(74, 4));
    assert_eq!(editor.text, "città\n\n ");
    editor.key(key(36, 4));
    editor.insert("è ");
    assert_eq!(editor.take(), "è città\n\n ");
}

#[test]
fn visual_movement_uses_cells_and_remembers_the_column_on_short_lines() {
    let mut editor = Editor::default();
    editor.insert("abcdef\n界x\nabcdef");
    assert!(editor.vertical(true, 8));
    assert!(editor.vertical(true, 8));
    assert_eq!(&editor.text[editor.cursor..], "\n界x\nabcdef");
    assert!(editor.vertical(false, 8));
    assert!(editor.vertical(false, 8));
    assert_eq!(editor.cursor, editor.text.len());
    let layout = Layout::new("abcd界z", 4, 4, &[]);
    assert_eq!(layout.cursor, (1, 0));
    assert_eq!(layout.rows[1].text, "界z");
}

#[test]
fn vertical_movement_reaches_short_word_wrapped_rows() {
    let mut editor = Editor::default();
    editor.insert("hello worldwide");
    assert!(editor.vertical(true, 10));
    assert_eq!(editor.layout(10).cursor, (0, 5));
    assert!(editor.vertical(false, 10));
    assert_eq!(editor.cursor, editor.text.len());
}

#[test]
fn oversized_paste_is_rejected_and_recovery_never_truncates() {
    let mut editor = Editor::default();
    editor.insert("original");
    assert!(!editor.insert(&"x".repeat(LIMIT)));
    assert_eq!(editor.text, "original");
    editor.replace("x".repeat(LIMIT + 1));
    assert_eq!(editor.text.len(), LIMIT + 1);
    assert!(!editor.insert("y"));
    editor.key(key(8, 0));
    editor.key(key(8, 0));
    assert!(editor.insert("y"));
}

#[test]
fn search_viewport_keeps_the_insertion_cell_visible_with_wide_characters() {
    let mut editor = Editor::default();
    editor.insert("abc界界z");
    let (visible, cursor) = editor.viewport(5);
    assert_eq!(visible, "界z");
    assert_eq!(cursor, 3);
    editor.cursor = "abc界".len();
    let (visible, cursor) = editor.viewport(5);
    assert_eq!(visible, "bc界");
    assert_eq!(cursor, 4);
}

#[test]
fn joined_emoji_uses_one_layout_position_and_edits_as_a_whole_glyph() {
    let joined = "\u{1f469}\u{1f3fd}\u{200d}\u{1f4bb}";
    let source = format!("A{joined}B");
    let mut editor = Editor::default();
    editor.insert(&source);
    let layout = editor.layout(4);
    assert_eq!(layout.rows[0].text, source);
    assert_eq!(layout.rows[0].positions.len(), 4);
    assert_eq!(layout.byte_at(0, 2), 1);
    assert_eq!(layout.byte_at(0, 3), 1 + joined.len());
    editor.key(key(37, 0));
    editor.key(key(8, 0));
    assert_eq!(editor.text, "AB");
    assert_eq!(editor.cursor, 1);
    assert_eq!(editor.viewport(4), ("AB".into(), 1));
}

#[test]
fn local_navigation_keeps_sequences_whole_near_the_end_of_a_large_draft() {
    let mut editor = Editor::default();
    editor.insert(&"a".repeat(LIMIT - 128));
    let prefix = editor.cursor;
    editor.insert("e\u{301}\u{1f1ee}\u{1f1f9}\u{1f469}\u{1f3fd}\u{200d}\u{1f4bb}z");
    editor.key(key(37, 0));
    assert_eq!(editor.text[editor.cursor..].chars().next(), Some('z'));
    editor.key(key(37, 0));
    assert_eq!(
        &editor.text[editor.cursor..],
        "\u{1f469}\u{1f3fd}\u{200d}\u{1f4bb}z"
    );
    editor.key(key(37, 0));
    assert_eq!(
        &editor.text[editor.cursor..],
        "\u{1f1ee}\u{1f1f9}\u{1f469}\u{1f3fd}\u{200d}\u{1f4bb}z"
    );
    editor.key(key(37, 0));
    assert_eq!(editor.cursor, prefix);
    editor.key(key(39, 0));
    assert_eq!(
        &editor.text[editor.cursor..],
        "\u{1f1ee}\u{1f1f9}\u{1f469}\u{1f3fd}\u{200d}\u{1f4bb}z"
    );

    editor.cursor = prefix;
    for _ in 0..2048 {
        editor.key(key(37, 0));
    }
    assert_eq!(editor.cursor, prefix - 2048);
    for _ in 0..2048 {
        editor.key(key(39, 0));
    }
    assert_eq!(editor.cursor, prefix);
}

fn assert_fresh_layout(editor: &Editor, width: usize) {
    let labels = editor
        .attachments
        .iter()
        .map(|attachment| attachment.chip())
        .collect::<Vec<_>>();
    let expected = Layout::new(&editor.text, editor.cursor, width, &labels);
    let actual = editor.layout(width);
    assert_eq!(actual.cursor, expected.cursor);
    assert_eq!(actual.rows.len(), expected.rows.len());
    for (actual, expected) in actual.rows.iter().zip(&expected.rows) {
        assert_eq!(actual.text, expected.text);
        assert_eq!(actual.positions, expected.positions);
        assert_eq!(actual.labels, expected.labels);
    }
}

#[test]
fn cached_layout_preserves_wrapping_after_edits_and_joined_glyphs() {
    let mut editor = Editor::default();
    for width in [4, 5, 12, 31] {
        editor.replace(String::new());
        for fragment in [
            "abcd",
            "e",
            "\u{301}",
            "\u{1f469}",
            "\u{200d}",
            "\u{1f4bb}",
            "\n",
            "\u{1f1ee}",
            "\u{1f1f9}",
            "\t",
            "tail",
        ] {
            editor.insert(fragment);
            assert_fresh_layout(&editor, width);
        }
        for _ in 0..8 {
            editor.key(key(37, 0));
            editor.key(key(8, 0));
            assert_fresh_layout(&editor, width);
        }
        editor.cursor = 0;
        editor.insert("start\n");
        assert_fresh_layout(&editor, width);
        editor.key(key(46, 4));
        assert_fresh_layout(&editor, width);
        editor.key(key(35, 4));
        assert_fresh_layout(&editor, width);
    }
}

#[test]
fn cached_layout_tracks_attachment_labels_public_text_changes_and_cursor_moves() {
    let mut editor = Editor::default();
    editor.insert("prefix ");
    editor.attach(Attachment {
        id: "fixture".into(),
        name: "old.txt".into(),
        media: "text/plain".into(),
        size: 0,
        width: None,
        height: None,
        pages: None,
    });
    editor.insert(" tail");
    assert_fresh_layout(&editor, 15);
    editor.attachments[0].name = "renamed.txt".into();
    assert_fresh_layout(&editor, 15);
    editor.text.insert_str(0, "\x1b\t\r\n");
    editor.cursor = editor.text.len();
    assert_fresh_layout(&editor, 15);
    for cursor in editor
        .text
        .char_indices()
        .map(|(byte, _)| byte)
        .collect::<Vec<_>>()
    {
        editor.cursor = cursor;
        assert_fresh_layout(&editor, 15);
    }
    let clone = editor.clone();
    assert_eq!(clone, editor);
    assert_fresh_layout(&clone, 15);
}

#[test]
fn composer_word_wraps_and_pulls_shortened_words_back_across_incremental_edits() {
    let mut editor = Editor::default();
    editor.insert("hello worldwide");
    let layout = editor.layout(10);
    assert_eq!(
        layout
            .rows
            .iter()
            .map(|row| row.text.as_str())
            .collect::<Vec<_>>(),
        ["hello ", "worldwide"]
    );
    assert_fresh_layout(&editor, 10);
    // Deleting "wide" pulls "world" back up onto the first row when width allows.
    let mut editor = Editor::default();
    editor.insert("hello worldwide");
    assert_eq!(editor.layout(11).rows.len(), 2);
    for _ in 0..4 {
        editor.key(key(8, 0));
        assert_fresh_layout(&editor, 11);
    }
    let layout = editor.layout(11);
    assert_eq!(layout.rows[0].text, "hello world");
    // An unbroken word longer than the width falls back cleanly without empty leading rows.
    let long = Layout::new("abcdefghij", 10, 6, &[]);
    assert_eq!(long.rows[0].text, "abcdef");
    assert_eq!(long.rows[1].text, "ghij");
}

#[test]
fn word_motions_keep_multi_codepoint_glyphs_atomic() {
    let mut editor = Editor::default();
    editor.insert("cafe\u{301} 葛\u{e0100}");
    editor.key(key(37, 4)); // Ctrl+Left
    assert_eq!(editor.cursor, "cafe\u{301} ".len());
    editor.key(key(37, 4)); // Ctrl+Left
    assert_eq!(editor.cursor, 0);
    editor.key(key(39, 4)); // Ctrl+Right
    assert_eq!(editor.cursor, "cafe\u{301}".len());
    editor.key(key(39, 4)); // Ctrl+Right
    assert_eq!(editor.cursor, editor.text.len());
    editor.key(key(8, 4)); // Ctrl+Backspace
    assert_eq!(editor.text, "cafe\u{301} ");
}
