use crate::{
    cancel::Cancellation,
    json::Value,
    redact::{BYTE_MARKER, Redactor},
    tools::{OUTPUT_LIMIT, optional_number},
};
use std::fs::File;
use std::io::{BufRead, BufReader, Cursor, Read, Seek, SeekFrom};
use std::iter::Peekable;
use std::ops::Range;
use std::path::Path;

pub(crate) fn read_page(
    path: &Path,
    arguments: &Value,
    cancellation: &Cancellation,
    redactor: &Redactor,
) -> Result<Value, String> {
    let file = File::open(path).map_err(|error| format!("Could not open file: {error}"))?;
    read_page_file(file, arguments, cancellation, redactor)
}

pub(crate) fn read_page_file(
    file: File,
    arguments: &Value,
    cancellation: &Cancellation,
    redactor: &Redactor,
) -> Result<Value, String> {
    let metadata = file.metadata().map_err(|error| error.to_string())?;
    if !metadata.is_file() {
        return Err("The path must refer to a regular file".into());
    }
    read_source(BufReader::new(file), arguments, cancellation, redactor)
}

pub(crate) fn read_text_page(
    text: &str,
    arguments: &Value,
    cancellation: &Cancellation,
    redactor: &Redactor,
) -> Result<Value, String> {
    read_source(
        BufReader::new(Cursor::new(text.as_bytes())),
        arguments,
        cancellation,
        redactor,
    )
}

fn skip_line(reader: &mut impl BufRead, cancellation: &Cancellation) -> Result<bool, String> {
    let mut skipped = 0usize;
    loop {
        if cancellation.requested() {
            return Err("Operation cancelled".into());
        }
        let buffer = reader.fill_buf().map_err(|error| error.to_string())?;
        if buffer.is_empty() {
            return Ok(skipped > 0);
        }
        if let Some(pos) = buffer.iter().position(|byte| *byte == b'\n') {
            reader.consume(pos + 1);
            return Ok(true);
        }
        let len = buffer.len();
        skipped += len;
        reader.consume(len);
    }
}

/// Advances `byte_offset` bytes within the current line, rejecting offsets that
/// cross a newline, pass EOF or land inside a multi-byte UTF-8 character.
fn seek_within_line(
    reader: &mut impl BufRead,
    byte_offset: u64,
    cancellation: &Cancellation,
) -> Result<(), String> {
    let mut remaining = byte_offset;
    while remaining > 0 {
        if cancellation.requested() {
            return Err("Operation cancelled".into());
        }
        let buffer = reader.fill_buf().map_err(|error| error.to_string())?;
        if buffer.is_empty() {
            return Err("byte_offset exceeds the requested line".into());
        }
        let take = (buffer.len() as u64).min(remaining) as usize;
        if buffer[..take].contains(&b'\n') {
            return Err("byte_offset exceeds the requested line".into());
        }
        reader.consume(take);
        remaining -= take as u64;
    }
    let next = reader.fill_buf().map_err(|error| error.to_string())?;
    let Some(&first) = next.first() else {
        return Err("byte_offset exceeds the requested line".into());
    };
    if first & 0xC0 == 0x80 {
        return Err("byte_offset must fall on a UTF-8 character boundary".into());
    }
    Ok(())
}

fn decode_utf8(bytes: &[u8], has_more: bool) -> Result<&str, String> {
    if bytes.contains(&0) {
        return Err("File contains binary data".into());
    }
    match std::str::from_utf8(bytes) {
        Ok(text) => Ok(text),
        Err(error) if has_more && error.error_len().is_none() => {
            Ok(std::str::from_utf8(&bytes[..error.valid_up_to()]).unwrap())
        }
        Err(_) => Err("File is not UTF-8 text".into()),
    }
}

