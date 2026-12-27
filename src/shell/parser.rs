use super::builtins::{SET_USAGE, set_option};
use super::lexer::{Part, Spanned, Token, Word};

#[derive(Default)]
pub(super) struct Simple {
    pub arguments: Vec<Argument>,
    pub redirects: Vec<Redirect>,
}

pub(super) enum Argument {
    Word(Word),
    InputProcess(String),
}

pub(super) struct Redirect {
    pub stream: u8,
    pub mode: &'static str,
    pub target: Word,
}

pub(super) enum Command {
    Simple(Simple),
    Compound(Compound, Vec<Redirect>),
}

pub(super) enum Compound {
    For {
        name: Word,
        values: Vec<Word>,
        body: List,
    },
    CountedFor {
        init: Word,
        name: Word,
        limit: Word,
        increment: Word,
        body: List,
    },
    Loop {
        until: bool,
        condition: List,
        body: List,
    },
    If {
        branches: Vec<(List, List)>,
        otherwise: Option<List>,
    },
    Group(List),
    Subshell(List),
}

pub(super) type Pipeline = Vec<Command>;

pub(super) struct AndOr {
    pub first: Pipeline,
    pub rest: Vec<(&'static str, Pipeline)>,
}

/// One command list entry. A background entry keeps its source text, which a
/// child shell expands and runs.
pub(super) struct Item {
    pub and_or: AndOr,
    pub background: Option<String>,
}

pub(super) type List = Vec<Item>;

const CLOSERS: [&str; 7] = ["do", "done", "then", "else", "elif", "fi", "}"];
pub(super) const COUNTED_FOR: &str = "for: expected 'for ((NAME=START; NAME<LIMIT; NAME++)); do'";

pub(super) fn parse(script: &str, tokens: &[Spanned]) -> Result<List, String> {
    let mut parser = Parser {
        script,
        tokens,
        index: 0,
        depth: 0,
    };
    let list = parser.list()?;
    match parser.peek() {
        None => Ok(list),
        Some(token) => Err(unexpected(token)),
    }
}

/// In `$(...)` a lone input redirection would be Bash's file-read shorthand,
/// not a redirection to an otherwise empty command.
pub(super) fn is_bare_input_redirect(list: &List) -> bool {
    let [item] = list.as_slice() else {
        return false;
    };
    item.background.is_none()
        && item.and_or.rest.is_empty()
        && matches!(item.and_or.first.as_slice(), [Command::Simple(simple)]
            if simple.arguments.is_empty()
                && matches!(simple.redirects.as_slice(), [redirect] if redirect.mode == "<"))
}

struct Parser<'a> {
    script: &'a str,
    tokens: &'a [Spanned],
    index: usize,
    depth: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.index).map(|spanned| &spanned.token)
    }

    fn op_is(&self, op: &str) -> bool {
        matches!(self.peek(), Some(Token::Op(found)) if *found == op)
    }

    fn word_is(&self, keyword: &str) -> bool {
        matches!(self.tokens.get(self.index), Some(Spanned { token: Token::Word(word), bare: true, .. })
            if literal(word) == Some(keyword))
    }

    fn eat_op(&mut self, op: &str) -> bool {
        let found = self.op_is(op);
        self.index += usize::from(found);
        found
    }

    fn eat_word(&mut self, keyword: &str) -> bool {
        let found = self.word_is(keyword);
        self.index += usize::from(found);
        found
    }

    fn take_word(&mut self) -> Option<Word> {
        let Some(Token::Word(word)) = self.peek() else {
            return None;
        };
        let word = word.clone();
        self.index += 1;
        Some(word)
    }

    fn skip_separators(&mut self) {
        while self.eat_op(";") {}
    }

    fn list(&mut self) -> Result<List, String> {
        if self.depth > super::MAX_NESTING {
            return Err("shell commands nested too deeply".into());
        }
        self.depth += 1;
        let mut items = Vec::new();
        loop {
            self.skip_separators();
            match self.peek() {
                None | Some(Token::Op(")")) => break,
                Some(_) if CLOSERS.iter().any(|closer| self.word_is(closer)) => break,
                _ => {}
            }
            let start = self.tokens[self.index].start;
            let first_token = self.index;
            let and_or = self.and_or()?;
            let end = self.tokens[self.index - 1].end;
            let last_token = self.index;
            let background = self.eat_op("&");
            if !background && !self.eat_op(";") {
                match self.peek() {
                    None | Some(Token::Op(")")) => {}
                    Some(token) => return Err(unexpected(token)),
                }
            }
            items.push(Item {
                and_or,
                background: background
                    .then(|| self.background_source(start, end, first_token, last_token)),
            });
        }
        self.depth -= 1;
        Ok(items)
    }

    /// The source of a background item spanning `start..end` and owning the
    /// tokens `first..last`. An earlier command's here-document body can lie
    /// inside that span and is left out; the item's own bodies that come after
    /// the span follow it.
    fn background_source(&self, start: usize, end: usize, first: usize, last: usize) -> String {
        let mut source = String::new();
        let mut copied = start;
        for (body_start, body_end) in self.tokens[..first]
            .iter()
            .filter_map(|token| token.body)
            .filter(|(body_start, body_end)| *body_start >= start && *body_end <= end)
        {
            source.push_str(&self.script[copied..body_start]);
            copied = body_end;
        }
        source.push_str(&self.script[copied..end]);
        let mut appended = false;
        for (body_start, body_end) in self.tokens[first..last]
            .iter()
            .filter_map(|token| token.body)
            .filter(|(body_start, _)| *body_start >= end)
        {
            if !appended {
                source.push('\n');
                appended = true;
            }
            source.push_str(&self.script[body_start..body_end]);
        }
        source
    }

    fn and_or(&mut self) -> Result<AndOr, String> {
        let first = self.pipeline()?;
        let mut rest = Vec::new();
        while let Some(Token::Op(op @ ("&&" | "||"))) = self.peek() {
            let op = *op;
            self.index += 1;
            rest.push((op, self.pipeline()?));
        }
        Ok(AndOr { first, rest })
    }

    fn pipeline(&mut self) -> Result<Pipeline, String> {
        let mut stages = vec![self.command()?];
        while self.eat_op("|") {
            stages.push(self.command()?);
        }
        Ok(stages)
    }

    fn command(&mut self) -> Result<Command, String> {
        let compound = match self.peek() {
            None => return Err("incomplete command list".into()),
            Some(Token::Op("(")) => {
                self.index += 1;
                let list = self.list()?;
                if !self.eat_op(")") {
                    return Err("missing subshell ')'".into());
                }
                Compound::Subshell(list)
            }
            Some(token @ Token::Op(op)) if !redirect_op(op) => return Err(unexpected(token)),
            Some(_) if self.word_is("{") => {
                self.index += 1;
                let body = self.list()?;
                if !self.eat_word("}") {
                    return Err("brace group: missing '}'".into());
                }
                if body.is_empty() {
                    return Err("brace group: expected a command".into());
                }
                Compound::Group(body)
            }
            Some(_) if self.word_is("for") => self.for_loop()?,
            Some(_) if self.word_is("while") || self.word_is("until") => {
                let until = self.word_is("until");
                self.index += 1;
                let condition = self.condition("loop")?;
                if !self.eat_word("do") {
                    return Err("loop: expected do".into());
                }
                let body = self.list()?;
                if !self.eat_word("done") {
                    return Err("loop: missing done".into());
                }
                Compound::Loop {
                    until,
                    condition,
                    body,
                }
            }
            Some(_) if self.word_is("if") => self.if_command()?,
            Some(token) if CLOSERS.iter().any(|closer| self.word_is(closer)) => {
                return Err(unexpected(token));
            }
            _ => return self.simple().map(Command::Simple),
        };
        let mut redirects = Vec::new();
        while let Some(Token::Op(op)) = self.peek()
            && redirect_op(op)
        {
            redirects.push(self.redirect()?);
        }
        if let Some(token @ Token::Word(_)) = self.peek() {
            return Err(unexpected(token));
        }
        Ok(Command::Compound(compound, redirects))
    }

    fn condition(&mut self, name: &str) -> Result<List, String> {
        let condition = self.list()?;
        if condition.is_empty() {
            return Err(format!("{name}: expected a condition"));
        }
        Ok(condition)
    }

    fn simple(&mut self) -> Result<Simple, String> {
        let mut simple = Simple::default();
        let mut command_seen = false;
        let mut set_arguments = None;
        loop {
            match self.peek() {
                Some(Token::Word(word)) => {
                    if !command_seen && !assignment_word(word) {
                        if self.word_is("!") {
                            return Err("unsupported shell syntax: pipeline negation (!)".into());
                        }
                        if self.word_is("continue") {
                            return Err("unsupported shell syntax: continue".into());
                        }
                        command_seen = true;
                        if literal(word) == Some("set") {
                            set_arguments = Some(simple.arguments.len() + 1);
                        }
                    }
                    simple.arguments.push(Argument::Word(word.clone()));
                    self.index += 1;
                }
                Some(token @ Token::InputProcess(script)) => {
                    if simple.arguments.is_empty() {
                        return Err(unexpected(token));
                    }
                    command_seen = true;
                    simple
                        .arguments
                        .push(Argument::InputProcess(script.clone()));
                    self.index += 1;
                }
                Some(Token::Op(op)) if redirect_op(op) => {
                    simple.redirects.push(self.redirect()?);
                }
                _ => break,
            }
        }
        if let Some(start) = set_arguments {
            validate_static_set(&simple.arguments[start..])?;
        }
        Ok(simple)
    }

    fn redirect(&mut self) -> Result<Redirect, String> {
        let Some(Token::Op(op)) = self.peek() else {
            unreachable!()
        };
        let op = *op;
        self.index += 1;
        let (stream, mode) = match op {
            ">&2" | "2>&1" => {
                return Ok(Redirect {
                    stream: if op == ">&2" { 1 } else { 2 },
                    mode: op,
                    target: Word(Vec::new()),
                });
            }
            "2>" => (2, ">"),
            "2>>" => (2, ">>"),
            // Stream 3 stands for stdout and stderr together.
            "&>" => (3, ">"),
            "&>>" => (3, ">>"),
            "<<" | "<<<" => (0, op),
            mode => (if mode == "<" { 0 } else { 1 }, mode),
        };
        if let Some(Token::InputProcess(_)) = self.peek() {
            return Err(
                "input process substitution cannot be a redirection target; \
                 pass <(command) as an argument or pipe the command"
                    .into(),
            );
        }
        let target = self.take_word().ok_or("redirection needs a path")?;
        Ok(Redirect {
            stream,
            mode,
            target,
        })
    }

    fn for_loop(&mut self) -> Result<Compound, String> {
        self.index += 1;
        if self.op_is("(") {
            return self.counted_for();
        }
        let header = "for: expected 'for NAME in WORDS; do'";
        let name = self.take_word().ok_or(header)?;
        if !self.eat_word("in") {
            return Err(header.into());
        }
        let mut values = Vec::new();
        while let Some(value) = self.take_word() {
            values.push(value);
        }
        self.skip_separators();
        if !self.eat_word("do") {
            return Err(header.into());
        }
        let body = self.list()?;
        if !self.eat_word("done") {
            return Err("for: missing done".into());
        }
        Ok(Compound::For { name, values, body })
    }

    fn counted_for(&mut self) -> Result<Compound, String> {
        let mut header = || -> Option<(Word, Word, Word, Word)> {
            (self.eat_op("(") && self.eat_op("(")).then_some(())?;
            let init = self.take_word()?;
            self.eat_op(";").then_some(())?;
            let name = self.take_word()?;
            self.eat_op("<").then_some(())?;
            let limit = self.take_word()?;
            self.eat_op(";").then_some(())?;
            let increment = self.take_word()?;
            (self.eat_op(")") && self.eat_op(")")).then_some(())?;
            self.skip_separators();
            self.eat_word("do")
                .then_some((init, name, limit, increment))
        };
        let (init, name, limit, increment) = header().ok_or(COUNTED_FOR)?;
        let body = self.list()?;
        if !self.eat_word("done") {
            return Err("for: missing done".into());
        }
        Ok(Compound::CountedFor {
            init,
            name,
            limit,
            increment,
            body,
        })
    }

    fn if_command(&mut self) -> Result<Compound, String> {
        self.index += 1;
        let mut branches = Vec::new();
        loop {
            let condition = self.condition("if")?;
            if !self.eat_word("then") {
                return Err("if: expected then".into());
            }
            branches.push((condition, self.list()?));
            if !self.eat_word("elif") {
                break;
            }
        }
        let otherwise = if self.eat_word("else") {
            Some(self.list()?)
        } else {
            None
        };
        if !self.eat_word("fi") {
            return Err("if: missing fi".into());
        }
        Ok(Compound::If {
            branches,
            otherwise,
        })
    }
}

