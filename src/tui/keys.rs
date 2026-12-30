use super::terminal::Key;
use std::time::{Duration, Instant};
#[cfg(any(unix, test))]
mod vt;

// ConPTY can deliver the first byte of a paste or OSC reply as VK_ESCAPE.
// Keep the full prefix window until the input is unambiguous. A resolved
// Escape (code 27, character 0) bypasses it outside a bracketed paste.
pub(super) const ESCAPE_TIMEOUT: Duration = Duration::from_millis(150);

pub enum Decoded {
    Key(Key),
    Text(String),
    /// One complete paste, which may be a file drop.
    Paste(String),
    Error,
    Scroll(i16),
}

#[derive(Default)]
pub struct Decoder {
    /// Matched bytes of the ASCII paste delimiter.
    prefix: usize,
    pending_text: Option<String>,
    paste: Option<String>,
    surrogate: Option<u16>,
    escape_deadline: Option<Instant>,
    #[cfg(any(windows, test))]
    paste_cr: bool,
    overflow: bool,
    #[cfg(any(unix, test))]
    vt: vt::Parser,
}
impl Decoder {
    #[cfg(any(windows, test))]
    pub fn paste(&mut self, units: &[u16]) -> Result<String, ()> {
        let mut text = String::new();
        for &unit in units {
            if self.paste_cr && unit == 10 {
                self.paste_cr = false;
                continue;
            }
            self.paste_cr = unit == 13;
            for decoded in self.key(Key {
                code: 0,
                modifiers: 0,
                character: unit,
            }) {
                match decoded {
                    Decoded::Error => return Err(()),
                    Decoded::Text(value) | Decoded::Paste(value) => text.push_str(&value),
                    Decoded::Key(key) if matches!(key.character, 9 | 10 | 13) => {
                        text.push(char::from_u32(key.character.into()).unwrap())
                    }
                    _ => {}
                }
            }
        }
        Ok(text)
    }
    #[cfg(any(unix, test))]
    pub fn bytes(&mut self, bytes: &[u8]) -> Vec<Decoded> {
        let mut output = vec![];
        for &byte in bytes {
            for key in self.vt.push(byte, self.paste.is_some()) {
                output.extend(self.key(key));
            }
            if let Some(amount) = self.vt.take_scroll() {
                output.push(Decoded::Scroll(amount));
            }
        }
        output
    }
    pub fn key(&mut self, mut key: Key) -> Vec<Decoded> {
        if let Some(pending) = self.pending_text.take() {
            let mut output = vec![Decoded::Text(pending)];
            output.extend(self.key(key));
            return output;
        }
        // The background probe may have timed out a lone Escape. Inside a
        // paste it is still data, possibly the start of the closing marker.
        if self.paste.is_some() && key.code == 27 && key.character == 0 {
            key.character = 27;
        }
        if key.character == 27 || self.prefix != 0 {
            let marker = if self.paste.is_some() {
                "\x1b[201~"
            } else {
                "\x1b[200~"
            };
            if key.character == u16::from(marker.as_bytes()[self.prefix]) {
                self.prefix += 1;
                if self.prefix < marker.len() {
                    if self.paste.is_none() {
                        self.escape_deadline = Some(Instant::now() + ESCAPE_TIMEOUT);
                    }
                    return vec![];
                }
                self.prefix = 0;
                self.escape_deadline = None;
                return if let Some(text) = self.paste.take() {
                    if std::mem::take(&mut self.overflow) {
                        vec![Decoded::Error]
                    } else {
                        vec![Decoded::Paste(text)]
                    }
                } else {
                    self.overflow = false;
                    self.paste = Some(String::new());
                    vec![]
                };
            }
            self.escape_deadline = None;
            let prefix = &marker[..std::mem::take(&mut self.prefix)];
            if let Some(paste) = &mut self.paste {
                // Only the matched prefix is literal. Decode the mismatch
                // afresh: it may start another marker or a UTF-16 pair.
                self.overflow |= !append_paste(paste, prefix);
                return self.key(key);
            }
            // An ordinary Escape is a focus command; unrelated following input is preserved.
            let mut output = vec![Decoded::Key(Key {
                code: 27,
                modifiers: 0,
                character: 27,
            })];
            if prefix.len() > 1 {
                output.push(Decoded::Text(prefix[1..].to_owned()));
            }
            output.extend(self.key(key));
            return output;
        }
        if self.paste.is_some()
            || (key.character >= 32
                && (!key.ctrl() && key.modifiers & 1 == 0 || key.ctrl() && key.modifiers & 1 != 0))
        {
            let unit = key.character;
            if (0xd800..=0xdbff).contains(&unit) {
                self.surrogate = Some(unit);
                return vec![];
            }
            let text = if let Some(high) = self.surrogate.take() {
                char::decode_utf16([high, unit])
                    .map(|character| character.unwrap_or('\u{fffd}'))
                    .collect::<String>()
            } else {
                char::from_u32(unit.into())
                    .unwrap_or('\u{fffd}')
                    .to_string()
            };
            if let Some(paste) = &mut self.paste {
                self.overflow |= !append_paste(paste, &text);
                vec![]
            } else {
                vec![Decoded::Text(text)]
            }
        } else {
            vec![Decoded::Key(key)]
        }
    }
    fn prefix_wait(&self) -> Option<Duration> {
        if self.pending_text.is_some() {
            return Some(Duration::ZERO);
        }
        self.escape_deadline
            .map(|end| end.saturating_duration_since(Instant::now()))
    }
    /// Pending escape input has its own deadline, independent of animation or
    /// background work. An active paste must not make the idle loop spin.
    pub fn wait(&self) -> Option<Duration> {
        let prefix = self.prefix_wait();
        #[cfg(any(unix, test))]
        {
            match (prefix, self.vt.wait()) {
                (Some(left), Some(right)) => Some(left.min(right)),
                (left, right) => left.or(right),
            }
        }
        #[cfg(not(any(unix, test)))]
        prefix
    }

