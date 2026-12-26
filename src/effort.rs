#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Effort {
    #[default]
    Default,
    None,
    Minimal,
    Low,
    Medium,
    High,
    Xhigh,
    Max,
    Ultra,
}

impl Effort {
    pub const LEVELS: [Self; 8] = [
        Self::Ultra,
        Self::Max,
        Self::Xhigh,
        Self::High,
        Self::Medium,
        Self::Low,
        Self::Minimal,
        Self::None,
    ];

    /// CLI order: default first, then explicit levels from lowest to highest.
    pub const NAMES: [&'static str; Self::LEVELS.len() + 1] = {
        let mut names = [Self::Default.name(); Self::LEVELS.len() + 1];
        let mut i = 0;
        while i < Self::LEVELS.len() {
            names[Self::LEVELS.len() - i] = Self::LEVELS[i].name();
            i += 1;
        }
        names
    };

    pub const fn name(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::None => "none",
            Self::Minimal => "minimal",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Xhigh => "xhigh",
            Self::Max => "max",
            Self::Ultra => "ultra",
        }
    }

    pub fn parse(value: &str) -> Result<Self, String> {
        std::iter::once(Self::Default)
            .chain(Self::LEVELS)
            .find(|effort| effort.name().eq_ignore_ascii_case(value.trim()))
            .ok_or_else(|| {
                let (last, rest) = Self::NAMES.split_last().unwrap();
                format!("Unknown effort. Use {} or {last}.", rest.join(", "))
            })
    }
}
