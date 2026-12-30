//! Streaming literal line search with centered 1 KiB windows for long lines.

use crate::{cancel::Cancellation, json::Value, redact::BytePatterns, tools::files::excerpt};
use std::{
    collections::VecDeque,
    io::{BufRead, Read, Seek, SeekFrom},
};

const PREVIEW: usize = 1024;
const BLOCK: usize = 16 * 1024;

pub(super) struct Needle {
    bytes: Vec<u8>,
    prefix: Vec<usize>,
    sensitive: bool,
}

impl Needle {
    pub fn new(query: &str, sensitive: bool) -> Self {
        let bytes: Vec<_> = query
            .bytes()
            .map(|byte| {
                if sensitive {
                    byte
                } else {
                    byte.to_ascii_lowercase()
                }
            })
            .collect();
        let mut prefix = vec![0; bytes.len()];
        for index in 1..bytes.len() {
            let mut matched = prefix[index - 1];
            while matched > 0 && bytes[index] != bytes[matched] {
                matched = prefix[matched - 1];
            }
            if bytes[index] == bytes[matched] {
                matched += 1;
            }
            prefix[index] = matched;
        }
        Self {
            bytes,
            prefix,
            sensitive,
        }
    }

    fn advance(&self, matched: &mut usize, byte: u8) -> bool {
        let byte = if self.sensitive {
            byte
        } else {
            byte.to_ascii_lowercase()
        };
        while *matched > 0 && byte != self.bytes[*matched] {
            *matched = self.prefix[*matched - 1];
        }
        if byte == self.bytes[*matched] {
            *matched += 1;
        }
        *matched == self.bytes.len()
    }
}

pub(super) struct Line {
    pub number: usize,
    pub text: String,
    pub truncated: bool,
    /// Zero-based byte offset of the returned text window within the line.
    pub window_offset: usize,
    /// Zero-based byte offset of the first match within the line.
    pub match_byte: Option<usize>,
    // Absolute file byte offset of `text`, cleared once masked.
    preview_byte: Option<u64>,
}

impl Line {
    pub fn value(&self, hit: bool) -> Value {
        let mut fields = std::collections::BTreeMap::from([
            ("line".into(), Value::number(self.number)),
            ("text".into(), Value::string(&self.text)),
        ]);
        if hit {
            fields.insert(
                "match_byte_offset".into(),
                Value::number(self.match_byte.unwrap()),
            );
            if self.truncated || self.window_offset > 0 {
                fields.insert("byte_offset".into(), Value::number(self.window_offset));
            }
        }
        if self.truncated {
            fields.insert("text_truncated".into(), Value::Bool(true));
        }
        Value::Object(fields)
    }
}

pub(super) enum Failure {
    Binary,
    Encoding,
    Error(String),
}

pub(super) struct Lines<R> {
    reader: R,
    offset: u64,
    number: usize,
    chunk: Vec<u8>,
}

impl<R: BufRead> Lines<R> {
    pub fn new(reader: R) -> Self {
        Self {
            reader,
            offset: 0,
            number: 0,
            chunk: Vec::with_capacity(BLOCK),
        }
    }

    /// Streams one line in bounded chunks, rejecting NUL bytes and invalid UTF-8.
    /// Returns the content byte length (excluding trailing `\r\n` or `\n`), or `None` at EOF.
    fn read_line(
        &mut self,
        cancellation: &Cancellation,
        mut on_chunk: impl FnMut(&[u8]),
    ) -> Result<Option<usize>, Failure> {
        let mut length = 0usize;
        let mut utf8 = Vec::new();
        let mut ending = [0u8; 2];
        loop {
            if cancellation.requested() {
                return Err(Failure::Error("Operation cancelled".into()));
            }
            self.chunk.clear();
            let count = self
                .reader
                .by_ref()
                .take(BLOCK as u64)
                .read_until(b'\n', &mut self.chunk)
                .map_err(|error| Failure::Error(format!("Could not read file: {error}")))?;
            if count == 0 {
                break;
            }
            if self.chunk.contains(&0) {
                return Err(Failure::Binary);
            }
            utf8.extend_from_slice(&self.chunk);
            match std::str::from_utf8(&utf8) {
                Ok(_) => utf8.clear(),
                Err(error) if error.error_len().is_none() => {
                    utf8.drain(..error.valid_up_to());
                }
                Err(_) => return Err(Failure::Encoding),
            }
            for &byte in &self.chunk {
                ending = [ending[1], byte];
            }
            on_chunk(&self.chunk);
            length += count;
            self.offset += count as u64;
            if self.chunk.last() == Some(&b'\n') {
                break;
            }
        }
        if !utf8.is_empty() {
            return Err(Failure::Encoding);
        }
        if length == 0 {
            return Ok(None);
        }
        self.number += 1;
        let newline = usize::from(ending[1] == b'\n') + usize::from(ending == *b"\r\n");
        Ok(Some(length.saturating_sub(newline)))
    }

