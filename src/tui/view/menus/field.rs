//! Field labels, placeholders and masking for the shared selector sheet.

use super::{super::panel::Field, noun};
use crate::tui::selector::{Purpose, Selector};

/// The value typed for this menu. The label names the field and the title the panel, so
/// a placeholder only adds what neither says.
pub(super) fn render(menu: &Selector) -> Option<Field> {
    let (label, placeholder, suffix) = match &menu.purpose {
        Purpose::Key(_) => ("Paste your key".to_string(), "", ""),
        Purpose::AutoCompact => ("Threshold".into(), "1–99", "% of usable input"),
        Purpose::Commands { .. } | Purpose::Skills { .. } | Purpose::Files(_) => {
            ("Filter".into(), "", "")
        }
        _ if menu.searchable => (format!("Filter {}", noun(menu)), "", ""),
        _ => return None,
    };
    // The whole value: the sheet wraps it and keeps the caret in view.
    let (value, caret) = menu
        .editor
        .viewport(usize::MAX, matches!(menu.purpose, Purpose::Key(_)));
    Some(Field {
        label,
        value,
        caret,
        placeholder,
        suffix,
    })
}
