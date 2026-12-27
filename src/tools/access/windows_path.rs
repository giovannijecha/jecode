//! A lexical preflight, not a substitute for checking the resolved root.
use std::ffi::OsStr;
use std::path::{Component, Components, Path, Prefix};

pub(in crate::tools) fn foreign_unc(root: &Path, path: &Path) -> bool {
    let raw = path.as_os_str().as_encoded_bytes();
    let separator = |byte: &u8| matches!(byte, b'\\' | b'/');
    if !(raw.get(..2).is_some_and(|pair| pair.iter().all(separator)) || raw.starts_with(b"\\??\\"))
    {
        return false;
    }

    let mut parts = path.components();
    let Some(share) = unc_share(&mut parts) else {
        // Malformed UNC spellings can look relative to std::path. Don't
        // resolve a double-separator name unless it is a known local volume.
        return !matches!(path.components().next(), Some(Component::Prefix(prefix)) if match prefix.kind() {
            Prefix::VerbatimDisk(_) => true,
            Prefix::DeviceNS(name) => matches!(name.as_encoded_bytes(), [drive, b':'] if drive.is_ascii_alphabetic()),
            Prefix::Verbatim(name) => name.to_str().is_some_and(|name| {
                name.get(..7).is_some_and(|prefix| prefix.eq_ignore_ascii_case("Volume{")) && name.ends_with('}')
            }),
            _ => false,
        });
    };
    let mut root_parts = root.components();
    let Some(root_share) = unc_share(&mut root_parts) else {
        return true;
    };
    if !share.0.eq_ignore_ascii_case(root_share.0) || !share.1.eq_ignore_ascii_case(root_share.1) {
        return true;
    }
    let mut rest = names(parts);
    for component in names(root_parts) {
        if !matches!((rest.next(), component), (Some(Component::Normal(a)), Component::Normal(b)) if a.eq_ignore_ascii_case(b))
        {
            return true;
        }
    }
    let mut below = 0;
    for component in rest {
        match component {
            Component::Normal(name)
                if !name.as_encoded_bytes().contains(&b'/')
                    && !matches!(name.as_encoded_bytes().last(), Some(b' ' | b'.')) =>
            {
                below += 1
            }
            Component::ParentDir if below > 0 => below -= 1,
            _ => return true,
        }
    }
    false
}

fn unc_share<'a>(parts: &mut Components<'a>) -> Option<(&'a OsStr, &'a OsStr)> {
    let Component::Prefix(prefix) = parts.next()? else {
        return None;
    };
    let (server, share) = match prefix.kind() {
        Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => (server, share),
        Prefix::Verbatim(name) | Prefix::DeviceNS(name) if name.eq_ignore_ascii_case("UNC") => {
            if parts.next()? != Component::RootDir {
                return None;
            }
            let (Component::Normal(server), Component::Normal(share)) =
                (parts.next()?, parts.next()?)
            else {
                return None;
            };
            (server, share)
        }
        _ => return None,
    };
    (!server.is_empty() && !share.is_empty() && server != "." && server != "?")
        .then_some((server, share))
}

fn names(parts: Components<'_>) -> impl Iterator<Item = Component<'_>> {
    parts.filter(|component| !matches!(component, Component::RootDir | Component::CurDir))
}

#[cfg(test)]
mod tests {
    use super::*;

    // These are path spellings only. Never pass them to any filesystem API.
    const ROOT: &str = r"\\?\UNC\audit-a.invalid\share\workspace";

    #[test]
    fn unc_preflight_recognizes_foreign_and_unresolved_spellings() {
        for path in [
            r"\\audit-a.invalid\share\workspace\file",
            "//audit-a.invalid/share/workspace/file",
            r"\\?\UNC\audit-a.invalid\share\workspace\file",
            r"\\?\unc\audit-a.invalid\share\workspace\file",
            r"\\.\UNC\audit-a.invalid\share\workspace\file",
            r"\\\audit-a.invalid\share\workspace\file",
            r"\\audit-a.invalid",
            r"\??\UNC\audit-a.invalid\share\workspace\file",
        ] {
            assert!(
                foreign_unc(Path::new(r"C:\workspace"), Path::new(path)),
                "{path}"
            );
        }
        for path in [
            r"\\audit-b.invalid\share\workspace\file",
            r"\\audit-a.invalid\other\workspace\file",
            r"\\audit-a.invalid\share\workspaces\file",
            r"\\audit-a.invalid\share\workspace\sub\..\..\file",
            r"\\audit-a.invalid\share\workspace\.. \file",
            r"\\?\UNC\audit-a.invalid\share\workspace\sub/../../file",
        ] {
            assert!(foreign_unc(Path::new(ROOT), Path::new(path)), "{path}");
        }
    }

    #[test]
    fn unc_preflight_preserves_workspace_aliases_and_normal_local_paths() {
        for path in [
            ROOT,
            r"\\AUDIT-A.INVALID\SHARE\Workspace\file",
            "//audit-a.invalid/share/workspace/sub/../file",
            r"\\?\unc\audit-a.invalid\share\workspace\file",
            r"\\.\UNC\audit-a.invalid\share\workspace\file",
            r"C:\workspace\file",
            r"\\?\C:\workspace\file",
            r"\\.\C:\workspace\file",
            r"workspace\file",
        ] {
            assert!(!foreign_unc(Path::new(ROOT), Path::new(path)), "{path}");
        }
    }
}
