# Command language

The `bash` tool requires [Full](../usage/MODES.md#full). It runs Jecode's own
small command interpreter, identically on Windows and Linux. It never starts
Git Bash, GNU Bash, `sh`, PowerShell or any other installed shell, and never
hands a script to one as a fallback.
The tool keeps the name `bash` because models know it.

Each call starts a fresh interpreter in the project directory. Changes made with
`cd`, assignments or `export` last only for that call. Programs that are not
built-in commands are launched directly by the operating system and must be
installed or present in the project.

The interpreter, including a script started with the `bash` or `sh` built-in,
initializes `PWD` to its actual working directory and passes it on to child
processes. A successful `cd` updates `PWD`; a failed `cd` leaves it
unchanged. `pwd` reports the working directory independently of assignments to
`PWD`. On Windows, both use ordinary drive or UNC paths when possible and keep
the `\\?\` prefix for paths that need it.

Pass `executable` to `bash` instead of `command` when a program needs exact
literal arguments or an interactive terminal; see
[Tools](../usage/TOOLS.md#commands).

## Syntax

- **Quoting and variables.** Single and double quotes, backslash escapes,
  `$NAME`, `${NAME}`, `${NAME-default}`, `${NAME:-default}`, `$?`, `$$`, `$!`,
  `$0`–`$9` and `$@`. Braced expansions accept only variable names and the two
  literal default forms shown here. `"$@"` expands to one word per positional
  argument.
- **Command substitution.** `$(command)` runs in a separate interpreter and
  captures up to 1 MiB of UTF-8 output, with trailing newlines removed. In an
  assignment-only command such as `x=$(command)`, `$?` is the substituted
  command's status.
- **Input process substitution.** Pass `<(command)` as a separate argument,
  such as `cat <(printf '%s\n' ready)`. The interpreter captures the command's
  standard output in a temporary file and passes its path to the consumer.
  It removes the file after the consumer finishes. The consumer determines the
  enclosing command's exit status. The command finishes before the consumer
  starts, so it must not run indefinitely. `>(command)` and redirections such
  as `< <(command)` are unsupported; pipe the command instead.
- **Lists and pipelines.** `;` and newlines, `&&`, `||`, pipelines with `|` and
  background commands with `&`. A newline or comment after `&&`, `||` or `|`
  continues the command. Pipeline stages run concurrently, each in its own
  subshell. `wait` waits for background jobs started in the same call.
- **Per-command variables.** `NAME=value command` sets `NAME` for that command
  only, including built-ins, pipeline stages and background jobs.
- **Redirection.** `<`, `>`, `>>`, `2>`, `2>>`, `>&2`, `2>&1`, `&>` and `&>>`.
  Here-documents (`<<WORD`, `<<-WORD`) and here-strings (`<<< WORD`) feed
  standard input. A quoted here-document delimiter keeps its body literal;
  an unquoted delimiter expands variables and command substitutions. A descriptor
  number counts only directly before `>`, so `echo 1 > file` writes `1`. `/dev/null`
  works on every platform. A redirection alone, such as `> file`, creates or
  truncates the file. The shell does not exit until a background command has read
  its here-document or closed its standard input.
- **Control flow.** `if … then … elif … else … fi`, `for NAME in WORDS; do …;
  done`, `for ((NAME=START; NAME<LIMIT; NAME++)); do …; done`, `while` and
  `until` loops, and `( … )` subshells. They nest, accept redirections after
  their closing word (`done > file`) and work in `&&`/`||` lists and pipelines.
- **Brace groups.** `{ command; }` groups commands in the current interpreter.
  Separate the last command from `}` with a semicolon or newline. The whole
  group accepts redirections and can be a stage in a pipeline.
- **Leaving loops.** `break` leaves the innermost enclosing `for`, `while` or
  `until` loop; `break N`, with N a positive decimal integer, leaves N loops,
  and a count above the number of enclosing loops leaves the outermost. Nothing
  else in the left loops runs, including the rest of an `&&`/`||` list or `if`;
  a `break` in a `while` or `until` condition leaves that loop. `break` succeeds
  with status 0, so the loop's status is 0. Subshells, pipeline stages, command
  substitutions and background commands are separate shells: a `break` there
  cannot leave the caller's loop. Outside a loop of its own shell, with a count
  that is not a positive integer, or with more than one argument, `break` writes
  an error, returns status 1 and leaves no loop. `continue` is not supported.
- **Braces.** `{}` and braces without a comma or `..` are ordinary characters,
  so `find . -exec cmd {} \;` and `HEAD@{1}` work.
- **Path patterns.** Unquoted `*`, `?` and bracket classes expand to matching
  paths. A pattern without matches stays literal; quoted patterns stay literal.
  A redirection target may be a pattern that matches one path; several matches
  are an `ambiguous redirect` error. Here-strings are not expanded as patterns.

On Windows, variable names are case-insensitive like the environment, so `$PATH`
reads `Path`.

Quote Windows paths passed through `bash`. Outside quotes a backslash escapes
the next character, so `C:\Users\me\run.ps1` reaches the program as
`C:Usersmerun.ps1`. Single quotes keep every backslash, so `'\\server\share'`
stays intact. In double quotes a backslash escapes only `$`, `"`, `\` and a
newline, so `"\\server\share"` loses one leading backslash. For example, launch
a PowerShell script in Windows Terminal with:

```text
wt.exe -w new powershell.exe -NoProfile -File 'C:\Users\me\check dir\run.ps1' -Work 'C:\Users\me\check dir\out'
```

Launchers can apply their own argument parsing. A successful `wt.exe` exit
does not establish that the child script succeeded; check the child's result.

## Built-in commands

`pwd`, `cd`, `echo`, `printf`, `cat`, `ls`, `mkdir`, `cp`, `mv`, `rm`, `touch`,
`command -v`, `test` and `[`, `sleep`, `env`, `printenv`, `export`, `set -e` and `set +e`,
`wc -l`, `wc -c`, `seq`, `tr -d`, `head`, `tail`, `grep`, `mktemp`, `wait`, `true`, `false`,
`:`, `break` and `exit`.

Built-ins support only the options they implement; for example, `tr` supports
only `-d`. A few behaviors to know:

- `wc` accepts one of `-l` (newline count) or `-c` (byte count), files or standard
  input, and a total for multiple files. `-` reads standard input; `--` ends the
  options, which may otherwise follow filenames. It counts in chunks without
  loading whole files.
- `bash PATH [ARGS]` and `sh PATH [ARGS]` run a script with this same
  interpreter, in a fresh state with its own positional arguments.
- `command -v [--] [NAME ...]` prints each built-in name or executable path it
  finds, in argument order, skipping missing names. `--` ends option parsing.
  For example, `command -v -- missing-fixture-tool printf` prints only `printf`
  and exits with `0` if the first name is missing. Exit status is `1` only
  when names were supplied and none were found. On Linux, lookup checks execute
  access for the current user without running the candidate. It skips inaccessible
  files and continues searching `PATH`.
- `cat -n` and `cat --number` number lines, continuing across all inputs in the call.
- `set -e` stops on unhandled failures. It ignores a failure that a later `&&`
  or `||` handles, including failures inside a group or loop on its left.
  `set +e` disables this behavior; `set` with no arguments leaves it unchanged.
  Other options (including `set -euo pipefail`) and extra arguments are errors.
  If the parser can tell the invocation is invalid, nothing in that script
  runs. If expansion reveals the error at runtime, the current interpreter
  exits with status `2`, even on the left of `||` or in a condition.
- `ls -d` and `ls --directory` list directory operands themselves. Combine `-d`
  with `-l` to see metadata for those operands. Other letters in a combined
  option such as `-lah` do not change the listing. `--` ends option parsing:
  `ls -l -- -executable regular` treats both names as paths.
- `ls -l` separates four fields with tabs: type (`file`, `directory`, `link`
  or `other`), octal permissions on Unix or the read-only attribute on Windows,
  size in bytes and name. For example, a three-byte file named `regular`
  might appear as follows on Unix and Windows, respectively:

  ```text
  file	mode=0644	3	regular
  file	readonly=false	3	regular
  ```
- `cp` and `mv` accept multiple sources when the destination is an existing
  directory. `cp -r`, `-R`, `-a` and combinations such as `-rf` copy directories.
  The archive flags select the same recursive copy as `-r`. Use `cp -n` or
  `cp --no-clobber` to keep existing destination files, including in a recursive
  copy or a copy with multiple sources.
  `cp -r source/. destination/` copies the contents into an existing
  destination. `cp -r` refuses to copy a directory into itself.