    pub fn next(
        &mut self,
        needle: &Needle,
        cancellation: &Cancellation,
    ) -> Result<Option<Line>, Failure> {
        let start = self.offset;
        let mut length = 0usize;
        let mut matched = 0usize;
        let mut found: Option<usize> = None;
        let mut target_end = 0usize;
        let mut head = Vec::new();
        let mut ring: VecDeque<u8> = VecDeque::new();
        let mut ring_start = 0usize;
        let ring_cap = PREVIEW + 4;
        let Some(content_length) = self.read_line(cancellation, |chunk| {
            for &byte in chunk {
                length += 1;
                if head.len() < ring_cap {
                    head.push(byte);
                }
                if found.is_none() {
                    if ring.len() == ring_cap {
                        ring.pop_front();
                        ring_start += 1;
                    }
                    ring.push_back(byte);
                    if needle.advance(&mut matched, byte) {
                        let match_at = length - needle.bytes.len();
                        found = Some(match_at);
                        let after = PREVIEW.saturating_sub(needle.bytes.len()) / 2;
                        target_end = match_at + needle.bytes.len() + after;
                    }
                } else if length <= target_end || ring.len() < ring_cap {
                    if ring.len() == ring_cap {
                        ring.pop_front();
                        ring_start += 1;
                    }
                    ring.push_back(byte);
                }
            }
        })?
        else {
            return Ok(None);
        };
        let (raw_bytes, mut window_start) = if let Some(match_at) = found {
            let ring_end = ring_start + ring.len();
            if ring_end > content_length {
                ring.truncate(ring.len().saturating_sub(ring_end - content_length));
            }
            if ring.len() > PREVIEW {
                let before = PREVIEW.saturating_sub(needle.bytes.len()) / 2;
                let desired = match_at
                    .saturating_sub(before)
                    .min(content_length.saturating_sub(PREVIEW));
                let target_start = desired
                    .max(ring_start)
                    .min(ring_start + ring.len() - PREVIEW);
                let drop = target_start - ring_start;
                if drop > 0 {
                    ring.drain(..drop);
                    ring_start += drop;
                }
                ring.truncate(PREVIEW);
            }
            let bytes: Vec<u8> = ring.into_iter().collect();
            (bytes, ring_start)
        } else {
            head.truncate(head.len().min(content_length));
            (head, 0)
        };
        let mut first = 0usize;
        while raw_bytes.get(first).is_some_and(|byte| byte & 0xc0 == 0x80) {
            first += 1;
        }
        window_start += first;
        let bytes = &raw_bytes[first..];
        let valid =
            std::str::from_utf8(bytes).map_or_else(|error| error.valid_up_to(), |text| text.len());
        let text = std::str::from_utf8(&bytes[..valid]).unwrap();
        let end =
            text.floor_char_boundary(PREVIEW.min(content_length.saturating_sub(window_start)));
        let text = text[..end].to_owned();
        let truncated = window_start > 0 || window_start + text.len() < content_length;
        Ok(Some(Line {
            number: self.number,
            text,
            truncated,
            window_offset: window_start,
            match_byte: found,
            preview_byte: Some(start + window_start as u64),
        }))
    }
}

impl<R: BufRead + Seek> Lines<R> {
    pub fn mask_previews(
        &mut self,
        lines: &mut [Line],
        patterns: &BytePatterns,
    ) -> Result<(), String> {
        if patterns.is_empty() {
            return Ok(());
        }
        let mut sought = false;
        for line in lines {
            if let Some(start) = line.preview_byte.take()
                && !line.text.is_empty()
            {
                let end = start + line.text.len() as u64;
                let context = patterns.context(start..end, u64::MAX);
                let bytes = excerpt::read_at(
                    &mut self.reader,
                    context.start,
                    (context.end - context.start) as usize,
                )?;
                let observed = context.end.min(self.offset) - context.start;
                let visible = (start - context.start) as usize..(end - context.start) as usize;
                if (bytes.len() as u64) < observed
                    || bytes.get(visible.clone()) != Some(line.text.as_bytes())
                {
                    return Err("The file changed while preparing text context".into());
                }
                line.text = excerpt::mask(&bytes, visible, patterns);
                sought = true;
            }
        }
        if sought {
            self.reader
                .seek(SeekFrom::Start(self.offset))
                .map_err(|error| error.to_string())?;
        }
        Ok(())
    }
}
