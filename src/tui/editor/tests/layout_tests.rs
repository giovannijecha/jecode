//! Layout and caret boundaries for attachment chips and literal reference text.
use super::*;

#[test]
fn reference_text_stays_literal_in_the_prompt_and_layout() {
    let source = "Review $debugging @AGENTS.md ";
    let editor = draft(source);
    assert_eq!(editor.layout(80).rows[0].text, source);
    assert!(shown(&editor, 80).is_empty());
    assert_eq!(editor.prompt(), source);
}

#[test]
fn long_attachment_labels_shorten_on_screen_only() {
    let mut editor = draft("See ");
    let file = Attachment {
        name: "a very long file 日本.md".into(),
        media: "text/plain".into(),
        width: None,
        height: None,
        ..image()
    };
    editor.attach(file.clone());
    for width in [8, 12, 80] {
        let layout = editor.layout(width);
        assert!(
            layout
                .rows
                .iter()
                .all(|row| text::cells(&row.text) <= width)
        );
        let chips = shown(&editor, width);
        assert_eq!(chips.len(), 1);
        if width < 80 {
            assert!(chips[0].contains('…'));
        } else {
            assert_eq!(chips[0], file.chip());
        }
        assert_eq!(editor.prompt().attachments, std::slice::from_ref(&file));
        assert_eq!(editor.prompt().text, format!("See {MARKER}"));
    }
}

#[test]
fn vertical_movement_lands_on_the_nearer_end_of_a_chip() {
    let mut editor = draft("See ");
    editor.attach(image());
    let end = editor.cursor;
    editor.insert("\nabcdefghijklmno");
    assert!(editor.vertical(true, 80));
    assert_eq!(editor.cursor, end);
    let mut near_start = draft("See ");
    near_start.attach(image());
    near_start.insert("\nabcdef");
    assert!(near_start.vertical(true, 80));
    assert_eq!(near_start.cursor, "See ".len());
}

#[test]
fn cached_layout_matches_a_fresh_one_while_typing_and_deleting_references() {
    let source = "See @\"docs/my long file.md\" now\nand $skill-name, @src/tui/editor/layout.rs!";
    for width in [12, 20] {
        let mut editor = Editor::default();
        for character in source.chars() {
            editor.compose(&character.to_string(), true);
            assert_fresh_layout(&editor, width);
        }
        while !editor.text.is_empty() {
            editor.key(key(8, 0));
            assert_fresh_layout(&editor, width);
        }
    }
}

#[test]
fn cached_layout_follows_insertions_around_quoted_references() {
    for source in [
        r#"See @"docs/my file.md" then more words"#,
        r#"See @"docs/a\"b.md" and @"docs/second file.md" end"#,
        "See @\"docs/日本 file.md\"\nthen $review, @src/main.rs!",
        r#"See @"first.md" then @"an unfinished path"#,
    ] {
        for width in [4, 12, 20] {
            let original = draft(source);
            for cursor in source
                .char_indices()
                .map(|(byte, _)| byte)
                .chain([source.len()])
            {
                for fragment in ["x", " ", "\"", "\\", "\n"] {
                    for typed in [true, false] {
                        let mut editor = original.clone();
                        drop(editor.layout(width));
                        editor.cursor = cursor;
                        editor.compose(fragment, typed);
                        assert_fresh_layout(&editor, width);
                    }
                }
            }
        }
    }
}
