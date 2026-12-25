//! First run uses the ordinary searchable selectors, not a conversation header.
use crate::{
    backend,
    tui::selector::{Choice, OptionRow, Purpose, Selector},
};

pub(in crate::tui) fn providers() -> Selector {
    let rows = backend::available()
        .iter()
        .map(|provider| OptionRow {
            name: provider.name.into(),
            fact: crate::tui::selector::access(provider.id).into(),
            badge: None,
            search: provider.id.into(),
            choice: Choice::Provider(provider.id),
        })
        .collect();
    stage(
        Selector::new("Provider", Purpose::Access, rows),
        1,
        "Setup · Provider",
    )
}

pub(in crate::tui) fn stage(mut menu: Selector, step: usize, title: &str) -> Selector {
    menu.title = format!("{step}/5 · {title}");
    menu.context.clear();
    menu.parent = None;
    menu.searchable = !matches!(menu.purpose, Purpose::Loading | Purpose::Key(_));
    for row in &mut menu.options {
        row.badge = None;
    }
    menu
}

/// Connection errors must remain visible while the selector owns both rules.
pub(super) fn with_error(state: &super::State, mut dock: super::Chrome) -> super::Chrome {
    if let Some(message) = &state.setup_error {
        let room = state.height.saturating_sub(dock.lines.len());
        let mut lines = super::Line::new(&crate::tui::text::clean(message), crate::tui::theme::BAD)
            .wrap(state.width.max(1), true);
        lines.truncate(room);
        if let Some((row, _)) = dock.cursor.as_mut() {
            *row += lines.len();
        }
        lines.append(&mut dock.lines);
        dock.lines = lines;
    }
    dock
}