fn redirect_op(op: &str) -> bool {
    matches!(
        op,
        ">" | ">>" | "<" | "2>" | "2>>" | ">&2" | "2>&1" | "&>" | "&>>" | "<<" | "<<<"
    )
}

fn unexpected(token: &Token) -> String {
    match token {
        Token::Op(op) => format!("unexpected '{op}'"),
        Token::InputProcess(_) => {
            "input process substitution needs a command argument position".into()
        }
        Token::Word(Word(parts)) => match parts.as_slice() {
            [Part::Literal(text)] => format!("unexpected '{text}'"),
            _ => "unexpected word".into(),
        },
    }
}

fn literal(word: &Word) -> Option<&str> {
    match word.0.as_slice() {
        [] => Some(""),
        [Part::Literal(text)] => Some(text),
        _ => None,
    }
}

/// The leading literal fixes the resulting field as an assignment, unless
/// `$@` can produce additional fields that change the command name.
fn assignment_word(word: &Word) -> bool {
    matches!(word.0.first(), Some(Part::Literal(text)) if super::assignment(text))
        && !word.0.contains(&Part::AllArguments)
}

fn validate_static_set(args: &[Argument]) -> Result<(), &'static str> {
    let mut required = 0;
    for arg in args {
        let Argument::Word(word) = arg else {
            return Err(SET_USAGE);
        };
        if word.0 == [Part::AllArguments] {
            continue;
        }
        required += 1;
        if required > 1 || literal(word).is_some_and(|option| set_option(option).is_none()) {
            return Err(SET_USAGE);
        }
    }
    Ok(())
}
