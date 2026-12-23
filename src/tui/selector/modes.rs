use super::{Badge, Choice, OptionRow, Purpose, Selector, row};
use crate::mode::Mode;

impl Selector {
    pub fn mode(current: Mode, default: Mode) -> Self {
        let mut menu = Self::modes("Mode", Purpose::Mode { default }, current);
        "this conversation".clone_into(&mut menu.context);
        menu
    }

    pub fn default_mode(current: Mode) -> Self {
        Self::modes("Default mode", Purpose::DefaultMode, current).under_settings(true)
    }

    fn modes(title: &str, purpose: Purpose, current: Mode) -> Self {
        let options = Mode::ALL
            .into_iter()
            .map(|mode| OptionRow {
                badge: (mode == current).then_some(Badge::Current),
                ..row(mode.name(), mode.fact(), Choice::Mode(mode))
            })
            .collect();
        let mut menu = Self::new(title, purpose, options);
        menu.selected = Mode::ALL
            .iter()
            .position(|mode| *mode == current)
            .unwrap_or(0);
        menu
    }
}
