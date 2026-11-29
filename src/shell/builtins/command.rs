use super::{Outcome, Shell, is_builtin};
use std::path::{Path, PathBuf};

#[cfg(test)]
#[path = "command/tests.rs"]
mod tests;

pub(super) fn lookup(shell: &Shell, args: &[String]) -> Outcome {
    let names = match &args[1..] {
        [option, names @ ..] if option == "-v" => names,
        _ => return Err("command: expected -v [--] [name ...]".into()),
    };
    let names = match names {
        [separator, rest @ ..] if separator == "--" => rest,
        _ => names,
    };
    let mut output = String::new();
    for name in names {
        if is_builtin(name) {
            output.push_str(name);
        } else if let Some(path) = find(shell, name) {
            output.push_str(&path.to_string_lossy());
        } else {
            continue;
        }
        output.push('\n');
    }
    Ok((
        i32::from(!names.is_empty() && output.is_empty()),
        output.into_bytes(),
        Vec::new(),
    ))
}

#[cfg(unix)]
fn find(shell: &Shell, name: &str) -> Option<PathBuf> {
    fn executable(path: &Path) -> bool {
        use std::os::unix::fs::PermissionsExt;

        path.metadata()
            .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
    }

    if name.is_empty() {
        return None;
    }
    if name.contains('/') {
        let path = shell.path(name);
        return executable(&path).then_some(path);
    }
    let search = shell
        .variables
        .get("PATH")
        .map(std::ffi::OsString::from)
        .or_else(|| std::env::var_os("PATH"))
        .unwrap_or_else(|| "/bin:/usr/bin".into());
    std::env::split_paths(&search)
        .map(|directory| shell.cwd.join(directory).join(name))
        .find(|path| executable(path))
}

#[cfg(windows)]
fn find(shell: &Shell, name: &str) -> Option<PathBuf> {
    use std::ffi::OsStr;

    if name.is_empty() || name.ends_with(['/', '\\']) {
        return None;
    }
    let spelled = Path::new(name);
    if name.contains(['/', '\\']) || spelled.components().count() > 1 {
        let path = shell.path(name);
        if !path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
        {
            let mut executable = path.as_os_str().to_owned();
            executable.push(".exe");
            let executable = PathBuf::from(executable);
            if executable.is_file() {
                return Some(executable);
            }
        }
        return path.is_file().then_some(path);
    }

    let name = if name.contains('.') {
        name.to_owned()
    } else {
        format!("{name}.exe")
    };
    let candidate = |directory: PathBuf| {
        let path = std::path::absolute(directory.join(&name)).ok()?;
        path.is_file().then_some(path)
    };
    let search = |paths: &OsStr| {
        std::env::split_paths(paths)
            .filter(|directory| !directory.as_os_str().is_empty())
            .find_map(candidate)
    };
    if let Some(path) = shell
        .variables
        .get("PATH")
        .and_then(|paths| search(paths.as_ref()))
    {
        return Some(path);
    }
    let application = std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(Path::to_path_buf));
    let windows = std::env::var_os("SystemRoot")
        .or_else(|| std::env::var_os("windir"))
        .map(PathBuf::from)
        .filter(|path| path.is_absolute());
    let system = windows.as_ref().map(|path| path.join("System32"));
    application
        .into_iter()
        .chain(system)
        .chain(windows)
        .find_map(candidate)
        .or_else(|| std::env::var_os("PATH").as_deref().and_then(search))
}
