#[path = "heredoc.rs"]
mod heredoc;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Token {
    Word(Word),
    InputProcess(String),
    Op(&'static str),
}

/// A token and its byte range in the script, so a command can be handed to a
/// child shell as written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spanned {
    pub token: Token,
    pub start: usize,
    pub end: usize,
    /// An unquoted, unescaped word can be a shell keyword.
    pub bare: bool,
    /// Original here-document body and closing line, if this is its target.
    pub body: Option<(usize, usize)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Word(pub Vec<Part>);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Part {
    Literal(String),
    Variable(String),
    VariableDefault {
        name: String,
        fallback: String,
        if_empty: bool,
    },
    Status,
    Positional(usize),
    AllArguments,
    Pid,
    LastBackground,
    Command(String),
    /// An unquoted `*`, `?`, `[` or `]`, for pathname expansion.
    Glob(char),
}

struct Cursor<'a> {
    source: &'a str,
    chars: std::iter::Peekable<std::str::Chars<'a>>,
    position: usize,
    substitution_depth: usize,
}

impl Iterator for Cursor<'_> {
    type Item = char;

    fn next(&mut self) -> Option<char> {
        let ch = self.chars.next()?;
        self.position += ch.len_utf8();
        Some(ch)
    }
}

impl<'a> Cursor<'a> {
    fn new(source: &'a str, substitution_depth: usize) -> Self {
        Self {
            substitution_depth,
            source,
            chars: source.chars().peekable(),
            position: 0,
        }
    }

    fn peek(&mut self) -> Option<char> {
        self.chars.peek().copied()
    }

    fn rest(&self) -> &'a str {
        &self.source[self.position..]
    }

    /// Moves forward by `length` bytes, which must end on a character boundary.
    fn advance(&mut self, length: usize) {
        let target = self.position + length;
        while self.position < target && self.next().is_some() {}
    }
}

#[derive(Default)]
struct Pending {
    word: Vec<Part>,
    literal: String,
    /// Unquoted characters of the word; quoted ones are recorded as NUL.
    unquoted: String,
    started: bool,
    /// The word so far is unquoted literal text, so `2>` names a descriptor.
    plain: bool,
    start: usize,
}

impl Pending {
    fn begin(&mut self, at: usize) {
        if !self.started {
            self.started = true;
            self.plain = true;
            self.start = at;
        }
    }

    fn quoted(&mut self, at: usize) {
        self.begin(at);
        self.plain = false;
    }

    fn flush(&mut self, tokens: &mut Vec<Spanned>, end: usize) -> Result<(), String> {
        if !self.started {
            return Ok(());
        }
        if brace_expansion(&self.unquoted) {
            return Err("unsupported shell syntax: brace expansion".into());
        }
        if !self.literal.is_empty() {
            self.word
                .push(Part::Literal(std::mem::take(&mut self.literal)));
        }
        tokens.push(Spanned {
            token: Token::Word(Word(std::mem::take(&mut self.word))),
            start: self.start,
            end,
            bare: self.plain,
            body: None,
        });
        self.unquoted.clear();
        self.started = false;
        Ok(())
    }

    /// Takes an unquoted `1` or `2` written directly before a redirection.
    fn descriptor(&mut self) -> Option<u8> {
        if !self.started || !self.plain || !self.word.is_empty() {
            return None;
        }
        let fd = match self.literal.as_str() {
            "1" => 1,
            "2" => 2,
            _ => return None,
        };
        self.literal.clear();
        self.unquoted.clear();
        self.started = false;
        Some(fd)
    }
}

pub fn tokenize(script: &str) -> Result<Vec<Spanned>, String> {
    lex(&mut Cursor::new(script, 0), None).map(|(tokens, _)| tokens)
}

#[derive(Clone, Copy)]
enum Substitution {
    Command,
    InputProcess,
}

