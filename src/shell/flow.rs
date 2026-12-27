use super::*;
use parser::{AndOr, Item};

impl Shell {
    pub(super) fn run_list(&mut self, list: &List, io: &Io) -> i32 {
        for item in list {
            if self.stopped() {
                break;
            }
            if let Some(source) = &item.background {
                self.status = self.background(item, source, io);
            } else {
                self.and_or(&item.and_or, io);
            }
        }
        self.status
    }

    fn and_or(&mut self, and_or: &AndOr, io: &Io) {
        self.status = self.and_or_member(&and_or.first, and_or.rest.is_empty(), io);
        let mut ran_last = and_or.rest.is_empty();
        for (index, (op, pipeline)) in and_or.rest.iter().enumerate() {
            if self.stopped() {
                return;
            }
            ran_last = (*op == "&&") == (self.status == 0);
            if ran_last {
                ran_last = index + 1 == and_or.rest.len();
                self.status = self.and_or_member(pipeline, ran_last, io);
            }
        }
        // `set -e` ignores failures that a later `&&`/`||` handles.
        if self.stop_on_error
            && self.conditions == 0
            && ran_last
            && self.status != 0
            && self.exit.is_none()
        {
            self.exit = Some(self.status);
        }
    }

    /// As in Bash, `set -e` ignores failures anywhere inside a member that a
    /// later `&&`/`||` handles, including commands in a group or loop.
    fn and_or_member(&mut self, stages: &[Node], last: bool, io: &Io) -> i32 {
        if last {
            return self.pipeline(stages, io);
        }
        self.conditions += 1;
        let status = self.pipeline(stages, io);
        self.conditions -= 1;
        status
    }

    /// Whether the rest of the current list must not run: `exit`, a closed
    /// output, or a `break` that enclosing loops have not consumed yet.
    fn stopped(&self) -> bool {
        self.exit.is_some() || self.broken_output || self.breaking > 0
    }

    /// After one pass of a loop: whether it ends. A pending `break` ends it
    /// and leaves any remaining levels to the enclosing loops.
    fn loop_ends(&mut self) -> bool {
        if self.breaking > 0 {
            self.breaking -= 1;
            return true;
        }
        self.exit.is_some() || self.broken_output
    }

    /// Runs a loop with this scope's loop depth raised for `break`.
    fn in_loop(&mut self, run: impl FnOnce(&mut Self) -> i32) -> i32 {
        self.loops += 1;
        let status = run(self);
        self.loops -= 1;
        status
    }

    fn pipeline(&mut self, stages: &[Node], io: &Io) -> i32 {
        if let [only] = stages {
            return self.node(only, io);
        }
        match self.streaming_pipeline(stages, io) {
            Ok((status, broken_output)) => {
                self.broken_output |= broken_output;
                status
            }
            Err(error) => {
                io.report(&error);
                1
            }
        }
    }

    /// Runs every stage concurrently in its own subshell, connected by pipes.
    fn streaming_pipeline(&self, stages: &[Node], io: &Io) -> Result<(i32, bool), String> {
        std::thread::scope(|scope| {
            let mut handles = Vec::new();
            let mut upstream = None;
            for (index, stage) in stages.iter().enumerate() {
                let stdin = match upstream.take() {
                    Some(reader) => Source::Pipe(reader),
                    None => io.stdin.try_clone().map_err(|error| error.to_string())?,
                };
                let stdout = if index + 1 == stages.len() {
                    io.stdout.try_clone().map_err(|error| error.to_string())?
                } else {
                    let (reader, writer) = std::io::pipe().map_err(|error| error.to_string())?;
                    upstream = Some(reader);
                    Sink::Pipe(writer)
                };
                let stage_io = Io {
                    stdin,
                    stdout,
                    stderr: io.stderr.try_clone().map_err(|error| error.to_string())?,
                };
                let mut shell = self.fork();
                handles.push(scope.spawn(move || {
                    let status = shell.node(stage, &stage_io);
                    (shell.exit.unwrap_or(status), shell.broken_output)
                }));
            }
            let mut last = (0, false);
            for handle in handles {
                last = handle.join().unwrap_or((1, false));
            }
            Ok(last)
        })
    }

