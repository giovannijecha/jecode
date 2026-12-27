//! Bounded line previews and streaming literal matches, including long lines.
use crate::{cancel::Cancellation, json::Value, redact::BytePatterns, tools::files::excerpt};
use std::{
    collections::VecDeque,
    io::{BufRead, Read, Seek, SeekFrom},
};

const PREVIEW: usize = 1024;
const LEADING: usize = 256;
const BLOCK: usize = 16 * 1024;
const REGEX_LINE_LIMIT: usize = 256 * 1024;

pub(super) enum Matcher {
    Literal(Needle),
    Regex(crate::regex::Regex),
}

impl Matcher {
    pub fn new(query: &str, sensitive: bool, regex: bool) -> Result<Self, String> {
        if regex {
            crate::regex::Regex::for_search(query, sensitive).map(Self::Regex)
        } else {
            Ok(Self::Literal(Needle::new(query, sensitive)))
        }
    }
}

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
    pub match_byte: Option<u64>,
    // Cleared once this raw preview has been masked for display.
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
                "byte_offset".into(),
                Value::number(self.match_byte.unwrap()),
            );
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

    pub fn next(
        &mut self,
        matcher: &Matcher,
        cancellation: &Cancellation,
    ) -> Result<Option<Line>, Failure> {
        match matcher {
            Matcher::Literal(needle) => self.next_literal(needle, cancellation),
            Matcher::Regex(regex) => self.next_regex(regex, cancellation),
        }
    }

    fn next_literal(
        &mut self,
        needle: &Needle,
        cancellation: &Cancellation,
    ) -> Result<Option<Line>, Failure> {
        let start = self.offset;
        let mut length = 0usize;
        let mut matched = 0;
        let mut found = None;
        let mut leading = VecDeque::new();
        let mut head = Vec::new();
        let mut preview = Vec::new();
        let mut preview_start = 0;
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
                length += 1;
                if head.len() < PREVIEW + 4 {
                    head.push(byte);
                }
                if found.is_none() {
                    leading.push_back(byte);
                    if leading.len() > needle.bytes.len().saturating_add(LEADING + 4) {
                        leading.pop_front();
                    }
                    if needle.advance(&mut matched, byte) {
                        found = Some(start + length as u64 - needle.bytes.len() as u64);
                        preview_start = length - leading.len();
                        preview.extend(leading.iter().take(PREVIEW + 4));
                    }
                } else if preview.len() < PREVIEW + 4 {
                    preview.push(byte);
                }
            }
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
        let bytes = if found.is_some() { &preview } else { &head };
        let mut first = 0;
        while bytes.get(first).is_some_and(|byte| byte & 0xc0 == 0x80) {
            first += 1;
        }
        let bytes = &bytes[first..];
        let valid =
            std::str::from_utf8(bytes).map_or_else(|error| error.valid_up_to(), |text| text.len());
        let text = std::str::from_utf8(&bytes[..valid]).unwrap();
        let omitted_start = if found.is_some() { preview_start } else { 0 };
        let newline = usize::from(ending[1] == b'\n') + usize::from(ending == *b"\r\n");
        let content_length = length.saturating_sub(newline);
        let end = text
            .floor_char_boundary(PREVIEW.min(content_length.saturating_sub(omitted_start + first)));
        let text = text[..end].to_owned();
        Ok(Some(Line {
            number: self.number,
            text,
            truncated: omitted_start + first > 0 || content_length > end,
            match_byte: found,
            preview_byte: Some(start + (omitted_start + first) as u64),
        }))
    }

    fn next_regex(
        &mut self,
        regex: &crate::regex::Regex,
        cancellation: &Cancellation,
    ) -> Result<Option<Line>, Failure> {
        let start = self.offset;
        let mut length = 0usize;
        let mut line = Vec::new();
        let mut oversized = false;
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
            length += count;
            if !oversized {
                if length <= REGEX_LINE_LIMIT + 2 {
                    line.extend_from_slice(&self.chunk);
                } else {
                    oversized = true;
                    line.clear();
                }
            }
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
        let content_length = length.saturating_sub(newline);
        if oversized || content_length > REGEX_LINE_LIMIT {
            return Err(Failure::Error(
                "Line exceeds 256 KiB regex search limit".into(),
            ));
        }
        let content = &line[..content_length];
        let found = regex.find(content, 0).map(|(offset, _)| offset);
        let (preview_start, match_byte) = match found {
            Some(offset) => {
                let mut preview_start = offset.saturating_sub(LEADING);
                while content
                    .get(preview_start)
                    .is_some_and(|byte| byte & 0xc0 == 0x80)
                {
                    preview_start += 1;
                }
                (preview_start, Some(start + offset as u64))
            }
            None => (0, None),
        };
        let slice = std::str::from_utf8(&content[preview_start..]).unwrap();
        let end = slice.floor_char_boundary(PREVIEW.min(slice.len()));
        let text = slice[..end].to_owned();
        Ok(Some(Line {
            number: self.number,
            text,
            truncated: preview_start > 0 || content_length > preview_start + end,
            match_byte,
            preview_byte: Some(start + preview_start as u64),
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
                // The pinned reader supplies bounded lookahead, including a
                // possible match across lines. Metadata length is not an EOF
                // bound (for example procfs can report zero for readable text).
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
