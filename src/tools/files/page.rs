use super::encoding::Encoding;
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
    read_file(path, arguments, cancellation, redactor, Encoding::Utf8)
}

pub(crate) fn read_output_page(
    path: &Path,
    arguments: &Value,
    cancellation: &Cancellation,
    redactor: &Redactor,
) -> Result<Value, String> {
    let encoding = match arguments.get("encoding") {
        None => Encoding::Utf8,
        Some(Value::String(s)) if s == "utf-8" => Encoding::Utf8,
        Some(Value::String(s)) if s == "utf-16le" => Encoding::Utf16Le,
        Some(Value::String(s)) if s == "windows-1252" => Encoding::Windows1252,
        _ => return Err("encoding must be utf-8, utf-16le or windows-1252".into()),
    };
    read_file(path, arguments, cancellation, redactor, encoding)
}

fn read_file(
    path: &Path,
    arguments: &Value,
    cancellation: &Cancellation,
    redactor: &Redactor,
    encoding: Encoding,
) -> Result<Value, String> {
    let file = File::open(path).map_err(|error| format!("Could not open file: {error}"))?;
    let metadata = file.metadata().map_err(|error| error.to_string())?;
    if !metadata.is_file() {
        return Err("The path must refer to a regular file".into());
    }
    read_source(
        BufReader::new(file),
        metadata.len(),
        encoding,
        arguments,
        cancellation,
        redactor,
    )
}

pub(crate) fn read_text_page(
    text: &str,
    arguments: &Value,
    cancellation: &Cancellation,
    redactor: &Redactor,
) -> Result<Value, String> {
    if arguments.get("encoding").is_some() {
        return Err("encoding requires a single output: reference".into());
    }
    read_source(
        BufReader::new(Cursor::new(text.as_bytes())),
        text.len() as u64,
        Encoding::Utf8,
        arguments,
        cancellation,
        redactor,
    )
}

fn read_source(
    mut reader: impl BufRead + Seek,
    length: u64,
    encoding: Encoding,
    arguments: &Value,
    cancellation: &Cancellation,
    redactor: &Redactor,
) -> Result<Value, String> {
    let offset = optional_number(arguments, "offset", 1, 1, usize::MAX)?;
    let limit = crate::tools::page_limit(arguments, "limit", 200, 2000)?;
    let byte_offset = arguments.get("byte_offset");
    let byte_mode = byte_offset.is_some();
    if let Some(byte_offset) = byte_offset {
        let byte_offset = byte_offset
            .as_usize()
            .ok_or("byte_offset must be a nonnegative integer")? as u64;
        if length != 0 && byte_offset > length {
            return Err("byte_offset exceeds the saved file length".into());
        }
        if encoding == Encoding::Utf16Le && !byte_offset.is_multiple_of(2) {
            return Err("UTF-16LE byte_offset must be even".into());
        }
        reader
            .seek(SeekFrom::Start(byte_offset))
            .map_err(|error| error.to_string())?;
    } else {
        // Line seeks must skip the same leading BOM that rendering hides.
        // Otherwise a BOM-only stream appears to have one line instead of zero.
        if offset > 1
            && encoding == Encoding::Utf16Le
            && reader
                .fill_buf()
                .map_err(|error| error.to_string())?
                .starts_with(b"\xff\xfe")
        {
            reader.consume(2);
        }
        for _ in 1..offset {
            if cancellation.requested() {
                return Err("Operation cancelled".into());
            }
            if !encoding
                .skip_line(&mut reader)
                .map_err(|error| error.to_string())?
            {
                return Err("Offset exceeds the file's lines".into());
            }
        }
    }
    if cancellation.requested() {
        return Err("Operation cancelled".into());
    }
    let start = reader
        .stream_position()
        .map_err(|error| error.to_string())?;
    let patterns = encoding.byte_patterns(redactor);
    let alignment = encoding.alignment();
    let window = if encoding == Encoding::Utf8 {
        OUTPUT_LIMIT + 3
    } else {
        OUTPUT_LIMIT
    };
    // procfs can report zero and sysfs can overstate size. Probe one byte
    // beyond the page for EOF and one before a byte seek to accept exact EOF.
    let end = start.saturating_add(window as u64);
    let context = patterns.context(start..end, u64::MAX);
    let before = start.saturating_sub(u64::from(byte_mode));
    let context_start = context.start.min(before) / alignment as u64 * alignment as u64;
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
    if byte_mode && start > length {
        return Err("byte_offset exceeds the saved file length".into());
    }
    let local_start = (start - context_start) as usize;
    let local_end = ((end - context_start) as usize).min(bytes.len());
    let visible = bytes
        .get(local_start..local_end)
        .ok_or("File changed while preparing the page")?;
    let decoded = encoding.decode(visible, start + (visible.len() as u64) < length)?;
    let (text, bom) = if encoding == Encoding::Utf16Le
        && start == 0
        && let Some(text) = decoded.strip_prefix('\u{feff}')
    {
        (text, 2)
    } else {
        (decoded.as_ref(), 0)
    };
    let first = local_start + bom;
    let mut masks = patterns
        .spans(&bytes, first..local_end, alignment)
        .peekable();
    let mut output = String::new();
    let mut saved = bom;
    let mut raw_rendered = 0;
    let mut shown = 0;
    let mut next_line = offset;
    let mut ended_line = false;
    for line in text.split_inclusive('\n').take(limit) {
        let prefix = if byte_mode {
            String::new()
        } else {
            format!("{next_line}: ")
        };
        // Select at most the original page's worth of source. Masking can
        // shorten its rendering, but must not change its raw byte accounting.
        let keep =
            line.floor_char_boundary(OUTPUT_LIMIT.saturating_sub(raw_rendered + prefix.len()));
        if keep == 0 || output.len() + prefix.len() > OUTPUT_LIMIT {
            break;
        }
        let output_start = output.len();
        output.push_str(&prefix);
        let mut line_end = local_start + saved + encoding.saved_len(&line[..keep]);
        let line_start = local_start + saved;
        while masks.peek().is_some_and(|span| span.end <= line_start) {
            masks.next();
        }
        let full = if masks.peek().is_some_and(|span| span.start < line_end) {
            let end = append_masked(
                &mut output,
                &bytes,
                line_start..line_end,
                encoding,
                &mut masks,
            )?;
            let full = end == line_end && keep == line.len();
            line_end = end;
            full
        } else {
            let shown = line.floor_char_boundary(keep.min(OUTPUT_LIMIT - output.len()));
            output.push_str(&line[..shown]);
            line_end = line_start + encoding.saved_len(&line[..shown]);
            shown == line.len()
        };
        if line_end == line_start {
            output.truncate(output_start);
            break;
        }
        saved = line_end - local_start;
        raw_rendered += prefix.len() + keep;
        shown += 1;
        ended_line = full && line.ends_with('\n');
        next_line += usize::from(!byte_mode && ended_line);
        if !full {
            break;
        }
    }
    let next_byte = start + saved as u64;
    let more = next_byte < length;
    // A null offset distinguishes unnumbered byte reads even in saved receipts.
    let mut fields = std::collections::BTreeMap::from([
        ("content".into(), Value::string(output)),
        (
            "offset".into(),
            if byte_mode {
                Value::Null
            } else {
                Value::number(offset)
            },
        ),
        ("byte_offset".into(), Value::number(start)),
        ("bytes_returned".into(), Value::number(saved)),
        ("lines_returned".into(), Value::number(shown)),
        ("truncated".into(), Value::Bool(more)),
    ]);
    if more {
        fields.insert("next_byte_offset".into(), Value::number(next_byte));
        if !byte_mode {
            fields.insert("next_offset".into(), Value::number(next_line));
        }
        if saved > bom && !ended_line {
            fields.insert("partial_line".into(), Value::Bool(true));
        }
    } else if !byte_mode {
        fields.insert(
            "total_lines".into(),
            Value::number(offset.saturating_sub(1) + shown),
        );
    }
    Ok(Value::Object(fields))
}

