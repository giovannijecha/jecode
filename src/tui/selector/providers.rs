use super::{Badge, Choice, OptionRow, Purpose, Selector, row};

pub fn access(id: &str) -> &'static str {
    match id {
        "openai" => "ChatGPT plan",
        "anthropic" => "Claude plan",
        _ => "API key",
    }
}

impl Selector {
    pub fn providers(services: &[crate::backend::Services], current: &str, saved: &str) -> Self {
        let options = services
            .iter()
            .map(|service| {
                let id = service.id();
                let registered = crate::backend::info(id);
                let name = registered.map_or(id, |entry| entry.name);
                let fact = access(id);
                OptionRow {
                    badge: if id == current {
                        Some(Badge::Current)
                    } else if id == saved {
                        Some(Badge::Default)
                    } else {
                        None
                    },
                    ..row(name, fact, Choice::Provider(id))
                }
            })
            .collect();
        let mut menu = Self::new("Provider", Purpose::Providers, options);
        menu.parent = Some("Model");
        menu.selected = services
            .iter()
            .position(|service| service.id() == current)
            .unwrap_or(0);
        menu
    }

    pub fn mode(current: crate::mode::Mode, default: crate::mode::Mode) -> Self {
        let modes = [
            (
                crate::mode::Mode::Inspect,
                "Read project files and consult the web",
            ),
            (
                crate::mode::Mode::Full,
                "Edit and run commands as your user",
            ),
        ];
        let options = modes
            .into_iter()
            .map(|(mode, fact)| OptionRow {
                badge: (mode == current).then_some(Badge::Current),
                ..row(mode.name(), fact, Choice::Mode(mode))
            })
            .collect();
        let mut menu = Self::new("Mode", Purpose::Mode { default }, options);
        menu.context = "this conversation".into();
        menu.selected = usize::from(current == crate::mode::Mode::Full);
        menu
    }
}
