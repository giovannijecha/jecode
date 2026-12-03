use std::borrow::Cow;
use std::path::Path;

/// The directory spelling shared by `pwd` and the exported `PWD` variable.
/// Keep the original path for file operations and child working directories.
pub(super) fn display(path: &Path) -> Cow<'_, str> {
    #[cfg(windows)]
    if let Some(ordinary) = ordinary_windows_path(path) {
        return ordinary;
    }
    path.to_string_lossy()
}

#[cfg(windows)]
fn ordinary_windows_path(path: &Path) -> Option<Cow<'_, str>> {
    use std::path::{Component, Prefix};

    let text = path.to_str()?.strip_prefix(r"\\?\")?;
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return None;
    };
    let (ordinary, tail) = match prefix.kind() {
        Prefix::VerbatimDisk(_) => (Cow::Borrowed(text), text.get(2..)?.strip_prefix('\\')?),
        Prefix::VerbatimUNC(server, share) if !server.is_empty() && !share.is_empty() => {
            let tail = text.strip_prefix(r"UNC\")?;
            (Cow::Owned(format!(r"\\{tail}")), tail)
        }
        _ => return None,
    };
    // A legacy current directory must fit in MAX_PATH together with its
    // trailing backslash and terminating NUL (SetCurrentDirectory). Also keep
    // the prefix when Win32 would normalize or reinterpret a component.
    const MAX_PATH: usize = 260;
    (ordinary.trim_end_matches('\\').encode_utf16().count() + 2 <= MAX_PATH
        && tail.split_terminator('\\').all(ordinary_windows_component))
    .then_some(ordinary)
}

#[cfg(windows)]
fn ordinary_windows_component(name: &str) -> bool {
    if name.is_empty()
        || name.ends_with(['.', ' '])
        || name
            .bytes()
            .any(|byte| byte < b' ' || b"\"*/:<>?|".contains(&byte))
    {
        return false;
    }
    // DOS device names are reserved even when followed by an extension.
    let stem = name
        .split('.')
        .next()
        .unwrap()
        .trim_end_matches(' ')
        .to_ascii_uppercase();
    !matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) && !stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
        .is_some_and(|port| {
            matches!(
                port,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
}