fn read_source(
    mut reader: impl BufRead + Seek,
    arguments: &Value,
    cancellation: &Cancellation,
    redactor: &Redactor,
) -> Result<Value, String> {
    let offset = optional_number(arguments, "offset", 1, 1, usize::MAX)?;
    let limit = crate::tools::page_limit(arguments, "limit", 200, 2000)?;
    let byte_offset = match arguments.get("byte_offset") {
        None => 0u64,
        Some(value) => value
            .as_usize()
            .ok_or("byte_offset must be a nonnegative integer")? as u64,
    };
    for _ in 1..offset {
        if !skip_line(&mut reader, cancellation)? {
            return Err("Offset exceeds the file's lines".into());
        }
    }
    if byte_offset > 0 {
        seek_within_line(&mut reader, byte_offset, cancellation)?;
    }
    if cancellation.requested() {
        return Err("Operation cancelled".into());
    }
    let start = reader
        .stream_position()
        .map_err(|error| error.to_string())?;
    let patterns = redactor.byte_patterns();
    let window = OUTPUT_LIMIT + 3;
    let end = start.saturating_add(window as u64);
    let context = patterns.context(start..end, u64::MAX);
    let context_start = context.start.min(start);
    if context_start != start {
        reader
            .seek(SeekFrom::Start(context_start))
            .map_err(|error| error.to_string())?;
    }
    let mut bytes = Vec::new();
    reader
        .take(context.end.saturating_add(1) - context_start)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("Could not read file: {error}"))?;
    let length = context_start.saturating_add(bytes.len() as u64);
    let local_start = (start - context_start) as usize;
    let local_end = ((end - context_start) as usize).min(bytes.len());
    let visible = bytes
        .get(local_start..local_end)
        .ok_or("File changed while preparing the page")?;
    if offset > 1 && visible.is_empty() {
        return Err("Offset exceeds the file's lines".into());
    }
    let text = decode_utf8(visible, start + (visible.len() as u64) < length)?;
    let mut masks = patterns.spans(&bytes, local_start..local_end, 1).peekable();
    let mut output = String::new();
    let mut saved = 0usize;
    let mut raw_rendered = 0usize;
    let mut shown = 0usize;
    let mut next_line = offset;
    let mut ended_line = false;
    let mut last_line_saved = 0usize;
    for line in text.split_inclusive('\n').take(limit) {
        let prefix = format!("{next_line}: ");
        // Select at most the original page's worth of source. Masking can
        // shorten its rendering, but must not change its raw byte accounting.
        let keep =
            line.floor_char_boundary(OUTPUT_LIMIT.saturating_sub(raw_rendered + prefix.len()));
        if keep == 0 || output.len() + prefix.len() > OUTPUT_LIMIT {
            break;
        }
        let output_start = output.len();
        output.push_str(&prefix);
        let line_start = local_start + saved;
        let mut line_end = line_start + keep;
        while masks.peek().is_some_and(|span| span.end <= line_start) {
            masks.next();
        }
        let full = if masks.peek().is_some_and(|span| span.start < line_end) {
            let end = append_masked(&mut output, &bytes, line_start..line_end, &mut masks)?;
            let full = end == line_end && keep == line.len();
            line_end = end;
            full
        } else {
            let shown_len = line.floor_char_boundary(keep.min(OUTPUT_LIMIT - output.len()));
            output.push_str(&line[..shown_len]);
            line_end = line_start + shown_len;
            shown_len == line.len()
        };
        if line_end == line_start {
            output.truncate(output_start);
            break;
        }
        last_line_saved = line_end - line_start;
        saved = line_end - local_start;
        raw_rendered += prefix.len() + keep;
        shown += 1;
        ended_line = full && line.ends_with('\n');
        next_line += usize::from(ended_line);
        if !full {
            break;
        }
    }
    let next_abs = start + saved as u64;
    let more = next_abs < length;
    let mut fields = std::collections::BTreeMap::from([
        ("content".into(), Value::string(output)),
        ("offset".into(), Value::number(offset)),
        ("byte_offset".into(), Value::number(byte_offset)),
        ("bytes_returned".into(), Value::number(saved)),
        ("lines_returned".into(), Value::number(shown)),
        ("truncated".into(), Value::Bool(more)),
    ]);
    if more {
        fields.insert("next_offset".into(), Value::number(next_line));
        if saved > 0 && !ended_line {
            let next_in_line = if shown == 1 {
                byte_offset + last_line_saved as u64
            } else {
                last_line_saved as u64
            };
            fields.insert("partial_line".into(), Value::Bool(true));
            fields.insert("next_byte_offset".into(), Value::number(next_in_line));
        }
    } else {
        fields.insert(
            "total_lines".into(),
            Value::number(offset.saturating_sub(1) + shown),
        );
    }
    Ok(Value::Object(fields))
}

