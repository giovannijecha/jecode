use super::*;

use crate::tui::theme::BAD;

#[test]
fn diff_fences_color_only_the_marker_and_preserve_unicode() {
    let rows = render("```diff\n- Â©\n+ ©\n```", 40);
    assert_eq!(
        rows.iter().map(Line::plain).collect::<Vec<_>>(),
        [" diff", " - Â©", " + ©", ""]
    );
    assert!(rows.iter().all(|row| row.background == Some(CODE_SURFACE)));
    for (row, sign, style) in [(&rows[1], "-", BAD), (&rows[2], "+", GOOD)] {
        assert!(
            row.spans
                .iter()
                .any(|span| span.text == sign && span.style == style)
        );
        assert!(
            row.spans
                .iter()
                .filter(|span| span.text != sign)
                .all(|span| span.style == CODE_TEXT)
        );
    }
}

#[test]
fn diff_markers_are_scoped_to_source_line_starts_in_diff_fences() {
    let rows = render(
        "~~~DiFf extra\n--- a/file\n+++ b/file\n + context\n+123456789-6789\n~~~",
        12,
    );
    let markers: Vec<_> = rows
        .iter()
        .flat_map(|row| &row.spans)
        .filter(|span| matches!(span.style, GOOD | BAD))
        .map(|span| span.text.as_str())
        .collect();
    assert_eq!(markers, ["+"]);
    let plain = Line::new("- text", CODE_TEXT).on(CODE_SURFACE);
    assert_eq!(Highlighter::new("text").line("- text"), plain);
    assert_eq!(Highlighter::for_path("file.diff").line("- text"), plain);
}

#[test]
fn diff_headers_stay_neutral_only_outside_hunks() {
    let rows = render(
        "```patch\ndiff --git a/q.sql b/q.sql\n--- a/q.sql\n+++ b/q.sql\n@@ -1 +1 @@\n--- old note\n+++ new note\ndiff --git a/r b/r\n--- a/r\n+++ b/r\n```",
        40,
    );
    let markers: Vec<_> = rows
        .iter()
        .flat_map(|row| &row.spans)
        .filter(|span| matches!(span.style, GOOD | BAD))
        .map(|span| (span.text.as_str(), span.style))
        .collect();
    assert_eq!(markers, [("-", BAD), ("+", GOOD)]);
}

#[test]
fn consecutive_unified_diffs_keep_the_next_file_headers_neutral() {
    let rows = render(
        "```diff\n--- a/q.sql\n+++ b/q.sql\n@@ -1,2 +1,2 @@ query\n context\n--- old note\n\\ No newline at end of file\n+++ new note\n--- a/r\n+++ b/r\n@@ -0,0 +1 @@\n+++ inserted\n--- a/s\n+++ b/s\n```",
        40,
    );
    let changes: Vec<_> = rows
        .iter()
        .filter(|row| {
            row.spans
                .iter()
                .any(|span| matches!(span.style, GOOD | BAD))
        })
        .map(Line::plain)
        .collect();
    assert_eq!(changes, [" --- old note", " +++ new note", " +++ inserted"]);
}

#[test]
fn code_cards_wrap_at_tokens_under_the_indentation_without_a_row_cap() {
    let source = "```js\n    const targets = document.querySelectorAll('.intro > p, .stats > div, .contact-form, footer');\n```";
    let rows: Vec<_> = render(source, 40).iter().map(Line::plain).collect();
    assert_eq!(
        rows,
        [
            " js",
            "     const targets =",
            "       document.querySelectorAll(",
            "       '.intro > p, .stats > div,",
            "       .contact-form, footer');",
            ""
        ]
    );
    // Markup breaks before a tag rather than after `<b>`.
    let rows: Vec<_> = render(
        "```html\n<li>Item number one<b>bold words</b></li>\n```",
        26,
    )
    .iter()
    .map(Line::plain)
    .collect();
    assert_eq!(
        rows[1..3],
        [" <li>Item number one", "   <b>bold words</b></li>"]
    );
}

#[test]
fn code_panels_pad_one_cell_on_the_code_surface() {
    let rows = render("```text\nabcdefghij\n```", 10);
    let plain: Vec<_> = rows.iter().map(Line::plain).collect();
    assert_eq!(plain, [" text", " abcdefgh", "   ij", ""]);
    assert!(rows.iter().all(|row| row.background == Some(CODE_SURFACE)));
}

#[test]
fn narrow_code_panels_keep_every_glyph_visible() {
    for (columns, expected) in [
        (2, vec!["ab", "界", " c"]),
        (3, vec!["ab", " 界", " c"]),
        (4, vec![" ab", " 界", "  c"]),
    ] {
        let rows = render("```\nab界c\n```", columns);
        let content: Vec<_> = rows[1..rows.len() - 1].iter().map(Line::plain).collect();
        assert_eq!(content, expected, "width {columns}");
        assert!(rows.iter().all(|row| text::cells(&row.plain()) <= columns));
        assert!(rows.iter().all(|row| row.background == Some(CODE_SURFACE)));
    }
}
