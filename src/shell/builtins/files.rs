use super::*;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_TEMPORARY: AtomicU64 = AtomicU64::new(0);

pub(super) fn list(shell: &Shell, args: &[String]) -> Outcome {
    let mut paths = Vec::new();
    let mut long = false;
    let mut directory = false;
    let mut options = true;
    for arg in &args[1..] {
        if !options {
            paths.push(arg.as_str());
            continue;
        }
        match arg.as_str() {
            "--" => options = false,
            "--directory" => directory = true,
            // Other letters, such as -h or -t, do not change this listing.
            value if value.starts_with('-') && !value.starts_with("--") => {
                long |= value.contains('l');
                directory |= value.contains('d');
            }
            value if value.starts_with('-') => {}
            value => paths.push(value),
        }
    }
    if paths.is_empty() {
        paths.push(".");
    }
    let mut output = String::new();
    for path in paths {
        let full = shell.path(path);
        if !directory && full.is_dir() {
            let mut entries = fs::read_dir(&full)
                .map_err(|error| format!("ls: {path}: {error}"))?
                .map(|entry| {
                    entry.map(|entry| (entry.file_name().to_string_lossy().into_owned(), entry))
                })
                .collect::<Result<Vec<_>, _>>()
                .map_err(|error| format!("ls: {path}: {error}"))?;
            entries.sort_by(|left, right| left.0.cmp(&right.0));
            for (name, entry) in entries {
                if long {
                    let metadata = entry
                        .metadata()
                        .map_err(|error| format!("ls: {}: {error}", entry.path().display()))?;
                    listing_metadata(&mut output, &metadata);
                }
                writeln!(output, "{name}").unwrap();
            }
        } else {
            let metadata = fs::symlink_metadata(&full)
                .map_err(|_| format!("ls: {path}: no such file or directory"))?;
            if long {
                listing_metadata(&mut output, &metadata);
            }
            writeln!(output, "{path}").unwrap();
        }
    }
    ok(output.into_bytes())
}

fn listing_metadata(output: &mut String, metadata: &fs::Metadata) {
    let kind = metadata.file_type();
    let label = if kind.is_dir() {
        "directory"
    } else if kind.is_file() {
        "file"
    } else if kind.is_symlink() {
        "link"
    } else {
        "other"
    };
    write!(output, "{label}\t").unwrap();
    let permissions = metadata.permissions();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        write!(output, "mode={:04o}\t", permissions.mode() & 0o7777).unwrap();
    }
    #[cfg(not(unix))]
    write!(output, "readonly={}\t", permissions.readonly()).unwrap();
    write!(output, "{}\t", metadata.len()).unwrap();
}

/// Parse the entire invocation before touching the first path. Never silently
/// drop an unsupported safeguard, even inside a short option cluster.
pub(super) fn operands(
    args: &[String],
    mut accept: impl FnMut(&str) -> bool,
) -> Result<Vec<&String>, String> {
    let mut paths = Vec::new();
    let mut literal = false;
    for arg in &args[1..] {
        // Joining an empty operand to the shell cwd would select the cwd itself.
        if arg.is_empty() {
            return Err(format!("{}: empty path", args[0]));
        }
        if literal || !arg.starts_with('-') || arg == "-" {
            paths.push(arg);
        } else if arg == "--" {
            literal = true;
        } else if !accept(arg) {
            return Err(format!("{}: unsupported option '{arg}'", args[0]));
        }
    }
    Ok(paths)
}

pub(super) fn remove(shell: &Shell, args: &[String]) -> Outcome {
    let mut recursive = false;
    let mut force = false;
    let paths = operands(args, |option| {
        match option {
            "-r" | "-R" => recursive = true,
            "-f" => force = true,
            "-rf" | "-fr" => (recursive, force) = (true, true),
            _ => return false,
        }
        true
    })?;
    if paths.is_empty() {
        return Err("rm: missing operand".into());
    }
    for path in &paths {
        // Path::file_name normalizes away a trailing `/.`.
        if Path::new(path).file_name().is_none() || ends_in_dot(path) {
            return Err(format!("rm: refusing to remove '{path}'"));
        }
    }
    for path in paths {
        let full = shell.path(path);
        let result = if recursive && full.is_dir() {
            // A trailing separator can force the OS to follow a final symlink
            // before remove_dir_all can recognize it and unlink only the link.
            fs::remove_dir_all(shell.path(path.trim_end_matches(std::path::is_separator)))
        } else {
            fs::remove_file(&full)
        };
        if let Err(error) = result
            && !(force && error.kind() == io::ErrorKind::NotFound)
        {
            return Err(format!("rm: {path}: {error}"));
        }
    }
    ok(Vec::new())
}

