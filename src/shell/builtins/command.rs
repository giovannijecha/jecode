use super::{Outcome, Shell, is_builtin};
#[cfg(windows)]
use std::path::Path;
use std::path::PathBuf;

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
        } else {
            #[cfg(unix)]
            let path = find(shell, name)?;
            #[cfg(windows)]
            let path = find(shell, name);
            let Some(path) = path else { continue };
            output.push_str(&path.to_string_lossy());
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
fn find(shell: &Shell, name: &str) -> Result<Option<PathBuf>, String> {
    use std::os::unix::ffi::OsStringExt;
    if name.is_empty() {
        return Ok(None);
    }
    // Use the owned launcher, not a program selected from the shell's PATH.
    let mut lookup = std::process::Command::new(crate::process_adapter()?);
    if let Some(path) = shell.variables.get("PATH") {
        lookup.env("PATH", path);
    }
    let result = lookup
        .current_dir(&shell.cwd)
        .args(["lookup", name])
        .output()
        .map_err(|error| format!("command: lookup failed: {error}"))?;
    match result.status.code() {
        Some(0) => Ok(Some(
            shell.cwd.join(std::ffi::OsString::from_vec(result.stdout)),
        )),
        Some(1) => Ok(None),
        _ => Err("command: lookup failed".into()),
    }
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