    pub fn idle(&mut self) -> Option<Decoded> {
        if let Some(text) = self.pending_text.take() {
            return Some(Decoded::Text(text));
        }
        #[cfg(any(unix, test))]
        if let Some(key) = self.vt.idle() {
            return Some(Decoded::Key(key));
        }
        if self.prefix_wait() == Some(Duration::ZERO) {
            let prefix = std::mem::take(&mut self.prefix);
            self.escape_deadline = None;
            if prefix > 1 {
                self.pending_text = Some("\x1b[200~"[1..prefix].to_owned());
            }
            Some(Decoded::Key(Key {
                code: 27,
                modifiers: 0,
                character: 27,
            }))
        } else {
            None
        }
    }
}

fn append_paste(paste: &mut String, text: &str) -> bool {
    if paste.len() + text.len() > 1024 * 1024 {
        return false;
    }
    paste.push_str(text);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pending_escape_bounds_idle_wait_and_paste_does_not() {
        let mut decoder = Decoder::default();
        assert!(decoder.wait().is_none());
        assert!(
            decoder
                .key(Key {
                    code: 27,
                    modifiers: 0,
                    character: 27
                })
                .is_empty()
        );
        assert!(decoder.wait().is_some_and(|wait| wait <= ESCAPE_TIMEOUT));
        decoder.escape_deadline = Some(Instant::now());
        assert_eq!(decoder.wait(), Some(Duration::ZERO));
        assert!(matches!(decoder.idle(), Some(Decoded::Key(key)) if key.code == 27));
        assert!(decoder.wait().is_none());

        decoder.bytes(b"\x1b[200~pasted\x1b[");
        assert!(decoder.wait().is_none());
        assert!(
            matches!(decoder.bytes(b"201~").as_slice(), [Decoded::Paste(text)] if text == "pasted")
        );
        assert!(decoder.wait().is_none());
    }
    #[test]
    fn console_escape_before_a_delayed_paste_is_not_a_focus_command() {
        let mut decoder = Decoder::default();
        assert!(
            decoder
                .key(Key {
                    code: 27,
                    modifiers: 0,
                    character: 27
                })
                .is_empty()
        );
        // The console reader can deliver the rest of the opener in a later batch.
        *decoder.escape_deadline.as_mut().unwrap() -= Duration::from_millis(100);
        assert!(decoder.idle().is_none());
        let units: Vec<_> = "[200~alpha\r\nbeta\x1b[201~".encode_utf16().collect();
        assert_eq!(decoder.paste(&units).unwrap(), "alpha\rbeta");
        assert!(decoder.wait().is_none());
    }

    #[test]
    fn partial_delimiters_in_the_payload_do_not_consume_the_closing_escape() {
        for payload in ["x\x1b", "x\x1b[201", "x\x1b[🙂"] {
            let wire = format!("\x1b[200~{payload}\x1b[201~");
            let mut decoder = Decoder::default();
            let mut text = String::new();
            for unit in wire.encode_utf16() {
                text += &decoder.paste(&[unit]).unwrap();
            }
            assert_eq!(text, payload);
            let mut decoder = Decoder::default();
            assert!(
                matches!(decoder.bytes(wire.as_bytes()).as_slice(), [Decoded::Paste(text)] if text == payload)
            );
            assert!(
                matches!(decoder.bytes(b"\r").as_slice(), [Decoded::Key(key)] if key.code == 13)
            );
        }
    }

    #[test]
    fn bracketed_paste_is_one_insert_and_never_an_enter_command() {
        let mut decoder = Decoder::default();
        let mut output = Vec::new();
        for unit in "\x1b[200~first\r\nsecond\x1b[201~".encode_utf16() {
            output.extend(decoder.key(Key {
                code: if unit == 13 { 13 } else { 0 },
                modifiers: 0,
                character: unit,
            }));
        }
        assert_eq!(output.len(), 1);
        assert!(matches!(&output[0], Decoded::Paste(text) if text == "first\r\nsecond"));
    }
    #[test]
    fn combines_console_utf16_surrogates() {
        let mut decoder = Decoder::default();
        let output: Vec<_> = "🙂"
            .encode_utf16()
            .flat_map(|unit| {
                decoder.key(Key {
                    code: 0,
                    modifiers: 0,
                    character: unit,
                })
            })
            .collect();
        assert!(matches!(&output[0], Decoded::Text(text) if text == "🙂"));
    }

    #[test]
    fn native_batches_preserve_a_complete_bracketed_paste() {
        let mut decoder = Decoder::default();
        let text = "'C:\\Temp\\a$x ` β.bin'";
        let bracketed = format!("\x1b[200~{text}\x1b[201~");
        assert_eq!(
            decoder.paste(&bracketed.encode_utf16().collect::<Vec<_>>()),
            Ok(text.to_owned())
        );
        let mut decoder = Decoder::default();
        let first = decoder
            .paste(&"\x1b[200~first\r".encode_utf16().collect::<Vec<_>>())
            .unwrap();
        let second = decoder
            .paste(&"\nsecond\x1b[201~".encode_utf16().collect::<Vec<_>>())
            .unwrap();
        assert_eq!(first + &second, "first\rsecond");
    }

    #[test]
    fn native_paste_preserves_tabs_and_crlf_across_record_batches() {
        let mut decoder = Decoder::default();
        let first = decoder
            .paste(&"first\r".encode_utf16().collect::<Vec<_>>())
            .unwrap();
        let second = decoder
            .paste(&"\n\tsecond".encode_utf16().collect::<Vec<_>>())
            .unwrap();
        assert_eq!(first + &second, "first\r\tsecond");
    }

    #[test]
    fn escape_followed_by_bracket_preserves_matched_prefix_on_mismatch_and_idle() {
        let mut decoder = Decoder::default();
        assert!(
            decoder
                .key(Key {
                    code: 27,
                    modifiers: 0,
                    character: 27,
                })
                .is_empty()
        );
        assert!(
            decoder
                .key(Key {
                    code: 219,
                    modifiers: 0,
                    character: b'[' as u16,
                })
                .is_empty()
        );
        let out = decoder.key(Key {
            code: 65,
            modifiers: 0,
            character: b'a' as u16,
        });
        assert_eq!(out.len(), 3);
        assert!(matches!(out[0], Decoded::Key(k) if k.code == 27));
        assert!(matches!(&out[1], Decoded::Text(t) if t == "["));
        assert!(matches!(&out[2], Decoded::Text(t) if t == "a"));

        let mut decoder = Decoder::default();
        let _ = decoder.key(Key {
            code: 27,
            modifiers: 0,
            character: 27,
        });
        let _ = decoder.key(Key {
            code: 219,
            modifiers: 0,
            character: b'[' as u16,
        });
        decoder.escape_deadline = Some(Instant::now() - Duration::from_millis(1));
        assert!(matches!(decoder.idle(), Some(Decoded::Key(k)) if k.code == 27));
        assert!(matches!(decoder.idle(), Some(Decoded::Text(t)) if t == "["));
        assert!(decoder.idle().is_none());
    }
}
