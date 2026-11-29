use super::super::streams::Source;
use super::*;
use std::io::{Read, Seek, SeekFrom};

/// `tr -d`, streaming standard input to standard output.
pub(super) fn tr(shell: &mut Shell, args: &[String], io: &Io) -> Outcome {
    if args.len() != 3 || args[1] != "-d" {
        return Err("tr: only -d CHARACTERS is supported".into());
    }
    let pattern = args[2]
        .replace("\\n", "\n")
        .replace("\\r", "\r")
        .replace("\\t", "\t");
    let delete = pattern.as_bytes();
    let mut reader = &io.stdin;
    let mut writer = &io.stdout;
    let mut buffer = [0u8; 8192];
    loop {
        let count = reader
            .read(&mut buffer)
            .map_err(|error| format!("tr: {error}"))?;
        if count == 0 {
            break;
        }
        let filtered: Vec<u8> = buffer[..count]
            .iter()
            .copied()
            .filter(|byte| !delete.contains(byte))
            .collect();
        match writer.write_all(&filtered) {
            Ok(()) => {}
            Err(error) if closed(&error) => {
                shell.broken_output = true;
                return Ok((1, Vec::new(), Vec::new()));
            }
            Err(error) => return Err(format!("tr: {error}")),
        }
    }
    if let Err(error) = writer.flush() {
        if closed(&error) {
            shell.broken_output = true;
            return Ok((1, Vec::new(), Vec::new()));
        }
        return Err(format!("tr: {error}"));
    }
    ok(Vec::new())
}

/// Select lines with `-n N` or `-N`, or bytes with `head -c N`.
/// `head -n -N` excludes the last N lines. `tail -n +N` starts at line N.
/// All selections preserve the input bytes.
pub(super) fn head_tail(shell: &mut Shell, args: &[String], io: &Io) -> Outcome {
    let name = args[0].as_str();
    let head = name == "head";
    let mut count = None;
    let mut byte_count = false;
    let mut operands = Vec::new();
    let mut rest = args[1..].iter();
    while let Some(arg) = rest.next() {
        if arg == "-n" || (head && arg == "-c") {
            let value = rest.next().ok_or(format!("{name}: {arg} needs a number"))?;
            count = Some(value.as_str());
            byte_count = arg == "-c";
        } else if let Some(value) = arg.strip_prefix("-n") {
            count = Some(value);
            byte_count = false;
        } else if head && let Some(value) = arg.strip_prefix("-c") {
            count = Some(value);
            byte_count = true;
        } else if arg.len() > 1
            && arg.starts_with('-')
            && arg[1..].bytes().all(|byte| byte.is_ascii_digit())
        {
            count = Some(&arg[1..]);
            byte_count = false;
        } else if arg.starts_with('-') && arg != "-" {
            return Err(format!(
                "{name}: only -n N, -N{} and file operands are supported",
                if head { ", -n -N, -c N" } else { ", -n +N" }
            ));
        } else {
            operands.push(arg.as_str());
        }
    }
    let count = count.unwrap_or("10");
    let (selection, digits) = match (head, byte_count, count.bytes().next()) {
        (true, false, Some(b'-')) if count[1..].bytes().all(|digit| digit.is_ascii_digit()) => {
            (LineSelection::ExceptLast, &count[1..])
        }
        (true, _, _) => (LineSelection::First, count),
        (false, _, Some(b'+')) => (LineSelection::From, &count[1..]),
        _ => (LineSelection::Last, count),
    };
    let number: usize = digits.parse().map_err(|_| {
        let unit = if byte_count { "byte" } else { "line" };
        format!("{name}: invalid {unit} count: {count}")
    })?;
    if operands.is_empty() {
        operands.push("-");
    }
    let mut writer = &io.stdout;
    let mut errors = String::new();
    let mut copy = || -> io::Result<()> {
        let mut first = true;
        for operand in &operands {
            let file = match *operand {
                "-" => None,
                path => match fs::File::open(shell.path(path)) {
                    Ok(file) => Some(file),
                    Err(error) => {
                        errors.push_str(&format!("{name}: {operand}: {error}\n"));
                        continue;
                    }
                },
            };
            if operands.len() > 1 {
                let gap = if first { "" } else { "\n" };
                writeln!(writer, "{gap}==> {operand} <==")?;
            }
            first = false;
            let source: Box<dyn Read + '_> = match &file {
                Some(file) => Box::new(file),
                None => Box::new(&io.stdin),
            };
            let mut unread = 0;
            let result = if byte_count {
                io::copy(&mut source.take(number as u64), &mut writer).map(|_| ())
            } else {
                let mut lines = io::BufReader::new(source);
                let result = select(&mut lines, &mut writer, selection, number);
                unread = lines.buffer().len() as i64;
                result
            };
            match result {
                Err(error) if !closed(&error) => {
                    errors.push_str(&format!("{name}: {operand}: {error}\n"));
                }
                result => result?,
            }
            // The next command on this standard input reads what was not selected.
            // A pipe opened as a file cannot seek and keeps nothing, as in GNU head.
            if unread > 0
                && file.is_none()
                && let Source::File(input) = &io.stdin
            {
                let _ = (&*input).seek(SeekFrom::Current(-unread));
            }
        }
        writer.flush()
    };
    match copy() {
        Ok(()) => Ok((
            i32::from(!errors.is_empty()),
            Vec::new(),
            errors.into_bytes(),
        )),
        Err(error) if closed(&error) => {
            shell.broken_output = true;
            Ok((1, Vec::new(), Vec::new()))
        }
        Err(error) => Err(format!("{name}: {error}")),
    }
}

#[derive(Clone, Copy)]
enum LineSelection {
    First,
    ExceptLast,
    Last,
    From,
}

fn select(
    lines: &mut dyn io::BufRead,
    writer: &mut dyn Write,
    selection: LineSelection,
    number: usize,
) -> io::Result<()> {
    let mut line = Vec::new();
    let mut kept = std::collections::VecDeque::<Vec<u8>>::new();
    let mut seen = 0usize;
    loop {
        if matches!(selection, LineSelection::First) && seen == number {
            return Ok(());
        }
        line.clear();
        if lines.read_until(b'\n', &mut line)? == 0 {
            break;
        }
        seen += 1;
        match selection {
            LineSelection::First => writer.write_all(&line)?,
            LineSelection::From if seen >= number.max(1) => writer.write_all(&line)?,
            LineSelection::ExceptLast if number == 0 => writer.write_all(&line)?,
            LineSelection::Last | LineSelection::ExceptLast if number > 0 => {
                if kept.len() == number {
                    let oldest = kept.pop_front().unwrap();
                    if matches!(selection, LineSelection::ExceptLast) {
                        writer.write_all(&oldest)?;
                    }
                }
                kept.push_back(line.clone());
            }
            _ => {}
        }
    }
    if matches!(selection, LineSelection::Last) {
        for line in kept {
            writer.write_all(&line)?;
        }
    }
    Ok(())
}
