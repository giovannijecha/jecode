use super::*;
use crate::tui::theme::{BODY, DIM, INLINE_CODE};

fn spans(value: &str) -> Vec<(String, Style)> {
    render(value, BODY)
        .spans
        .into_iter()
        .map(|span| (span.text, span.style))
        .collect()
}

#[test]
fn common_emphasis_and_strike_combine_without_dropping_text() {
    assert_eq!(
        spans("A *soft* _quiet_ **loud** __firm__ ~~old~~ ***both***."),
        vec![
            ("A ".into(), BODY),
            ("soft".into(), BODY.italic()),
            (" ".into(), BODY),
            ("quiet".into(), BODY.italic()),
            (" ".into(), BODY),
            ("loud".into(), STRONG.bold()),
            (" ".into(), BODY),
            ("firm".into(), STRONG.bold()),
            (" ".into(), BODY),
            ("old".into(), DIM.strike()),
            (" ".into(), BODY),
            ("both".into(), STRONG.bold().italic()),
            (".".into(), BODY),
        ]
    );
    assert_eq!(
        spans("**bold _and italic_** / ~~gone *softly*~~"),
        vec![
            ("bold ".into(), STRONG.bold()),
            ("and italic".into(), STRONG.bold().italic()),
            (" / ".into(), BODY),
            ("gone ".into(), DIM.strike()),
            ("softly".into(), DIM.italic().strike()),
        ]
    );
}

#[test]
fn code_spans_override_markers_and_escapes_protect_punctuation() {
    assert_eq!(
        spans(
            "**bold \\*star\\* and \\\u{0060}tick\\\u{0060}** / \u{0060}*raw* \\_ \\[link](x)\u{0060}"
        ),
        vec![
            ("bold *star* and \u{0060}tick\u{0060}".into(), STRONG.bold()),
            (" / ".into(), BODY),
            ("*raw* \\_ \\[link](x)".into(), INLINE_CODE),
        ]
    );
    assert_eq!(render(r"\*x\* \_y\_ \~~z~~", BODY).plain(), "*x* _y_ ~~z~~");
}

#[test]
fn links_show_their_host_and_style_labels() {
    assert_eq!(
        spans("See [the *notes*](https://example.test/a_(b)) today."),
        vec![
            ("See ".into(), BODY),
            ("the ".into(), LINK),
            ("notes".into(), LINK.italic()),
            (" (example.test)".into(), LINK_DESTINATION),
            (" today.".into(), BODY),
        ]
    );
    for (destination, shown) in [
        ("https://user@docs.rs:443/crate?q=1#top", "docs.rs:443"),
        ("http://localhost:5173", "localhost:5173"),
        ("docs/SETUP.md", "docs/SETUP.md"),
        ("mailto:team@example.test", "mailto:team@example.test"),
    ] {
        assert_eq!(
            render(&format!("[link]({destination})"), BODY).plain(),
            format!("link ({shown})")
        );
    }
    assert_eq!(
        render("![logo](image.png) [broken]( ) [open](url", BODY).plain(),
        "![logo](image.png) [broken]( ) [open](url"
    );
}

#[test]
fn underscores_inside_words_and_literal_paths_stay_visible() {
    let source = "snake_case /tmp/a_b C:\\Users\\a_b file_name.rs a__b";
    assert_eq!(render(source, BODY).plain(), source);
    assert_eq!(render("_edge_ __clear__", BODY).plain(), "edge clear");
    assert_eq!(
        render("*unclosed ~~still", BODY).plain(),
        "*unclosed ~~still"
    );
    assert_eq!(
        render("literal **** and ** **", BODY).plain(),
        "literal **** and ** **"
    );
}

#[test]
fn deeply_nested_input_has_a_visible_literal_fallback() {
    let mut source = "center".to_string();
    for _ in 0..MAX_DEPTH + 2 {
        source = format!("[{source}](x)");
    }
    let result = render(&source, BODY).plain();
    assert!(result.contains("center"));
    assert!(result.contains("[center](x)"));
}