#[test]
fn overstated_length_stops_at_observed_eof() {
    let read = |offset| {
        read_source(
            Cursor::new(b"abc"),
            4096,
            Encoding::Utf8,
            &Value::object([("byte_offset", Value::number(offset))]),
            &Cancellation::default(),
            &Redactor::empty(),
        )
    };
    for offset in [0, 3] {
        let page = read(offset).unwrap();
        assert_eq!(page.get("truncated"), Some(&Value::Bool(false)));
        assert_eq!(page.get("next_byte_offset"), None);
    }
    assert!(read(4).is_err());
}

#[test]
fn zero_metadata_length_does_not_hide_readable_pages() {
    let source = b"first\nfixture-secret end\n";
    let redactor = Redactor::empty();
    redactor.add_secret("fixture-secret".into());
    let read = |arguments: Value| {
        read_source(
            Cursor::new(source),
            0,
            Encoding::Utf8,
            &arguments,
            &Cancellation::default(),
            &redactor,
        )
        .unwrap()
    };
    let first = read(Value::object([("limit", Value::number(1))]));
    assert_eq!(first.get("content"), Some(&Value::string("1: first\n")));
    assert_eq!(first.get("next_byte_offset"), Some(&Value::number(6)));
    let second = read(Value::object([("offset", Value::number(2))]));
    assert_eq!(
        second.get("content"),
        Some(&Value::string("2: [redacted] end\n"))
    );
    let tail = read(Value::object([("byte_offset", Value::number(10))]));
    assert_eq!(tail.get("content"), Some(&Value::string(" end\n")));
}

/// Returns the raw endpoint, even for an empty rendered continuation. If an
/// expanding marker cannot fit, leave its source for the next byte page.
fn append_masked(
    output: &mut String,
    bytes: &[u8],
    span: Range<usize>,
    encoding: Encoding,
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
            let text = encoding.decode(&bytes[pos..end], false)?;
            let keep = text.floor_char_boundary(OUTPUT_LIMIT - output.len());
            output.push_str(&text[..keep]);
            if keep < text.len() {
                return Ok(pos + encoding.saved_len(&text[..keep]));
            }
            pos = end;
        }
    }
    Ok(pos)
}
