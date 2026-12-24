use super::encoding::Encoding;
use crate::{
    cancel::Cancellation,
    json::Value,
    tools::{OUTPUT_LIMIT, optional_number},
};
use std::fs::File;
use std::io::{BufRead, BufReader, Cursor, Read, Seek, SeekFrom};
use std::path::Path;

pub(crate) fn read_page(
    path: &Path,
    arguments: &Value,
    cancellation: &Cancellation,
) -> Result<Value, String> {
    read_file(path, arguments, cancellation, Encoding::Utf8)
}

pub(crate) fn read_output_page(
    path: &Path,
    arguments: &Value,
    cancellation: &Cancellation,
) -> Result<Value, String> {
    let encoding = match arguments.get("encoding") {
        None => Encoding::Utf8,
        Some(Value::String(s)) if s == "utf-8" => Encoding::Utf8,
        Some(Value::String(s)) if s == "utf-16le" => Encoding::Utf16Le,
        Some(Value::String(s)) if s == "windows-1252" => Encoding::Windows1252,
        _ => return Err("encoding must be utf-8, utf-16le or windows-1252".into()),
    };
    read_file(path, arguments, cancellation, encoding)
}

fn read_file(
    path: &Path,
    arguments: &Value,
    cancellation: &Cancellation,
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
    )
}

pub(crate) fn read_text_page(
    text: &str,
    arguments: &Value,
    cancellation: &Cancellation,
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
    )
}

fn read_source(
    mut reader: impl BufRead + Seek,
    length: u64,
    encoding: Encoding,
    arguments: &Value,
    cancellation: &Cancellation,
) -> Result<Value, String> {
    let offset = optional_number(arguments, "offset", 1, 1, usize::MAX)?;
    let limit = crate::tools::page_limit(arguments, "limit", 200, 2000)?;
    let byte_offset = arguments.get("byte_offset");
    let byte_mode = byte_offset.is_some();
    if let Some(byte_offset) = byte_offset {
        let byte_offset = byte_offset
            .as_usize()
            .ok_or("byte_offset must be a nonnegative integer")? as u64;
        if byte_offset > length {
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
    let mut bytes = Vec::new();
    let window = if encoding == Encoding::Utf8 {
        OUTPUT_LIMIT + 3
    } else {
        OUTPUT_LIMIT
    };
    reader
        .take(window as u64)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("Could not read file: {error}"))?;
    let decoded = encoding.decode(&bytes, start + (bytes.len() as u64) < length)?;
    let (text, bom) = if encoding == Encoding::Utf16Le
        && start == 0
        && let Some(text) = decoded.strip_prefix('\u{feff}')
    {
        (text, 2)
    } else {
        (decoded.as_ref(), 0)
    };
    let mut output = String::new();
    let mut consumed = 0;
    let mut shown = 0;
    let mut next_line = offset;
    for line in text.split_inclusive('\n').take(limit) {
        let prefix = if byte_mode {
            String::new()
        } else {
            format!("{next_line}: ")
        };
        let keep =
            line.floor_char_boundary(OUTPUT_LIMIT.saturating_sub(output.len() + prefix.len()));
        if keep == 0 {
            break;
        }
        output.push_str(&prefix);
        output.push_str(&line[..keep]);
        consumed += keep;
        shown += 1;
        if !byte_mode && line[..keep].ends_with('\n') {
            next_line += 1;
        }
        if keep < line.len() {
            break;
        }
    }
    let displayed = &text[..consumed];
    let saved = bom + encoding.saved_len(displayed);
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
        if !displayed.is_empty() && !displayed.ends_with('\n') {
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
