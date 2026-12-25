use super::{
    line::Line,
    text,
    theme::{DIM, MUTED},
};
use crate::agent::TurnUsage;
use std::time::{Duration, Instant};

pub struct Activity {
    pub started: Instant,
    pub stopping: bool,
    #[cfg(test)]
    fixed_elapsed: Option<Duration>,
}
impl Activity {
    pub fn new() -> Self {
        Self {
            started: Instant::now(),
            stopping: false,
            #[cfg(test)]
            fixed_elapsed: None,
        }
    }

    pub fn elapsed(&self) -> Duration {
        #[cfg(test)]
        if let Some(elapsed) = self.fixed_elapsed {
            return elapsed;
        }
        self.started.elapsed()
    }

    /// Layout fixtures need a fixed age without backdating a clock before
    /// its platform-specific origin, which can panic on a fresh runner.
    #[cfg(test)]
    pub fn with_elapsed(elapsed: Duration) -> Self {
        Self {
            fixed_elapsed: Some(elapsed),
            ..Self::new()
        }
    }
}

pub fn duration(elapsed: Duration) -> String {
    let seconds = elapsed.as_secs();
    if seconds < 60 {
        format!("{:.1}s", elapsed.as_secs_f64())
    } else if seconds < 3600 {
        format!("{}m {:02}s", seconds / 60, seconds % 60)
    } else {
        format!("{}h {:02}m", seconds / 3600, seconds / 60 % 60)
    }
}

/// A single, reflowable transcript row. Drop whole facts from the right.
pub(super) fn summary(elapsed: Duration, usage: TurnUsage, columns: usize) -> Line {
    let time = format!("  {}", duration(elapsed));
    let mut line = Line::new(&text::ellipsize(&time, columns), MUTED);
    let mut remaining = columns.saturating_sub(text::cells(&time));
    let cache = usage
        .input
        .zip(usage.cached)
        .filter(|&(input, _)| input > 0)
        .map(|(input, cached)| {
            let percent = (100 * cached as u128 + input as u128 / 2) / input as u128;
            format!("{percent}% cache")
        });
    for fact in [
        usage
            .input
            .map(|n| format!("↑ {}", crate::backend::quantity(n))),
        usage
            .output
            .map(|n| format!("↓ {}", crate::backend::quantity(n))),
        cache,
    ]
    .into_iter()
    .flatten()
    {
        let part = format!(" · {fact}");
        let Some(left) = remaining.checked_sub(text::cells(&part)) else {
            break;
        };
        line.push(&part, DIM);
        remaining = left;
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duration_moves_from_tenths_to_minutes_to_hours() {
        assert_eq!(duration(Duration::from_millis(3200)), "3.2s");
        assert_eq!(duration(Duration::from_secs(64)), "1m 04s");
        assert_eq!(duration(Duration::from_secs(70 * 60 + 52)), "1h 10m");
        assert_eq!(duration(Duration::from_secs(3600 + 5 * 60)), "1h 05m");
    }

    #[test]
    fn summary_includes_only_known_totals_and_keeps_each_fact_whole() {
        let usage = TurnUsage {
            input: Some(1_400_000),
            output: Some(46_400),
            cached: Some(1_358_000),
        };
        let time = Duration::from_secs(4200);
        assert_eq!(
            summary(time, usage, 44).plain(),
            "  1h 10m · ↑ 1.4M · ↓ 46.4k · 97% cache"
        );
        assert_eq!(
            summary(
                time,
                TurnUsage {
                    input: None,
                    ..usage
                },
                44
            )
            .plain(),
            "  1h 10m · ↓ 46.4k"
        );
        for width in 1..44 {
            let row = summary(time, usage, width).plain();
            assert!(text::cells(&row) <= width);
            assert!(!row.ends_with(['·', '↑', '↓']));
        }
    }
}
