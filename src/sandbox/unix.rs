//! Generates the native Workspace policy for Linux. The process
//! guardian applies it unchanged; see `src/native/process_confine.h`.

use std::path::{Path, PathBuf};

/// System locations a confined Linux command can read and execute.
const LINUX_READ: &[&str] = &[
    "/usr",
    "/bin",
    "/sbin",
    "/lib",
    "/lib32",
    "/lib64",
    "/libx32",
    "/etc",
    "/opt",
    "/proc",
    "/sys",
    "/dev",
    "/nix",
    "/snap",
    "/gnu",
    "/home/linuxbrew/.linuxbrew",
];

/// Devices and shared memory a confined Linux command can write.
const LINUX_WRITE: &[&str] = &[
    "/dev/null",
    "/dev/zero",
    "/dev/full",
    "/dev/random",
    "/dev/urandom",
    "/dev/tty",
    "/dev/ptmx",
    "/dev/pts",
    "/dev/shm",
];

/// One line per rule: `r` for read and execute, `w` for full access. A path can
/// hold any byte but NUL, so `%` and line breaks are escaped.
pub(super) fn landlock_rules(
    read: &[PathBuf],
    write: &[PathBuf],
    extra: &[PathBuf],
    protected_home: Option<&Path>,
) -> Result<Vec<u8>, String> {
    // Landlock grants are additive: a broad system grant cannot subtract a
    // custom JECODE_HOME within it. Refuse rather than expose saved accounts.
    if let Some(home) = protected_home {
        for path in LINUX_READ {
            let root = std::fs::canonicalize(path).unwrap_or_else(|_| PathBuf::from(path));
            if home.starts_with(&root) || root.starts_with(home) {
                return Err("Jecode's configuration overlaps a system runtime folder. Workspace commands cannot be confined here; move JECODE_HOME outside system runtime folders or /permissions full.".into());
            }
        }
    }
    let mut rules = Vec::new();
    let mut rule = |kind: u8, path: &[u8]| {
        rules.push(kind);
        for &byte in path {
            match byte {
                b'%' => rules.extend_from_slice(b"%25"),
                b'\n' => rules.extend_from_slice(b"%0A"),
                other => rules.push(other),
            }
        }
        rules.push(b'\n');
    };
    let bytes = |path: &Path| path.as_os_str().as_encoded_bytes().to_vec();
    for path in LINUX_READ {
        rule(b'r', path.as_bytes());
    }
    for path in read.iter().chain(extra) {
        rule(b'r', &bytes(path));
    }
    for path in LINUX_WRITE {
        rule(b'w', path.as_bytes());
    }
    for path in write {
        rule(b'w', &bytes(path));
    }
    Ok(rules)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn landlock_rules_list_system_locations_grants_and_escape_special_bytes() {
        let rules = landlock_rules(
            &[PathBuf::from("/home/me/.rustup")],
            &[PathBuf::from("/work/100%\nsure")],
            &[PathBuf::from("/run/resolv.conf")],
            None,
        )
        .unwrap();
        let text = String::from_utf8(rules).unwrap();
        let lines = text.lines().collect::<Vec<_>>();
        for expected in [
            "r/usr",
            "r/etc",
            "r/home/me/.rustup",
            "r/run/resolv.conf",
            "w/dev/null",
            "w/work/100%25%0Asure",
        ] {
            assert!(lines.contains(&expected), "{expected} missing from {text}");
        }
        // A home directory is never a blanket grant.
        assert!(!lines.iter().any(|line| *line == "r/home" || *line == "r/"));
        assert!(!lines.iter().any(|line| line.starts_with("r/tmp")));
        assert!(!lines.iter().any(|line| line.starts_with("r/run/user")));
    }

    #[test]
    fn landlock_refuses_a_custom_session_home_inside_a_system_read_root() {
        let root = std::fs::canonicalize("/opt").unwrap_or_else(|_| PathBuf::from("/opt"));
        let home = root.join("private-jecode");
        let error = landlock_rules(&[], &[], &[], Some(&home)).unwrap_err();
        assert!(error.contains("configuration overlaps a system runtime folder"));
        assert!(landlock_rules(&[], &[], &[], Some(Path::new("/home/me/.jecode"))).is_ok());
    }
}
