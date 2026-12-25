//! Stable session facts. Activity, alerts and provider controls never displace them.
use crate::tui::{
    line::Line,
    state::State,
    text,
    theme::{DIM, MUTED, WARNING},
};
use std::sync::OnceLock;
static USER_HOME: OnceLock<Option<String>> = OnceLock::new();

fn spread(left: Line, right: Line, width: usize) -> Line {
    let mut left = left.shortened(width.saturating_sub(super::panel::cells(&right) + 2));
    let gap = width.saturating_sub(super::panel::cells(&left) + super::panel::cells(&right));
    left.push(&" ".repeat(gap), DIM);
    left.append(right).shortened(width)
}

pub(super) fn height(columns: usize) -> usize {
    match columns {
        0..7 => 0,
        7..70 => 2,
        _ => 1,
    }
}

pub(super) fn rows(state: &State, model: &str, directory: &str, columns: usize) -> Vec<Line> {
    if height(columns) == 0 {
        return Vec::new();
    }
    let mode = state.mode.name();
    let path = path(directory);
    let model = text::clean(model.rsplit('/').next().unwrap_or(model));
    let effort = if state.effort.is_empty() {
        String::new()
    } else {
        format!(" · {}", state.effort)
    };
    let mut left = Line::new(mode, MUTED);
    if !path.is_empty() {
        left.push(" · ", DIM);
        left.push(
            &text::ellipsize_start(&path, columns.saturating_sub(super::panel::cells(&left))),
            DIM,
        );
    }
    let (percent, pending, near) = state.context.as_ref().map_or((None, false, false), |s| {
        let p = s.percent();
        (
            p,
            s.pending.is_some(),
            p.is_some_and(|p| p > 0 && p >= usize::from(s.auto_compact).saturating_sub(3)),
        )
    });
    let value = match percent {
        None => "?".into(),
        Some(0)
            if state
                .context
                .as_ref()
                .is_some_and(|s| s.pending.or(s.tokens).is_some_and(|t| t > 0)) =>
        {
            "<1%".into()
        }
        Some(p) => format!("{p}%"),
    };
    let estimate = if pending { "~" } else { "" };
    let context = Line::new(
        &format!("{estimate}{value} context"),
        if near { WARNING } else { DIM },
    );
    let mut right = Line::new(&model, MUTED);
    right.push(&effort, DIM);
    right.push(" · ", DIM);
    right = right.append(context.clone());
    if height(columns) == 1 {
        // Bound both long names without losing their distinguishing suffixes.
        let fixed = text::cells(mode) + text::cells(&effort) + super::panel::cells(&context) + 8;
        let available = columns.saturating_sub(fixed);
        let name_room = text::cells(&model)
            .min(available.saturating_sub(text::cells(&path).min(available / 2)));
        if super::panel::cells(&left) + 2 + super::panel::cells(&right) > columns {
            left = Line::new(mode, MUTED);
            if !path.is_empty() {
                left.push(" · ", DIM);
                left.push(&text::ellipsize_start(&path, available - name_room), DIM);
            }
            right = Line::new(&text::ellipsize_start(&model, name_room), MUTED);
            right.push(&effort, DIM);
            right.push(" · ", DIM);
            right = right.append(context);
        }
        return vec![spread(left, right, columns)];
    }
    let room = columns.saturating_sub(super::panel::cells(&context) + text::cells(&effort) + 2);
    let mut name = Line::new(&text::ellipsize_start(&model, room), MUTED);
    if room > 0 {
        name.push(&effort, DIM);
    }
    vec![left.shortened(columns), spread(name, context, columns)]
}

/// The working directory as shown, relative to the user's home.
pub(super) fn path(directory: &str) -> String {
    let home = USER_HOME
        .get_or_init(|| std::env::var(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).ok());
    let directory = text::clean(directory.strip_prefix(r"\\?\").unwrap_or(directory));
    home_relative(&directory, home.as_deref())
}

/// `C:\Users\me\Projects\app` → `~\Projects\app` when it lies inside `home`.
pub(super) fn home_relative(directory: &str, home: Option<&str>) -> String {
    let home = home
        .map(|home| home.trim_end_matches(['\\', '/']))
        .filter(|home| !home.is_empty());
    let split = home.and_then(|home| {
        let (prefix, rest) = (directory.get(..home.len())?, directory.get(home.len()..)?);
        let same = if cfg!(windows) {
            prefix.eq_ignore_ascii_case(home)
        } else {
            prefix == home
        };
        (same && (rest.is_empty() || rest.starts_with(['\\', '/']))).then_some(rest)
    });
    split.map_or_else(|| directory.into(), |rest| format!("~{rest}"))
}
