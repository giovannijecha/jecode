use super::*;
use input_process::CapturedInputs;
use std::sync::{Mutex, PoisonError};
use std::thread::JoinHandle;

type Assignments = Vec<(String, String)>;

/// Threads feeding here-documents. A background command can still be reading
/// when the shell's own work ends, and these threads die with the process.
static WRITERS: Mutex<Vec<JoinHandle<()>>> = Mutex::new(Vec::new());

/// Waits until every here-document has been read, or its reader has gone.
pub(super) fn join_writers() {
    let writers = std::mem::take(&mut *WRITERS.lock().unwrap_or_else(PoisonError::into_inner));
    for writer in writers {
        let _ = writer.join();
    }
}

impl Shell {
    pub(super) fn simple(&mut self, simple: &Simple, io: &Io) -> i32 {
        self.substitution.set(None);
        let (args, local_env, _inputs) = match self.prepare(simple, io) {
            Ok(prepared) => prepared,
            Err(error) => {
                io.report(&error);
                return 1;
            }
        };
        if let Err(error) = builtins::check_invocation(&args) {
            io.report(error);
            self.exit = Some(2);
            return 2;
        }
        let redirected;
        let io = if simple.redirects.is_empty() {
            io
        } else {
            match self.redirected(io, &simple.redirects) {
                Ok(local) => {
                    redirected = local;
                    &redirected
                }
                Err(error) => {
                    io.report(&error);
                    return 1;
                }
            }
        };
        if args.is_empty() {
            for (name, value) in local_env {
                self.variables.set(&name, value);
            }
            return self.substitution.get().unwrap_or(0);
        }
        if builtins::handles(&args) {
            // Assignments before a built-in last only for that command.
            let saved: Vec<_> = local_env
                .into_iter()
                .map(|(name, value)| {
                    let previous = self.variables.get(&name).map(str::to_owned);
                    self.variables.set(&name, value);
                    (name, previous)
                })
                .collect();
            let result = builtins::run(self, &args, io);
            for (name, previous) in saved.into_iter().rev() {
                match previous {
                    Some(value) => self.variables.set(&name, value),
                    None => self.variables.remove(&name),
                }
            }
            let (status, stdout, stderr) = match result {
                Ok(result) => result,
                Err(error) => {
                    io.report(&error);
                    return 1;
                }
            };
            // Commit the new PWD after restoring any temporary PWD assignment
            // on this command. A failed cd leaves both the directory and PWD alone.
            if args[0] == "cd" && status == 0 {
                self.update_pwd();
            }
            for (sink, data) in [(&io.stdout, stdout), (&io.stderr, stderr)] {
                if data.is_empty() {
                    continue;
                }
                match sink.write_all(&data) {
                    Ok(()) => {}
                    Err(error) if streams::closed(&error) => {
                        self.broken_output = true;
                        return 1;
                    }
                    Err(error) => {
                        io.report(&error.to_string());
                        return 1;
                    }
                }
            }
            return status;
        }
        self.external(&args, &local_env, io)
            .unwrap_or_else(|error| {
                io.report(&error);
                127
            })
    }

    /// Expands arguments and keeps any captured input files alive for the command.
    pub(super) fn prepare(
        &self,
        simple: &Simple,
        io: &Io,
    ) -> Result<(Vec<String>, Assignments, CapturedInputs), String> {
        let mut args = Vec::with_capacity(simple.arguments.len());
        let mut inputs = CapturedInputs::default();
        for argument in &simple.arguments {
            match argument {
                Argument::Word(word) => args.extend(self.fields(word, io)?),
                Argument::InputProcess(script) => args.push(inputs.capture(self, script, io)?),
            }
        }
        let count = args.iter().take_while(|arg| assignment(arg)).count();
        let local_env = args
            .drain(..count)
            .map(|arg| {
                let (name, value) = arg.split_once('=').unwrap();
                (name.to_owned(), value.to_owned())
            })
            .collect();
        Ok((args, local_env, inputs))
    }

    /// A redirection's path. As in Bash, a pattern may match one path; a
    /// redirection cannot open several.
    fn redirection_path(&self, word: &Word, io: &Io) -> Result<String, String> {
        let mut fields = self.fields(word, io)?;
        if fields.len() == 1 {
            return Ok(fields.remove(0));
        }
        Err(format!("{}: ambiguous redirect", fields.join(" ")))
    }

