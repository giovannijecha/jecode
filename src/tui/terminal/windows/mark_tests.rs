//! Rendered Markdown task lists, read back from the native console at 40 and
//! 80 columns in both palettes. One renderer paints every transition, so stale
//! marks or titles would remain.
use super::work_tests::paint;
use crate::tui::{line::Line, markdown, render::Renderer, theme};

/// Task lists switch states and shrink between frames.
fn tasks(renderer: &mut Renderer, size: (usize, usize), columns: usize) {
    let stages: [(&str, &[&str]); 3] = [
        (
            "- [ ] Pulire i file temporanei della build\n- [ ] Ambito della pulizia\n  - [ ] Cache",
            &["○ Pulire i file", "○ Ambito della", "  ○ Cache"],
        ),
        (
            "- [x] Pulire i file temporanei della build\n- [ ] Ambito della pulizia\n  - [X] Cache",
            &["◉ Pulire i file", "○ Ambito della", "  ◉ Cache"],
        ),
        ("- [x] Pulire\n- [x] Ambito", &["◉ Pulire", "◉ Ambito"]),
    ];
    for (source, expected) in stages {
        let rows = markdown::render(source, columns);
        let shown: Vec<String> = rows.iter().map(Line::plain).collect();
        for prefix in expected {
            assert!(
                shown.iter().any(|row| row.starts_with(prefix)),
                "{prefix}: {shown:#?}"
            );
        }
        // Wrapped words hang under the title, two cells past the mark.
        for (row, next) in shown.iter().zip(shown.iter().skip(1)) {
            if row.starts_with(['○', '◉']) && !next.trim_start().starts_with(['○', '◉']) {
                assert!(
                    next.starts_with("  ") && !next[2..].starts_with(' '),
                    "{next:?}"
                );
            }
        }
        assert!(!shown.iter().any(|row| row.contains(['☐', '☑'])));
        let output = paint(renderer, rows, size.0, size.1);
        // Unchanged rows keep their native cells and emit no VT. Check inks
        // for repainted marks; readback still checks the whole frame.
        for (mark, style) in [('○', theme::MUTED), ('◉', theme::GOOD)] {
            if output.contains(mark) {
                assert!(
                    output.contains(&format!("\x1b[0m\x1b[{style}m\x1b[{}m{mark} ", theme::BASE)),
                    "{mark} did not carry {style} in emitted VT"
                );
            }
        }
    }
}

pub(super) fn console(renderer: &mut Renderer, width: usize, height: usize) {
    for columns in [40, 80] {
        for light in [false, true] {
            theme::set_light(light);
            renderer.repaint();
            tasks(renderer, (width, height), columns);
        }
    }
    theme::set_light(false);
    renderer.repaint();
}
