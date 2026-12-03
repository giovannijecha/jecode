use super::super::Shell;

/// Shown when an expression has no supported form, so the caller can rewrite it.
const SUPPORTED: &str = "supported: STRING, -n STRING, -z STRING, -e PATH, -f PATH, -d PATH, \
     LEFT = RIGHT, LEFT == RIGHT, LEFT != RIGHT, LEFT -eq|-ne|-lt|-le|-gt|-ge RIGHT, ! EXPRESSION";

/// Runs `test` or `[`. Status 0 is true, 1 false and 2 an error, so a script
/// can tell a malformed expression from a false one.
pub(super) fn test(shell: &Shell, args: &[String]) -> super::Outcome {
    let name = &args[0];
    let result = if name == "[" {
        match args[1..].split_last() {
            Some((last, words)) if last == "]" => evaluate(shell, words),
            _ => Err("missing ]".into()),
        }
    } else {
        evaluate(shell, &args[1..])
    };
    Ok(match result {
        Ok(passed) => (if passed { 0 } else { 1 }, Vec::new(), Vec::new()),
        Err(message) => (
            2,
            Vec::new(),
            format!("shell: {name}: {message}\n").into_bytes(),
        ),
    })
}

fn evaluate(shell: &Shell, mut words: &[String]) -> Result<bool, String> {
    let mut negated = false;
    let passed = loop {
        match words {
            [] => break false,
            [value] => break !value.is_empty(),
            // A binary operator in the middle takes precedence over a leading `!`.
            [left, op, right] if binary(op) => break compare(left, op, right)?,
            [bang, rest @ ..] if bang == "!" => {
                negated = !negated;
                words = rest;
            }
            [flag, operand] => break unary(shell, flag, operand)?,
            [_, op, _] => return Err(format!("{op}: unsupported operator; {SUPPORTED}")),
            _ => return Err(format!("unsupported expression; {SUPPORTED}")),
        }
    };
    Ok(passed ^ negated)
}

fn unary(shell: &Shell, flag: &str, operand: &str) -> Result<bool, String> {
    Ok(match flag {
        "-n" => !operand.is_empty(),
        "-z" => operand.is_empty(),
        "-e" => shell.path(operand).exists(),
        "-f" => shell.path(operand).is_file(),
        "-d" => shell.path(operand).is_dir(),
        _ => return Err(format!("{flag}: unsupported operator; {SUPPORTED}")),
    })
}

fn binary(op: &str) -> bool {
    matches!(
        op,
        "=" | "==" | "!=" | "-eq" | "-ne" | "-lt" | "-le" | "-gt" | "-ge"
    )
}

fn compare(left: &str, op: &str, right: &str) -> Result<bool, String> {
    let ordering = match op {
        "=" | "==" => return Ok(left == right),
        "!=" => return Ok(left != right),
        _ => integer(left)?.cmp(&integer(right)?),
    };
    Ok(match op {
        "-eq" => ordering.is_eq(),
        "-ne" => ordering.is_ne(),
        "-lt" => ordering.is_lt(),
        "-le" => ordering.is_le(),
        "-gt" => ordering.is_gt(),
        _ => ordering.is_ge(),
    })
}

fn integer(text: &str) -> Result<i64, String> {
    text.parse()
        .map_err(|_| format!("{text:?}: expected a signed 64-bit decimal integer"))
}
