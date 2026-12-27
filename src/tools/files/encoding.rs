//! Decode one bounded window. Line seeks and continuation tokens always use
//! the saved bytes, not the UTF-8 bytes of the displayed text.
use crate::redact::{BytePatterns, Redactor};
use std::borrow::Cow;
use std::io::{self, BufRead};

const INCOMPLETE_UNIT: &str = "Incomplete UTF-16LE code unit in saved output";

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Encoding {
    Utf8,
    Utf16Le,
    Windows1252,
}

impl Encoding {
    pub(super) fn byte_patterns(self, redactor: &Redactor) -> BytePatterns {
        let utf8 = redactor.byte_patterns();
        match self {
            Self::Utf8 => utf8,
            Self::Utf16Le => utf8.utf16le(),
            Self::Windows1252 => {
                utf8.encoded(|text| text.chars().map(encode_windows_1252).collect())
            }
        }
    }

    pub(super) fn alignment(self) -> usize {
        if self == Self::Utf16Le { 2 } else { 1 }
    }

    pub(super) fn skip_line(self, reader: &mut impl BufRead) -> io::Result<bool> {
        if self != Self::Utf16Le {
            return reader.skip_until(b'\n').map(|n| n != 0);
        }
        // Start on a code unit boundary. A lone 0A can be either byte of
        // another character; only an aligned 0A 00 ends a line.
        let mut any = false;
        loop {
            let n = reader.skip_until(b'\n')?;
            if n == 0 {
                return Ok(any);
            }
            any = true;
            if n % 2 == 1 {
                let mut high = [0];
                reader.read_exact(&mut high).map_err(|error| {
                    if error.kind() == io::ErrorKind::UnexpectedEof {
                        io::Error::new(io::ErrorKind::InvalidData, INCOMPLETE_UNIT)
                    } else {
                        error
                    }
                })?;
                if high == [0] {
                    return Ok(true);
                }
            }
        }
    }

    pub(super) fn decode(self, bytes: &[u8], more: bool) -> Result<Cow<'_, str>, String> {
        let text = match self {
            Self::Utf8 => match std::str::from_utf8(bytes) {
                Ok(text) => Cow::Borrowed(text),
                Err(error) if more && error.error_len().is_none() => {
                    Cow::Borrowed(std::str::from_utf8(&bytes[..error.valid_up_to()]).unwrap())
                }
                Err(_) => return Err("File page is not UTF-8 text".into()),
            },
            Self::Utf16Le => {
                let (units, rest) = bytes.as_chunks::<2>();
                if !rest.is_empty() {
                    return Err(INCOMPLETE_UNIT.into());
                }
                // Leave a split surrogate pair for the next byte page.
                let units = match units.split_last() {
                    Some(([_, 0xd8..=0xdb], prefix)) if more => prefix,
                    _ => units,
                };
                let text = char::decode_utf16(units.iter().copied().map(u16::from_le_bytes))
                    .collect::<Result<String, _>>()
                    .map_err(|_| "Invalid UTF-16LE or byte_offset inside a surrogate pair")?;
                Cow::Owned(text)
            }
            Self::Windows1252 => Cow::Owned(
                bytes
                    .iter()
                    .copied()
                    .map(windows_1252)
                    .collect::<Result<_, _>>()?,
            ),
        };
        if text.contains('\0') {
            return Err("File contains binary data".into());
        }
        if self != Self::Utf8
            && text.chars().any(|c| {
                c == '\u{fffe}'
                    || (c.is_control()
                        && !matches!(c, '\t' | '\r' | '\n' | '\x08' | '\x0c' | '\x1b'))
            })
        {
            return Err("Saved output contains binary data or uses a different encoding".into());
        }
        Ok(text)
    }

    pub(super) fn saved_len(self, text: &str) -> usize {
        match self {
            Self::Utf8 => text.len(),
            Self::Utf16Le => text.encode_utf16().count() * 2,
            Self::Windows1252 => text.chars().count(),
        }
    }
}

// Outside 80..9F the code points equal the byte values. Undefined
// positions are not replacement characters or Latin-1 controls.
const WINDOWS_1252_SPECIAL: [char; 32] = [
    '€', '\0', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\0', 'Ž', '\0', '\0', '‘',
    '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\0', 'ž', 'Ÿ',
];

fn encode_windows_1252(c: char) -> Option<u8> {
    match c as u32 {
        0..=0x7f | 0xa0..=0xff => Some(c as u8),
        _ => WINDOWS_1252_SPECIAL
            .iter()
            .position(|&special| c == special)
            .map(|pos| 0x80 + pos as u8),
    }
}

fn windows_1252(byte: u8) -> Result<char, &'static str> {
    if !(0x80..=0x9f).contains(&byte) {
        return Ok(char::from(byte));
    }
    match WINDOWS_1252_SPECIAL[usize::from(byte - 0x80)] {
        '\0' => Err("Undefined Windows-1252 byte in saved output"),
        c => Ok(c),
    }
}
