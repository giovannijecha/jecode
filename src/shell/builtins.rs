use super::streams::{Io, closed};
use super::{Shell, Variables};
#[path = "builtins/command.rs"]
mod command;
#[path = "builtins/files.rs"]
mod files;
#[path = "builtins/format.rs"]
mod format;
use format::printf;
#[path = "builtins/grep.rs"]
mod grep;
#[path = "builtins/regex.rs"]
mod regex;
#[path = "builtins/text.rs"]
mod text;
#[path = "builtins/wc.rs"]
mod wc;
use files::{copy_move, list, mktemp, remove};
use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, Write};
use std::path::Path;
use std::time::Duration;
use text::{head_tail, tr};

#[cfg(test)]
pub(super) use files::copy_then_remove;

type Outcome = Result<(i32, Vec<u8>, Vec<u8>), String>;

pub(super) fn is_builtin(name: &str) -> bool {
    matches!(
        name,
        ":" | "true"
            | "false"
            | "exit"
            | "break"
            | "set"
            | "pwd"
            | "cd"
            | "command"
            | "echo"
            | "printf"
            | "cat"
            | "ls"
            | "mkdir"
            | "touch"
            | "rm"
            | "cp"
            | "mv"
            | "test"
            | "["
            | "sleep"
            | "env"
            | "printenv"
            | "export"
            | "bash"
            | "sh"
            | "wc"
            | "wait"
            | "seq"
            | "mktemp"
            | "tr"
            | "head"
            | "tail"
            | "grep"
    )
}

/// The built-in commands as the model sees them when a program is missing.
pub(super) const SUMMARY: &str = "cat, cd, command -v, cp, echo, env, export, grep, head, ls, mkdir, mktemp, mv, printenv, printf, pwd, rm, seq, sleep, tail, test, touch, tr -d, wc";

/// Whether `args` runs in-process; `env COMMAND` runs the external program.
pub(super) fn handles(args: &[String]) -> bool {
    is_builtin(&args[0]) && !(args[0] == "env" && args.len() > 1)
}