pub(super) fn copy_move(shell: &Shell, args: &[String]) -> Outcome {
    let command = args[0].as_str();
    let moving = command == "mv";
    let mut recursive = false;
    let mut copy_mode = CopyMode::Replace;
    let operands = operands(args, |option| {
        if moving {
            return matches!(option, "-f" | "--force");
        }
        match option {
            "--recursive" | "--archive" => recursive = true,
            "--no-clobber" => copy_mode = CopyMode::KeepExisting,
            "--force" => {}
            _ => {
                for flag in option[1..].bytes() {
                    match flag {
                        b'r' | b'R' | b'a' => recursive = true,
                        b'n' => copy_mode = CopyMode::KeepExisting,
                        b'f' => {}
                        _ => return false,
                    }
                }
            }
        }
        true
    })?;
    let transfer = |source: &Path, destination: &Path, operand: &str| {
        if moving {
            move_path(source, destination, operand)
        } else {
            copy_path(source, destination, operand, recursive, copy_mode)
        }
    };
    if operands.len() > 2 {
        return transfer_many(shell, command, &operands, transfer);
    }
    if operands.len() != 2 {
        return Err(format!("{command}: expected source and destination"));
    }
    let source = shell.path(operands[0]);
    let mut destination = shell.path(operands[1]);
    if destination.is_dir() {
        destination.push(destination_name(&source, operands[0], moving).ok_or("invalid source")?);
    }
    transfer(&source, &destination, operands[0]).map_err(|error| format!("{command}: {error}"))?;
    ok(Vec::new())
}

fn ends_in_dot(operand: &str) -> bool {
    operand
        .trim_end_matches(std::path::is_separator)
        .rsplit(std::path::is_separator)
        .next()
        == Some(".")
}

fn destination_name<'a>(
    source: &'a Path,
    operand: &str,
    moving: bool,
) -> Option<&'a std::ffi::OsStr> {
    if !moving && ends_in_dot(operand) {
        Some(std::ffi::OsStr::new("."))
    } else {
        source.file_name()
    }
}

fn transfer_many(
    shell: &Shell,
    command: &str,
    operands: &[&String],
    transfer: impl Fn(&Path, &Path, &str) -> Result<(), String>,
) -> Outcome {
    let (target, operands) = operands
        .split_last()
        .expect("multiple sources and a destination");
    let directory = shell.path(target);
    if !directory.is_dir() {
        return Err(format!(
            "{command}: '{target}' must be an existing directory for multiple sources"
        ));
    }

    let mut names = std::collections::HashSet::new();
    let mut sources = Vec::with_capacity(operands.len());
    for &operand in operands {
        let source = shell.path(operand);
        let name = destination_name(&source, operand, command == "mv")
            .ok_or_else(|| format!("{command}: invalid source '{operand}'"))?;
        let key = if cfg!(windows) {
            name.to_string_lossy()
                .trim_end_matches(['.', ' '])
                .to_uppercase()
                .into()
        } else {
            name.to_os_string()
        };
        let destination = directory.join(name);
        if !names.insert(key) {
            return Err(format!(
                "{command}: multiple sources target '{}'",
                destination.display()
            ));
        }
        sources.push((operand, source, destination));
    }

    let mut errors = String::new();
    for (operand, source, destination) in sources {
        if let Err(error) = transfer(&source, &destination, operand) {
            errors.push_str(&format!("{command}: {operand}: {error}\n"));
        }
    }
    Ok((
        i32::from(!errors.is_empty()),
        Vec::new(),
        errors.into_bytes(),
    ))
}

#[derive(Clone, Copy)]
enum CopyMode {
    Replace,
    KeepExisting,
}

fn copy_path(
    source: &Path,
    destination: &Path,
    operand: &str,
    recursive: bool,
    mode: CopyMode,
) -> Result<(), String> {
    if source.is_dir() {
        if inside(source, destination) {
            return Err(format!("cannot copy '{operand}' into itself"));
        }
        if !recursive {
            return Err("directory requires -r".into());
        }
        copy_tree(source, destination, mode)
    } else {
        copy_file(source, destination, mode)
    }
    .map_err(|error| error.to_string())
}