/// A substitution has its own quoting and here-documents. It ends at an
/// unquoted `)` outside any parenthesized commands in that substitution.
fn lex(
    chars: &mut Cursor<'_>,
    kind: Option<Substitution>,
) -> Result<(Vec<Spanned>, usize), String> {
    let mut tokens = Vec::new();
    let mut pending = Pending::default();
    let mut quote = None;
    let mut documents = Vec::new();
    let mut parentheses = 0;
    let end = loop {
        let at = chars.position;
        let Some(ch) = chars.next() else { break at };
        if quote != Some('\'')
            && ch == '$'
            && let Some(next) = chars.peek()
            && let Some(part) = variable(next, chars)?
        {
            pending.quoted(at);
            if !pending.literal.is_empty() {
                pending
                    .word
                    .push(Part::Literal(std::mem::take(&mut pending.literal)));
            }
            pending.word.push(part);
            pending.unquoted.push('\0');
            continue;
        }
        if quote == Some('\'') {
            if ch == '\'' {
                quote = None;
            } else {
                pending.literal.push(ch);
                pending.unquoted.push('\0');
            }
            continue;
        }
        if ch == '\\' {
            match chars.next() {
                Some('\n') => {}
                Some(next) => {
                    pending.quoted(at);
                    if quote == Some('"') && !matches!(next, '$' | '"' | '\\') {
                        pending.literal.push('\\');
                    }
                    pending.literal.push(next);
                    pending.unquoted.push('\0');
                }
                None => return Err("trailing backslash".into()),
            }
            continue;
        }
        if ch == '"' {
            quote = if quote == Some('"') { None } else { Some('"') };
            pending.quoted(at);
            continue;
        }
        if quote.is_none() && ch == '\'' {
            quote = Some('\'');
            pending.quoted(at);
            continue;
        }
        if ch == '`' {
            return Err(format!("unsupported shell syntax: {ch}"));
        }
        if quote.is_none() {
            if ch == '#' && !pending.started {
                for c in chars.by_ref() {
                    if c == '\n' {
                        break;
                    }
                }
                separator(&mut tokens, chars.position);
                heredoc::bodies(
                    chars,
                    &mut tokens,
                    &mut documents,
                    kind.is_some() && parentheses == 0,
                )?;
                continue;
            }
            if ch.is_whitespace() {
                pending.flush(&mut tokens, at)?;
                if ch == '\n' {
                    separator(&mut tokens, at);
                    heredoc::bodies(
                        chars,
                        &mut tokens,
                        &mut documents,
                        kind.is_some() && parentheses == 0,
                    )?;
                }
                continue;
            }
            if ch == '<' && chars.peek() == Some('<') {
                pending.flush(&mut tokens, at)?;
                chars.next();
                heredoc::start(chars, &mut tokens, at, &mut documents)?;
                continue;
            }
            if ch == '<' && chars.peek() == Some('(') {
                if pending.started {
                    return Err(
                        "input process substitution must be a separate command argument".into(),
                    );
                }
                chars.next();
                let script = substitution(chars, Substitution::InputProcess)?;
                if chars
                    .peek()
                    .is_some_and(|c| !c.is_whitespace() && !";&|<>()".contains(c))
                {
                    return Err(
                        "input process substitution must be a separate command argument".into(),
                    );
                }
                tokens.push(Spanned {
                    token: Token::InputProcess(script),
                    start: at,
                    end: chars.position,
                    bare: false,
                    body: None,
                });
                continue;
            }
            if ";&|<>()".contains(ch) {
                if kind.is_some() {
                    match ch {
                        '(' => parentheses += 1,
                        ')' if parentheses == 0 => break at,
                        ')' => parentheses -= 1,
                        _ => {}
                    }
                }
                let fd = if ch == '>' {
                    pending.descriptor()
                } else {
                    None
                };
                pending.flush(&mut tokens, at)?;
                let op = operator(ch, fd, chars)?;
                tokens.push(Spanned {
                    token: Token::Op(op),
                    start: at,
                    end: chars.position,
                    bare: false,
                    body: None,
                });
                continue;
            }
            pending.unquoted.push(ch);
            if matches!(ch, '*' | '?' | '[' | ']') {
                pending.begin(at);
                if !pending.literal.is_empty() {
                    pending
                        .word
                        .push(Part::Literal(std::mem::take(&mut pending.literal)));
                }
                pending.word.push(Part::Glob(ch));
                continue;
            }
        } else {
            pending.unquoted.push('\0');
        }
        pending.begin(at);
        pending.literal.push(ch);
    };
    if quote.is_some() {
        return Err("unterminated quote".into());
    }
    if let Some(document) = documents.first() {
        return Err(format!(
            "here-document needs its body on the following lines, ending with a {} line",
            document.delimiter()
        ));
    }
    if let Some(kind) = kind
        && end == chars.position
    {
        let name = match kind {
            Substitution::Command => "command",
            Substitution::InputProcess => "input process",
        };
        return Err(format!("unterminated {name} substitution"));
    }
    pending.flush(&mut tokens, end)?;
    Ok((tokens, end))
}

/// A newline or comment ends a command, except directly after `&&`, `||` or
/// `|`, where the command list continues on the next line.
fn separator(tokens: &mut Vec<Spanned>, at: usize) {
    if !matches!(
        tokens.last(),
        Some(Spanned {
            token: Token::Op("&&" | "||" | "|"),
            ..
        })
    ) {
        tokens.push(Spanned {
            token: Token::Op(";"),
            start: at,
            end: at,
            bare: false,
            body: None,
        });
    }
}