/// Returns the raw endpoint, even for an empty rendered continuation. If an
/// expanding marker cannot fit, leave its source for the next page.
fn append_masked(
    output: &mut String,
    bytes: &[u8],
    span: Range<usize>,
    masks: &mut Peekable<impl Iterator<Item = Range<usize>>>,
) -> Result<usize, String> {
    let mut pos = span.start;
    while pos < span.end {
        let mask = masks.peek().filter(|mask| mask.start < span.end);
        if let Some(mask) = mask.filter(|mask| mask.start <= pos) {
            if mask.start == pos {
                if BYTE_MARKER.len() > OUTPUT_LIMIT - output.len() {
                    break;
                }
                output.push_str(BYTE_MARKER);
            }
            pos = span.end.min(mask.end);
            if pos == mask.end {
                masks.next();
            }
        } else {
            let end = mask.map_or(span.end, |mask| mask.start);
            let text = decode_utf8(&bytes[pos..end], false)?;
            let keep = text.floor_char_boundary(OUTPUT_LIMIT - output.len());
            output.push_str(&text[..keep]);
            if keep < text.len() {
                return Ok(pos + keep);
            }
            pos = end;
        }
    }
    Ok(pos)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn byte_offset_is_relative_to_requested_line() {
        let source = b"first line\nsecond line\n";
        let page = read_source(
            Cursor::new(source),
            &Value::object([
                ("offset", Value::number(2)),
                ("byte_offset", Value::number(7)),
            ]),
            &Cancellation::default(),
            &Redactor::empty(),
        )
        .unwrap();
        assert_eq!(page.get("content"), Some(&Value::string("2: line\n")));
        assert_eq!(page.get("offset"), Some(&Value::number(2)));
        assert_eq!(page.get("byte_offset"), Some(&Value::number(7)));
        assert_eq!(page.get("total_lines"), Some(&Value::number(2)));
        assert_eq!(page.get("truncated"), Some(&Value::Bool(false)));

        let past_line = read_source(
            Cursor::new(source),
            &Value::object([
                ("offset", Value::number(1)),
                ("byte_offset", Value::number(12)),
            ]),
            &Cancellation::default(),
            &Redactor::empty(),
        );
        assert!(past_line.is_err());
    }

    #[test]
    fn zero_metadata_length_and_masking_work_with_line_relative_byte_offset() {
        let source = b"first\nfixture-secret end\n";
        let redactor = Redactor::empty();
        redactor.add_secret("fixture-secret".into());
        let read = |arguments: Value| {
            read_source(
                Cursor::new(source),
                &arguments,
                &Cancellation::default(),
                &redactor,
            )
            .unwrap()
        };
        let first = read(Value::object([("limit", Value::number(1))]));
        assert_eq!(first.get("content"), Some(&Value::string("1: first\n")));
        assert_eq!(first.get("next_offset"), Some(&Value::number(2)));
        assert!(first.get("next_byte_offset").is_none());
        let second = read(Value::object([("offset", Value::number(2))]));
        assert_eq!(
            second.get("content"),
            Some(&Value::string("2: [redacted] end\n"))
        );
        let tail = read(Value::object([
            ("offset", Value::number(2)),
            ("byte_offset", Value::number(4)),
        ]));
        assert_eq!(tail.get("content"), Some(&Value::string("2:  end\n")));
    }

    #[test]
    fn partial_line_reports_line_relative_next_byte_offset() {
        let long = format!("short\n{}\n", "a".repeat(OUTPUT_LIMIT + 50));
        let first = read_source(
            Cursor::new(long.as_bytes()),
            &Value::object([]),
            &Cancellation::default(),
            &Redactor::empty(),
        )
        .unwrap();
        assert_eq!(first.get("partial_line"), Some(&Value::Bool(true)));
        assert_eq!(first.get("next_offset"), Some(&Value::number(2)));
        let next_byte = first
            .get("next_byte_offset")
            .and_then(Value::as_usize)
            .unwrap();
        let second = read_source(
            Cursor::new(long.as_bytes()),
            &Value::object([
                ("offset", Value::number(2)),
                ("byte_offset", Value::number(next_byte)),
            ]),
            &Cancellation::default(),
            &Redactor::empty(),
        )
        .unwrap();
        assert_eq!(second.get("truncated"), Some(&Value::Bool(false)));
        assert_eq!(second.get("total_lines"), Some(&Value::number(2)));
        let part1 = first
            .get("content")
            .and_then(Value::as_str)
            .unwrap()
            .strip_prefix("1: short\n2: ")
            .unwrap();
        let part2 = second
            .get("content")
            .and_then(Value::as_str)
            .unwrap()
            .strip_prefix("2: ")
            .unwrap();
        assert_eq!(
            format!("{part1}{part2}"),
            format!("{}\n", "a".repeat(OUTPUT_LIMIT + 50))
        );
    }
}
