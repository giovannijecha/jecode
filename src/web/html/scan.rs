pub(super) enum Token<'a> {
    Text(&'a str),
    Tag {
        name: &'a str,
        attrs: &'a str,
        closing: bool,
    },
}

pub(super) struct Scanner<'a> {
    rest: &'a str,
    pub complete: bool,
}

impl<'a> Scanner<'a> {
    pub fn new(source: &'a str) -> Self {
        Self {
            rest: source,
            complete: true,
        }
    }

    fn skip_until(&mut self, delimiter: &str) {
        if let Some((_, rest)) = self.rest.split_once(delimiter) {
            self.rest = rest;
        } else {
            self.rest = "";
            self.complete = false;
        }
    }

    // Raw text can contain arbitrary '<', quotes and apparent tags. Only a
    // matching end tag can return the scanner to normal HTML tokenization.
    pub fn raw_text(&mut self, name: &str) -> &'a str {
        for (index, _) in self.rest.match_indices("</") {
            let end = &self.rest[index + 2..];
            if end
                .get(..name.len())
                .is_some_and(|s| s.eq_ignore_ascii_case(name))
                && end
                    .as_bytes()
                    .get(name.len())
                    .is_some_and(|b| b.is_ascii_whitespace() || matches!(b, b'>' | b'/'))
            {
                let text = &self.rest[..index];
                self.rest = &end[name.len()..];
                self.skip_until(">");
                return text;
            }
        }
        self.complete = false;
        std::mem::take(&mut self.rest)
    }
}

impl<'a> Iterator for Scanner<'a> {
    type Item = Token<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        while !self.rest.is_empty() {
            let source = self.rest;
            if let Some(comment) = source.strip_prefix("<!--") {
                self.rest = comment;
                self.skip_until("-->");
                continue;
            }
            // A literal less-than sign (e.g. in preformatted examples) is text.
            if !source.starts_with('<')
                || !source
                    .as_bytes()
                    .get(1)
                    .is_some_and(|b| b.is_ascii_alphabetic() || matches!(b, b'/' | b'!' | b'?'))
            {
                let len = source.find('<').unwrap_or(source.len()).max(1);
                self.rest = &source[len..];
                return Some(Token::Text(&source[..len]));
            }
            let Some(close) = tag_end(source.as_bytes(), 1) else {
                self.rest = "";
                self.complete = false;
                return Some(Token::Text(source));
            };
            let raw = &source[1..close];
            self.rest = &source[close + 1..];
            if raw.starts_with(['!', '?']) {
                continue;
            }
            let closing = raw.starts_with('/');
            let content = raw.strip_prefix('/').unwrap_or(raw).trim_start();
            let end = content
                .find(|ch: char| ch.is_ascii_whitespace() || ch == '/')
                .unwrap_or(content.len());
            let (name, attrs) = content.split_at(end);
            return Some(Token::Tag {
                name,
                attrs,
                closing,
            });
        }
        None
    }
}

fn tag_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut quote = 0;
    for (index, &byte) in bytes.iter().enumerate().skip(start) {
        if quote != 0 {
            if byte == quote {
                quote = 0;
            }
        } else if byte == b'\'' || byte == b'"' {
            quote = byte;
        } else if byte == b'>' {
            return Some(index);
        }
    }
    None
}

pub(super) fn attribute<'a>(input: &'a str, wanted: &str) -> Option<&'a str> {
    let bytes = input.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        while index < bytes.len() && (bytes[index].is_ascii_whitespace() || bytes[index] == b'/') {
            index += 1;
        }
        let start = index;
        while index < bytes.len()
            && !bytes[index].is_ascii_whitespace()
            && !matches!(bytes[index], b'=' | b'/' | b'>')
        {
            index += 1;
        }
        if index == start {
            index += 1;
            continue;
        }
        let name = &input[start..index];
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        if bytes.get(index) != Some(&b'=') {
            if name.eq_ignore_ascii_case(wanted) {
                return Some("");
            }
            continue;
        }
        index += 1;
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        let value = if let Some(&quote @ (b'\'' | b'"')) = bytes.get(index) {
            index += 1;
            let start = index;
            while index < bytes.len() && bytes[index] != quote {
                index += 1;
            }
            let value = &input[start..index];
            if index < bytes.len() {
                index += 1;
            }
            value
        } else {
            let start = index;
            while index < bytes.len() && !bytes[index].is_ascii_whitespace() && bytes[index] != b'>'
            {
                index += 1;
            }
            &input[start..index]
        };
        if name.eq_ignore_ascii_case(wanted) {
            return Some(value);
        }
    }
    None
}