fn operator(ch: char, fd: Option<u8>, chars: &mut Cursor<'_>) -> Result<&'static str, String> {
    let errors = fd == Some(2);
    Ok(match (ch, chars.peek()) {
        ('>', Some('(')) => {
            return Err("unsupported shell syntax: output process substitution".into());
        }
        ('>', Some('&')) => {
            chars.next();
            match chars.next() {
                Some('2') if !errors => ">&2",
                Some('1') if errors => "2>&1",
                _ => {
                    return Err("only 1>&2 and 2>&1 descriptor redirections are supported".into());
                }
            }
        }
        ('&', Some('&')) => {
            chars.next();
            "&&"
        }
        ('&', Some('>')) => {
            chars.next();
            if chars.peek() == Some('>') {
                chars.next();
                "&>>"
            } else {
                "&>"
            }
        }
        ('|', Some('|')) => {
            chars.next();
            "||"
        }
        ('>', Some('>')) => {
            chars.next();
            if errors { "2>>" } else { ">>" }
        }
        ('>', _) if errors => "2>",
        (';', _) => ";",
        ('(', _) => "(",
        (')', _) => ")",
        ('|', _) => "|",
        ('>', _) => ">",
        ('<', _) => "<",
        ('&', _) => "&",
        _ => unreachable!(),
    })
}

fn variable(next: char, chars: &mut Cursor<'_>) -> Result<Option<Part>, String> {
    Ok(Some(match next {
        '?' => {
            chars.next();
            Part::Status
        }
        '$' => {
            chars.next();
            Part::Pid
        }
        '!' => {
            chars.next();
            Part::LastBackground
        }
        '@' => {
            chars.next();
            Part::AllArguments
        }
        '(' => {
            chars.next();
            if chars.rest().trim_start_matches("\\\n").starts_with('(') {
                return Err("unsupported shell syntax: arithmetic expansion ($((...)))".into());
            }
            Part::Command(substitution(chars, Substitution::Command)?)
        }
        '{' => {
            chars.next();
            braced_variable(chars)?
        }
        digit if digit.is_ascii_digit() => {
            chars.next();
            Part::Positional(digit.to_digit(10).unwrap() as usize)
        }
        start if start == '_' || start.is_ascii_alphabetic() => {
            let name = identifier_prefix(chars.rest());
            chars.advance(name.len());
            Part::Variable(name.to_owned())
        }
        _ => return Ok(None),
    }))
}

/// Leading ASCII shell identifier, or the empty string if none starts here.
pub(super) fn identifier_prefix(text: &str) -> &str {
    let [first, rest @ ..] = text.as_bytes() else {
        return "";
    };
    if *first != b'_' && !first.is_ascii_alphabetic() {
        return "";
    }
    let length = 1 + rest
        .iter()
        .take_while(|byte| **byte == b'_' || byte.is_ascii_alphanumeric())
        .count();
    &text[..length]
}

fn braced_variable(chars: &mut Cursor<'_>) -> Result<Part, String> {
    let (text, _) = chars
        .rest()
        .split_once('}')
        .ok_or("unterminated parameter expansion")?;
    let name = identifier_prefix(text);
    let suffix = &text[name.len()..];
    let unsupported = || {
        "unsupported parameter expansion: use ${NAME}, ${NAME-default} or ${NAME:-default}"
            .to_owned()
    };
    if name.is_empty() {
        return Err(unsupported());
    }
    chars.advance(text.len() + 1);
    if suffix.is_empty() {
        Ok(Part::Variable(name.to_owned()))
    } else {
        let (if_empty, fallback) = if let Some(fallback) = suffix.strip_prefix(":-") {
            (true, fallback)
        } else if let Some(fallback) = suffix.strip_prefix('-') {
            (false, fallback)
        } else {
            return Err(unsupported());
        };
        Ok(Part::VariableDefault {
            name: name.to_owned(),
            fallback: fallback.to_owned(),
            if_empty,
        })
    }
}

/// Validates the whole child script now, not when it is expanded at runtime.
fn substitution(chars: &mut Cursor<'_>, kind: Substitution) -> Result<String, String> {
    let start = chars.position;
    // Even an unterminated chain of `$(` recurses before any child is parsed.
    if chars.substitution_depth >= super::MAX_NESTING {
        return Err("shell substitutions nested too deeply".into());
    }
    chars.substitution_depth += 1;
    let (tokens, end) = lex(chars, Some(kind))?;
    chars.substitution_depth -= 1;
    let list = super::parser::parse(chars.source, &tokens)?;
    if matches!(kind, Substitution::Command) && super::parser::is_bare_input_redirect(&list) {
        return Err("unsupported shell syntax: read a file with $(<path); use $(cat <path)".into());
    }
    Ok(chars.source[start..end].to_owned())
}

/// Detects unquoted `{a,b}` or `{1..3}`, which Bash would expand. Literal
/// braces such as `{}` and `HEAD@{1}` stay ordinary word characters.
fn brace_expansion(unquoted: &str) -> bool {
    let mut open = None;
    for (index, ch) in unquoted.char_indices() {
        match ch {
            '{' => open = Some(index),
            '}' => {
                if let Some(start) = open.take() {
                    let inner = &unquoted[start + 1..index];
                    if inner.contains(',') || inner.contains("..") {
                        return true;
                    }
                }
            }
            _ => {}
        }
    }
    false
}
