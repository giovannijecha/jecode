/// Limits for the selected window, before any learned rejection ceiling.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Total window for input and generated output.
    pub context: usize,
    /// Separate bound on usable input, when lower than the total window.
    pub input: Option<usize>,
    pub output: Option<usize>,
}

impl Limits {
    pub const fn new(context: usize, output: Option<usize>) -> Self {
        Self {
            context,
            input: None,
            output,
        }
    }

    pub fn input_capacity(self) -> usize {
        self.input.unwrap_or(self.context).min(self.context)
    }

    pub fn output_allowance(self, input_tokens: usize) -> usize {
        self.output
            .unwrap_or(self.context)
            .min(self.context.saturating_sub(input_tokens))
    }
}

/// The published windows and Jecode's initial choice for one provider route.
#[derive(Clone, Copy, Debug)]
pub struct ModelContext {
    pub default_window: Option<usize>,
    pub max_window: Option<usize>,
    pub limits: Limits,
}