/// Runs a built-in command. Output is either returned or, for commands that
/// move data (`cat`, `head`, `tail`, `tr`, `wc`), streamed through `io`.
pub(super) fn run(shell: &mut Shell, args: &[String], io: &Io) -> Outcome {
    match args[0].as_str() {
        ":" | "true" => ok(Vec::new()),
        "false" => Ok((1, Vec::new(), Vec::new())),
        "exit" => {
            let code = args
                .get(1)
                .and_then(|v| v.parse::<i32>().ok())
                .unwrap_or(shell.status);
            shell.exit = Some(code);
            ok(Vec::new())
        }
        "break" => {
            // Only the loops of this execution scope can be left.
            if shell.loops == 0 {
                return Err("break: only meaningful inside a for, while or until loop of the same shell; subshells and pipeline stages start outside it".into());
            }
            let count = match args.get(1..) {
                Some([]) | None => 1,
                Some([text]) => {
                    if text.is_empty()
                        || !text.bytes().all(|byte| byte.is_ascii_digit())
                        || !text.bytes().any(|byte| byte != b'0')
                    {
                        return Err(format!("break: {text}: expected a positive loop count"));
                    }
                    // Only the depth matters. Saturate long decimal counts
                    // instead of rejecting an otherwise valid positive N.
                    text.bytes().fold(0usize, |count, byte| {
                        count
                            .saturating_mul(10)
                            .saturating_add((byte - b'0') as usize)
                            .min(shell.loops)
                    })
                }
                Some(_) => return Err("break: expected at most one loop count".into()),
            };
            // More levels than there are loops leave the outermost one.
            shell.breaking = count.min(shell.loops);
            ok(Vec::new())
        }
        "set" => {
            match args.get(1).map(String::as_str) {
                Some("-e") => shell.stop_on_error = true,
                Some("+e") => shell.stop_on_error = false,
                None => {}
                _ => return Err("set: supported options are -e and +e".into()),
            }
            ok(Vec::new())
        }
        "pwd" => ok(format!("{}\n", super::directory::display(&shell.cwd)).into_bytes()),
        "cd" => {
            let path = args
                .get(1)
                .map(String::as_str)
                .or_else(|| shell.variables.get("HOME"));
            match path {
                Some(path) => {
                    let target = shell.path(path);
                    match target.canonicalize() {
                        Ok(target) if target.is_dir() => {
                            shell.cwd = target;
                            ok(Vec::new())
                        }
                        Ok(_) => Err(format!("cd: {}: not a directory", path)),
                        Err(error) => Err(format!("cd: {path}: {error}")),
                    }
                }
                None => Err("cd: HOME is unset".into()),
            }
        }
        "echo" => {
            let (newline, start) = if args.get(1).is_some_and(|v| v == "-n") {
                (false, 2)
            } else {
                (true, 1)
            };
            let mut text = args[start..].join(" ");
            if newline {
                text.push('\n');
            }
            ok(text.into_bytes())
        }
        "command" => command::lookup(shell, args),
        "printf" => printf(&args[1..]),
        "cat" => cat(shell, args, io),
        "wc" => wc::wc(shell, args, io),
        "wait" => {
            if args.len() != 1 {
                return Err("wait: positional job IDs are unsupported".into());
            }
            let mut code = 0;
            for mut job in shell.jobs.drain(..) {
                code = job
                    .wait()
                    .map_err(|e| format!("wait: {e}"))?
                    .code()
                    .unwrap_or(1);
            }
            Ok((code, Vec::new(), Vec::new()))
        }
        "seq" => seq(shell, args, io),
        "mktemp" => mktemp(shell, args),
        "tr" => tr(shell, args, io),
        "head" | "tail" => head_tail(shell, args, io),
        "grep" => grep::grep(shell, args, io),
        "ls" => list(shell, args),
        "mkdir" => {
            let recursive = args.iter().any(|arg| arg == "-p");
            let paths: Vec<_> = args[1..]
                .iter()
                .filter(|arg| !arg.starts_with('-'))
                .collect();
            if paths.is_empty() {
                Err("mkdir: missing operand".into())
            } else {
                for path in paths {
                    let path = shell.path(path);
                    if recursive {
                        fs::create_dir_all(path)
                    } else {
                        fs::create_dir(path)
                    }
                    .map_err(|e| format!("mkdir: {e}"))?;
                }
                ok(Vec::new())
            }
        }
        "touch" => {
            if args.len() == 1 {
                Err("touch: missing operand".into())
            } else {
                for path in &args[1..] {
                    OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(shell.path(path))
                        .map_err(|e| format!("touch: {path}: {e}"))?;
                }
                ok(Vec::new())
            }
        }
        "rm" => remove(shell, args),
        "cp" | "mv" => copy_move(shell, args),
        "test" | "[" => test(shell, args),
        "sleep" => {
            let seconds = args
                .get(1)
                .ok_or("sleep: missing duration")
                .and_then(|v| v.parse::<f64>().map_err(|_| "sleep: invalid duration"));
            match seconds {
                Ok(seconds) if seconds >= 0.0 && seconds.is_finite() => {
                    std::thread::sleep(Duration::from_secs_f64(seconds));
                    ok(Vec::new())
                }
                _ => Err("sleep: invalid duration".into()),
            }
        }
        "env" => {
            let mut vars: Vec<_> = shell.variables.iter().collect();
            vars.sort_by_key(|(key, _)| *key);
            let text = vars
                .into_iter()
                .map(|(key, value)| format!("{key}={value}\n"))
                .collect::<String>();
            ok(text.into_bytes())
        }
        // Named variables print their values; any missing one fails the call.
        "printenv" => {
            let mut text = String::new();
            let mut missing = false;
            for name in &args[1..] {
                match shell.variables.get(name) {
                    Some(value) => text.push_str(&format!("{value}\n")),
                    None => missing = true,
                }
            }
            if args.len() == 1 {
                let mut vars: Vec<_> = shell.variables.iter().collect();
                vars.sort_by_key(|(key, _)| *key);
                text = vars
                    .into_iter()
                    .map(|(key, value)| format!("{key}={value}\n"))
                    .collect();
            }
            Ok((i32::from(missing), text.into_bytes(), Vec::new()))
        }
        "export" => {
            for arg in &args[1..] {
                if let Some((name, value)) = arg.split_once('=') {
                    shell.variables.set(name, value.into());
                } else if !shell.variables.contains(arg) {
                    shell.variables.set(arg, String::new());
                }
            }
            ok(Vec::new())
        }
        "bash" | "sh" => script(shell, args, io),
        _ => unreachable!(),
    }
}

fn ok(output: Vec<u8>) -> Outcome {
    Ok((0, output, Vec::new()))
}

/// Streams files or standard input to standard output.
fn cat(shell: &mut Shell, args: &[String], io: &Io) -> Outcome {
    let mut operands = Vec::new();
    let mut numbered = false;
    let mut positional = false;
    for arg in &args[1..] {
        match arg.as_str() {
            "--" if !positional => positional = true,
            "-n" | "--number" if !positional => numbered = true,
            path => operands.push(path),
        }
    }
    if operands.is_empty() {
        operands.push("-");
    }
    let mut numbering = numbered.then_some(CatNumbering {
        next_line: 1,
        at_line_start: true,
    });
    let mut stdout = &io.stdout;
    for operand in operands {
        let copied = if operand == "-" {
            copy_cat(&io.stdin, &mut stdout, &mut numbering)
        } else {
            let file =
                fs::File::open(shell.path(operand)).map_err(|e| format!("cat: {operand}: {e}"))?;
            copy_cat(&file, &mut stdout, &mut numbering)
        };
        match copied {
            Ok(()) => {}
            Err(error) if closed(&error) => {
                shell.broken_output = true;
                return Ok((1, Vec::new(), Vec::new()));
            }
            Err(error) => return Err(format!("cat: {error}")),
        }
    }
    if let Err(error) = stdout.flush() {
        if closed(&error) {
            shell.broken_output = true;
            return Ok((1, Vec::new(), Vec::new()));
        }
        return Err(format!("cat: {error}"));
    }
    ok(Vec::new())
}