    /// Applies redirections in order to a copy of `io`.
    pub(super) fn redirected(&self, io: &Io, redirects: &[Redirect]) -> Result<Io, String> {
        let mut io = io.try_clone()?;
        for redirect in redirects {
            if redirect.mode == ">&2" {
                io.stdout = io.stderr.try_clone().map_err(|error| error.to_string())?;
                continue;
            }
            if redirect.mode == "2>&1" {
                io.stderr = io.stdout.try_clone().map_err(|error| error.to_string())?;
                continue;
            }
            if let Some(newline) = match redirect.mode {
                "<<" => Some(""),
                "<<<" => Some("\n"),
                _ => None,
            } {
                // A writer thread keeps a long body from filling the pipe
                // before the command starts reading.
                let (reader, mut writer) = io::pipe().map_err(|error| error.to_string())?;
                let text = format!("{}{newline}", self.text(&redirect.target, &io)?);
                let feeding = std::thread::spawn(move || {
                    let _ = io::Write::write_all(&mut writer, text.as_bytes());
                });
                let mut writers = WRITERS.lock().unwrap_or_else(PoisonError::into_inner);
                writers.retain(|writer| !writer.is_finished());
                writers.push(feeding);
                io.stdin = Source::Pipe(reader);
                continue;
            }
            let target = self.redirection_path(&redirect.target, &io)?;
            if redirect.mode == "<" {
                io.stdin = if target == "/dev/null" {
                    Source::Null
                } else {
                    let path = self.path(&target);
                    fs::File::open(&path)
                        .map(Source::File)
                        .map_err(|error| format!("{}: {error}", path.display()))?
                };
                continue;
            }
            let sink = if target == "/dev/null" {
                Sink::Null
            } else {
                let path = self.path(&target);
                OpenOptions::new()
                    .write(true)
                    .create(true)
                    .append(redirect.mode == ">>")
                    .truncate(redirect.mode == ">")
                    .open(&path)
                    .map(Sink::File)
                    .map_err(|error| format!("{}: {error}", path.display()))?
            };
            match redirect.stream {
                2 => io.stderr = sink,
                3 => {
                    io.stderr = sink.try_clone().map_err(|error| error.to_string())?;
                    io.stdout = sink;
                }
                _ => io.stdout = sink,
            }
        }
        Ok(io)
    }

    fn external(
        &mut self,
        args: &[String],
        local_env: &[(String, String)],
        io: &Io,
    ) -> Result<i32, String> {
        let mut command = self.program(args);
        self.attach(&mut command, io, local_env)?;
        // Only an external stage writing to a pipeline needs a relay. It lets
        // this shell observe an actual closed downstream pipe while preserving
        // the child's direct stdin and stderr attachments.
        let relay_sink = if matches!(&io.stdout, Sink::Pipe(_)) {
            command.stdout(Stdio::piped());
            Some(io.stdout.try_clone().map_err(|error| error.to_string())?)
        } else {
            None
        };
        let mut child = command
            .spawn()
            .map_err(|error| self.launch_error(&args[0], &error))?;
        drop(command);
        let relay = relay_sink.map(|sink| {
            let mut stdout = child.stdout.take().expect("piped external stdout");
            std::thread::spawn(move || {
                let mut writer = &sink;
                io::copy(&mut stdout, &mut writer)
            })
        });
        let status = child.wait();
        // EOF can arrive after the direct child exits if a descendant inherited
        // its stdout. The relay stays until that real writer closes.
        if let Some(result) = relay {
            match result.join().map_err(|_| "stdout relay panicked")? {
                Ok(_) => {}
                Err(error) if streams::closed(&error) => {
                    self.broken_output = true;
                    return Ok(1);
                }
                Err(error) => return Err(format!("stdout relay: {error}")),
            }
        }
        let status = status.map_err(|error| error.to_string())?;
        Ok(status.code().unwrap_or(1))
    }

    /// Gives a child process this shell's directory, variables and streams.
    pub(super) fn attach(
        &self,
        command: &mut Command,
        io: &Io,
        local_env: &[(String, String)],
    ) -> Result<(), String> {
        let stdio = || -> io::Result<(Stdio, Stdio, Stdio)> {
            Ok((io.stdin.stdio()?, io.stdout.stdio(1)?, io.stderr.stdio(2)?))
        };
        let (stdin, stdout, stderr) = stdio().map_err(|error| error.to_string())?;
        command
            .current_dir(&self.cwd)
            .stdin(stdin)
            .stdout(stdout)
            .stderr(stderr);
        for (name, value) in self.variables.iter() {
            command.env(name, value);
        }
        for (name, value) in local_env {
            command.env(name, value);
        }
        Ok(())
    }

    /// A missing program names what does exist, so the next call can use it
    /// instead of trying further unavailable programs.
    pub(super) fn launch_error(&self, name: &str, error: &io::Error) -> String {
        if error.kind() != io::ErrorKind::NotFound {
            return format!("{name}: {error}");
        }
        if cfg!(windows) && Path::new(name).extension().is_none() {
            let directories = self.variables.get("PATH").unwrap_or_default();
            for directory in std::env::split_paths(directories) {
                for script in [format!("{name}.cmd"), format!("{name}.bat")] {
                    if directory.join(&script).is_file() {
                        return format!("{name}: {error}; run the script as {script}");
                    }
                }
            }
        }
        format!(
            "{name}: {error}. Shell built-ins: {}; use the read, search and edit tools to view, find and change files",
            builtins::SUMMARY
        )
    }

    pub(super) fn program(&self, args: &[String]) -> Command {
        let name = Path::new(&args[0]);
        let executable = if !name.is_absolute() && name.components().count() > 1 {
            self.cwd.join(name)
        } else {
            name.to_path_buf()
        };
        let mut command = Command::new(executable);
        command.args(&args[1..]);
        command
    }
}