- `cp`, `mv`, `rm`, `mkdir`, `touch` and `mktemp` reject unsupported options
  and empty operands before changing any files. Use `--` before names starting with `-`.
  `mv` accepts only `-f` and `--force`, not `-n` or `--no-clobber`.
  `rm` accepts `-r`, `-R`, `-f`, `-rf` and `-fr`; it cannot prompt for confirmation.
  Directories require recursive removal. `rm` rejects roots and paths ending in
  `.` or `..`; `-f` ignores missing paths, not other errors. On Linux, removing
  a directory symlink with `rm -r link/` removes the link, not its target.
  `mkdir` supports `-p`; `touch` takes paths only.
- `mv` falls back to copy and delete when moving across volumes.
- `mktemp` accepts `-d` and a template ending in at least six `X` characters,
  and never replaces an existing path.
- `head` and `tail` select lines with `-n N` or `-N`. `head -n -N` omits
  the last N lines, and `head -c N` selects the first N bytes.
  `tail -n +N` starts at line N.
- `grep` supports basic and extended regular expressions, fixed strings, common
  selection and context options, and recursive file search. Perl regular
  expressions (`-P`) are unsupported.
- `grep` prints the original bytes of a line, in any encoding, except for its
  line ending: carriage returns before the newline are neither matched nor
  printed.
- `grep -r` follows a link named as an operand and skips links and junctions
  met during the walk; `-R` follows them too and stops at loops. `--include`,
  `--exclude` and `--exclude-dir` also apply to operands other than standard
  input, and the last matching `--include` or `--exclude` wins.
- `grep` treats input holding a NUL byte as binary: a NUL also ends a line, and
  the search stops at the first match, reporting only that the file matches.
  `-a` or `--binary-files=text` searches it as text; `-I` or
  `--binary-files=without-match` treats it as not matching.

### `test` and `[`

Use `test EXPRESSION` or `[ EXPRESSION ]`, with `]` as a separate final
argument. Both support:

- **Strings:** `STRING` or `-n STRING` tests for a nonempty string, and
  `-z STRING` tests for an empty one. `LEFT = RIGHT` and `LEFT == RIGHT` test
  for equal strings; `LEFT != RIGHT` tests for different strings.
- **Files:** `-e PATH` tests whether a path exists, `-f PATH` whether it is a
  regular file, and `-d PATH` whether it is a directory.
- **Integers:** `LEFT OP RIGHT`, where `OP` is `-eq` (equal), `-ne` (not equal),
  `-lt` (less than), `-le` (less than or equal), `-gt` (greater than), or `-ge`
  (greater than or equal). Operands must be signed 64-bit decimal integers.
  A leading `+` or `-` and leading zeros are allowed. Whitespace, base prefixes
  and arithmetic expressions are not accepted in an operand.
- **Negation:** `! EXPRESSION` inverts any of the forms above. Each leading
  `!` toggles the result, but a binary operator in the middle of a three-word
  expression takes precedence. For example, `! = !` compares two strings.

An empty expression is false. Both commands return status `0` for true and
`1` for false. Invalid operands, unsupported operators and a missing `]`
return status `2` and write a diagnostic to standard error, so a malformed
test is distinguishable from a false one. The diagnostic for an unsupported
operator or expression lists the supported forms.

Check the previous command's exit status in the same `bash` tool call:

```text
false
test "$?" -eq 1 && echo 'Got status 1'
```

This prints `Got status 1` and returns status `0`.

## Not supported

The interpreter is deliberately small. It does not do unquoted word splitting,
brace expansion, functions, aliases, arrays, traps, arithmetic expansion
(`$((...))`), backtick substitution or interactive job control. Pipeline
negation with a bare `!` and a bare `continue` in command position are not
supported. This does not affect `test !`, `[ ! ... ]` or arguments containing
those words. Use `$(cat <file)` instead of Bash's `$(<file)` shorthand.

The interpreter parses the entire script before running any command, including
scripts inside substitutions and expansions in unquoted here-documents.
Substitutions and compound commands each support up to 32 levels of nesting.
Excess nesting, unsupported syntax and unbalanced quotes stop that script with status `2`.
Single-quoted or escaped syntax stays literal; double quotes still allow `$`
expansions. When a task needs a feature outside this language, the model can
call an installed interpreter explicitly through `bash` with `executable`, for
example `python` or `pwsh`.