fn move_path(source: &Path, destination: &Path, operand: &str) -> Result<(), String> {
    if source.is_dir() && inside(source, destination) {
        return Err(format!("cannot move '{operand}' into itself"));
    }
    match fs::rename(source, destination) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::CrossesDevices => {
            copy_then_remove(source, destination).map_err(|error| error.to_string())
        }
        Err(error) => Err(error.to_string()),
    }
}

/// Moves across volumes, where a rename cannot.
pub(in crate::shell) fn copy_then_remove(source: &Path, destination: &Path) -> io::Result<()> {
    if source.is_dir() {
        copy_tree(source, destination, CopyMode::Replace)?;
        fs::remove_dir_all(source)
    } else {
        fs::copy(source, destination)?;
        fs::remove_file(source)
    }
}

/// Whether `destination`, which may not exist yet, lies within `source`.
fn inside(source: &Path, destination: &Path) -> bool {
    fn resolve(path: &Path) -> Option<PathBuf> {
        match path.canonicalize() {
            Ok(path) => Some(path),
            Err(_) => Some(resolve(path.parent()?)?.join(path.file_name()?)),
        }
    }
    match (source.canonicalize(), resolve(destination)) {
        (Ok(source), Some(destination)) => destination.starts_with(source),
        _ => false,
    }
}

fn copy_tree(source: &Path, destination: &Path, mode: CopyMode) -> io::Result<()> {
    fs::create_dir_all(destination)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let target = destination.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&entry.path(), &target, mode)?;
        } else {
            copy_file(&entry.path(), &target, mode)?;
        }
    }
    Ok(())
}

fn copy_file(source: &Path, destination: &Path, mode: CopyMode) -> io::Result<()> {
    if matches!(mode, CopyMode::KeepExisting) {
        return copy_new_file(source, destination);
    }
    #[cfg(unix)]
    {
        // The Unix copy can truncate the source when both paths name its inode.
        use std::os::unix::fs::MetadataExt;
        if let (Ok(from), Ok(to)) = (source.metadata(), destination.metadata())
            && (from.dev(), from.ino()) == (to.dev(), to.ino())
        {
            return Err(io::Error::other("source and destination are the same file"));
        }
    }
    fs::copy(source, destination)?;
    Ok(())
}

fn copy_new_file(source: &Path, destination: &Path) -> io::Result<()> {
    let metadata = source.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "source is not a regular file",
        ));
    }
    let mut input = fs::File::open(source)?;
    let mut output = match OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(destination)
    {
        Ok(output) => output,
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => return Ok(()),
        Err(error) => return Err(error),
    };
    io::copy(&mut input, &mut output)?;
    output.set_permissions(metadata.permissions())
}

pub(super) fn mktemp(shell: &Shell, args: &[String]) -> Outcome {
    let mut directory = false;
    let templates = operands(args, |option| {
        directory = option == "-d";
        directory
    })?;
    if templates.len() > 1 {
        return Err("mktemp: expected one template".into());
    }
    let template = if let Some(template) = templates.first() {
        (*template).clone()
    } else {
        let base = shell.variables.get("TMPDIR").unwrap_or(".");
        format!("{base}/jecode.XXXXXXXXXX")
    };
    let x_count = template.chars().rev().take_while(|ch| *ch == 'X').count();
    if !(6..=64).contains(&x_count) {
        return Err("mktemp: template must end in 6 to 64 X characters".into());
    }
    let prefix = &template[..template.len() - x_count];
    for _ in 0..100 {
        let nonce = NEXT_TEMPORARY.fetch_add(1, Ordering::Relaxed);
        let suffix = format!(
            "{:0width$x}",
            (std::process::id() as u64) << 32 | nonce,
            width = x_count
        );
        let path = shell.path(&format!("{prefix}{suffix}"));
        let result = if directory {
            fs::create_dir(&path)
        } else {
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
                .map(|_| ())
        };
        match result {
            Ok(()) => return ok(format!("{}\n", path.display()).into_bytes()),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(format!("mktemp: {}: {error}", path.display())),
        }
    }
    Err("mktemp: could not allocate a unique name".into())
}