    pub(super) fn node(&mut self, node: &Node, io: &Io) -> i32 {
        let (compound, redirects) = match node {
            Node::Simple(simple) => return self.simple(simple, io),
            Node::Compound(compound, redirects) => (compound, redirects),
        };
        let redirected;
        let io = if redirects.is_empty() {
            io
        } else {
            match self.redirected(io, redirects) {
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
        match compound {
            Compound::For { name, values, body } => {
                self.in_loop(|shell| shell.for_loop(name, values, body, io))
            }
            Compound::CountedFor {
                init,
                name,
                limit,
                increment,
                body,
            } => self.in_loop(|shell| shell.counted_for([init, name, limit, increment], body, io)),
            Compound::Loop {
                until,
                condition,
                body,
            } => self.in_loop(|shell| {
                let mut last = 0;
                loop {
                    let status = shell.condition(condition, io);
                    if shell.broken_output {
                        return status;
                    }
                    // A break in the condition belongs to this loop too.
                    if shell.breaking > 0 {
                        shell.loop_ends();
                        return status;
                    }
                    if shell.exit.is_some() || (status == 0) == *until {
                        break;
                    }
                    last = shell.body(body, io);
                    if shell.loop_ends() {
                        break;
                    }
                }
                last
            }),
            Compound::If {
                branches,
                otherwise,
            } => {
                for (condition, body) in branches {
                    let status = self.condition(condition, io);
                    if self.stopped() {
                        return status;
                    }
                    if status == 0 {
                        return self.body(body, io);
                    }
                }
                otherwise.as_ref().map_or(0, |body| self.body(body, io))
            }
            Compound::Group(body) => self.run_list(body, io),
            Compound::Subshell(list) => {
                let mut shell = self.fork();
                let status = shell.run_list(list, io);
                self.broken_output |= shell.broken_output;
                shell.exit.unwrap_or(status)
            }
        }
    }

    fn condition(&mut self, list: &List, io: &Io) -> i32 {
        self.conditions += 1;
        let status = self.run_list(list, io);
        self.conditions -= 1;
        status
    }

    fn body(&mut self, list: &List, io: &Io) -> i32 {
        if list.is_empty() {
            return 0;
        }
        self.run_list(list, io)
    }

    fn for_loop(&mut self, name: &Word, values: &[Word], body: &List, io: &Io) -> i32 {
        let expanded = self
            .expand(name, io)
            .and_then(|name| Ok((name, self.words(values, io)?)));
        let (name, values) = match expanded {
            Ok(expanded) => expanded,
            Err(error) => {
                io.report(&error);
                return 1;
            }
        };
        if !assignment(&format!("{name}=")) {
            io.report("for: invalid variable name");
            return 2;
        }
        let mut status = 0;
        for value in values {
            self.variables.set(&name, value);
            status = self.body(body, io);
            if self.loop_ends() {
                break;
            }
        }
        status
    }

    fn counted_for(&mut self, header: [&Word; 4], body: &List, io: &Io) -> i32 {
        let [init, name, limit, increment] = header.map(|word| self.expand(word, io));
        let parsed = (|| {
            let init = init.ok()?;
            let (variable, start) = init.split_once('=')?;
            let start = start.parse::<i64>().ok()?;
            let limit = limit.ok()?.parse::<i64>().ok()?;
            (assignment(&init)
                && name.ok()? == variable
                && increment.ok()? == format!("{variable}++"))
            .then(|| (variable.to_owned(), start, limit))
        })();
        let Some((name, start, limit)) = parsed else {
            io.report(parser::COUNTED_FOR);
            return 2;
        };
        // Like while and until, a long loop ends by its own condition or by
        // the command's timeout or cancellation, never by a count.
        let mut status = 0;
        for value in start..limit {
            self.variables.set(&name, value.to_string());
            status = self.body(body, io);
            if self.loop_ends() {
                break;
            }
        }
        status
    }

    fn background(&mut self, item: &Item, source: &str, io: &Io) -> i32 {
        let base = match io.stdout.try_clone().and_then(|stdout| {
            Ok(Io {
                stdin: Source::Null,
                stdout,
                stderr: io.stderr.try_clone()?,
            })
        }) {
            Ok(base) => base,
            Err(error) => {
                io.report(&error.to_string());
                return 1;
            }
        };
        let command = match (&item.and_or.rest[..], &item.and_or.first[..]) {
            ([], [Node::Simple(simple)])
                if simple
                    .arguments
                    .iter()
                    .all(|argument| matches!(argument, Argument::Word(_))) =>
            {
                self.background_simple(simple, &base)
            }
            _ => self.subshell_command(source, &base).map(Some),
        };
        let mut command = match command {
            Ok(Some(command)) => command,
            Ok(None) => return 0,
            Err(error) => {
                io.report(&error);
                return 1;
            }
        };
        match command.spawn() {
            Ok(child) => {
                self.last_background = Some(child.id());
                self.jobs.push(child);
                0
            }
            Err(error) => {
                io.report(&self.launch_error(&command.get_program().to_string_lossy(), &error));
                127
            }
        }
    }

    /// A lone simple command starts directly, so `$!` names the program.
    fn background_simple(&self, simple: &Simple, io: &Io) -> Result<Option<Command>, String> {
        let (args, local_env, _inputs) = self.prepare(simple, io)?;
        if args.is_empty() {
            return Ok(None);
        }
        let mut command = if builtins::is_builtin(&args[0]) {
            let mut command = Command::new(executable()?);
            command.args([ENTRY, "-c", &script_args(&args)]);
            command
        } else {
            self.program(&args)
        };
        // Let the child reject an invalid expanded `set` without the parent
        // opening redirections first. Its exit status is available from `wait`.
        let redirected;
        let io = if builtins::check_invocation(&args).is_ok() {
            redirected = self.redirected(io, &simple.redirects)?;
            &redirected
        } else {
            io
        };
        self.attach(&mut command, io, &local_env)?;
        Ok(Some(command))
    }

    /// Runs source in a child interpreter with the current shell environment.
    pub(super) fn subshell_command(&self, source: &str, io: &Io) -> Result<Command, String> {
        let script = if self.stop_on_error {
            format!("set -e\n{source}")
        } else {
            source.to_owned()
        };
        let mut command = Command::new(executable()?);
        command
            .args([ENTRY, "-c", &script, &self.arg_zero])
            .args(&self.positional);
        self.attach(&mut command, io, &[])?;
        Ok(command)
    }
}

fn shell_quote(word: &str) -> String {
    format!("'{}'", word.replace('\'', "'\\''"))
}

fn script_args(args: &[String]) -> String {
    args.iter()
        .map(|arg| shell_quote(arg))
        .collect::<Vec<_>>()
        .join(" ")
}