struct CatNumbering {
    next_line: u64,
    at_line_start: bool,
}

fn copy_cat(
    mut input: impl io::Read,
    output: &mut impl Write,
    numbering: &mut Option<CatNumbering>,
) -> io::Result<()> {
    let Some(numbering) = numbering else {
        return io::copy(&mut input, output).map(|_| ());
    };
    let mut input = io::BufReader::new(input);
    let mut numbered = Vec::new();
    loop {
        let chunk = match input.fill_buf() {
            Ok(chunk) => chunk,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        if chunk.is_empty() {
            return Ok(());
        }
        numbered.clear();
        for line in chunk.split_inclusive(|byte| *byte == b'\n') {
            if numbering.at_line_start {
                write!(numbered, "{:>6}\t", numbering.next_line)?;
                numbering.next_line += 1;
            }
            numbered.extend_from_slice(line);
            numbering.at_line_start = line.ends_with(b"\n");
        }
        output.write_all(&numbered)?;
        let bytes = chunk.len();
        input.consume(bytes);
    }
}

/// Streams each number as it is formatted, so any range runs in constant
/// memory; a closed reader ends it as it ends `cat`.
fn seq(shell: &mut Shell, args: &[String], io: &Io) -> Outcome {
    let number = |text: &String| text.parse::<i64>().map_err(|_| "seq: invalid number");
    let (first, last) = match &args[1..] {
        [last] => (1, number(last)?),
        [first, last] => (number(first)?, number(last)?),
        _ => return Err("seq: expected LAST or FIRST LAST".into()),
    };
    let mut stdout = io::BufWriter::new(&io.stdout);
    let values: Box<dyn Iterator<Item = i64>> = if first <= last {
        Box::new(first..=last)
    } else {
        Box::new((last..=first).rev())
    };
    let written = values
        .map(|value| writeln!(stdout, "{value}"))
        .find(Result::is_err)
        .unwrap_or(Ok(()))
        .and_then(|()| stdout.flush());
    match written {
        Ok(()) => ok(Vec::new()),
        Err(error) if closed(&error) => {
            shell.broken_output = true;
            Ok((1, Vec::new(), Vec::new()))
        }
        Err(error) => Err(format!("seq: {error}")),
    }
}

/// Runs a script file in a fresh shell with its own positional arguments;
/// its state and `exit` do not reach the caller.
fn script(shell: &mut Shell, args: &[String], io: &Io) -> Outcome {
    let Some(path) = args.get(1) else {
        return Err(format!("{}: expected script path", args[0]));
    };
    let text =
        fs::read_to_string(shell.path(path)).map_err(|e| format!("{}: {path}: {e}", args[0]))?;
    let mut child = Shell::with(shell.cwd.clone(), Variables::clone(&shell.variables));
    // A fresh interpreter starts with PWD naming its actual directory.
    child.update_pwd();
    child.positional = args[2..].to_vec();
    child.arg_zero = path.clone();
    let status = child.run_script(&text, io);
    shell.broken_output |= child.broken_output;
    Ok((status, Vec::new(), Vec::new()))
}

fn test(shell: &Shell, args: &[String]) -> Outcome {
    let words = if args[0] == "[" {
        if args.last().map(String::as_str) != Some("]") {
            return Err("[: missing ]".into());
        }
        &args[1..args.len() - 1]
    } else {
        &args[1..]
    };
    let passed = match words {
        [] => false,
        [value] => !value.is_empty(),
        [flag, value] if flag == "-n" => !value.is_empty(),
        [flag, value] if flag == "-z" => value.is_empty(),
        [flag, path] if flag == "-e" => shell.path(path).exists(),
        [flag, path] if flag == "-f" => shell.path(path).is_file(),
        [flag, path] if flag == "-d" => shell.path(path).is_dir(),
        [left, op, right] if op == "=" || op == "==" => left == right,
        [left, op, right] if op == "!=" => left != right,
        [left, op, right] => {
            let compare: fn(&i64, &i64) -> bool = match op.as_str() {
                "-eq" => i64::eq,
                "-ne" => i64::ne,
                "-lt" => i64::lt,
                "-le" => i64::le,
                "-gt" => i64::gt,
                "-ge" => i64::ge,
                _ => return Err("test: unsupported expression".into()),
            };
            let integer = |text: &str| {
                text.parse::<i64>().map_err(|_| {
                    format!(
                        "{}: {text:?}: expected a signed 64-bit decimal integer",
                        args[0]
                    )
                })
            };
            compare(&integer(left)?, &integer(right)?)
        }
        _ => return Err("test: unsupported expression".into()),
    };
    Ok((if passed { 0 } else { 1 }, Vec::new(), Vec::new()))
}
