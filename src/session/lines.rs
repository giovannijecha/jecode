//! Plain chat uses cooked terminal input. Read at most one line ahead while
//! Goal work runs. Its next boundary can take a submitted line without waiting
//! for one; otherwise keep the ordinary synchronous stdin path.

use crate::input::read_line;
use std::collections::{VecDeque, hash_map::RandomState};
use std::hash::BuildHasher;
use std::io::{self, BufRead, Cursor, Read, StdinLock, Write};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::task::Poll;

pub(super) trait ChatInput: BufRead + Sized {
    fn prefetch(&mut self) -> Result<(), String> {
        Ok(())
    }

    fn ready_line(&mut self) -> Result<Poll<Option<String>>, String> {
        Ok(self
            .queued_line()
            .map_or(Poll::Pending, |line| Poll::Ready(Some(line))))
    }

    /// Present for the rest of the chat once a read-ahead started. Extra
    /// cooked lines can still be buffered after the reader has returned.
    fn chat_queue(&mut self) -> Option<&mut VecDeque<String>> {
        None
    }

    fn queued_line(&mut self) -> Option<String> {
        self.chat_queue().and_then(VecDeque::pop_front)
    }

    fn next_line(&mut self) -> Result<Option<String>, String> {
        match self.queued_line() {
            Some(line) => Ok(Some(line)),
            None => read_line(self),
        }
    }
}

/// A cooked reader cannot tell when a line was submitted relative to a
/// dialog's arrival. Its fresh prefix gives the dialog a place in the stream:
/// lines before the marked reply are chat, and lines after it arrived later.
pub(super) enum Reply {
    Direct,
    Prefixed(String),
    Fresh,
}

impl Reply {
    pub(super) fn new(input: &mut impl ChatInput) -> Self {
        if input.chat_queue().is_some() {
            let nonce = RandomState::new().hash_one(0_u8) & 0xffff_ffff_ffff;
            Self::Prefixed(format!("{nonce:012x}"))
        } else {
            Self::Direct
        }
    }

    pub(super) fn read(
        &mut self,
        input: &mut impl ChatInput,
        output: &mut impl Write,
        prompt: &str,
    ) -> Line {
        loop {
            if let Self::Prefixed(prefix) = self {
                writeln!(
                    output,
                    "Reply with {prefix} <reply>. Other lines are queued for chat."
                )
                .map_err(|error| error.to_string())?;
            }
            write!(output, "{prompt}")
                .and_then(|()| output.flush())
                .map_err(|error| error.to_string())?;
            let line = read_line(input)?;
            if matches!(self, Self::Direct) {
                return Ok(line);
            }
            let Some(line) = line.filter(|line| line.ends_with('\n')) else {
                return Ok(None);
            };
            let Self::Prefixed(prefix) = self else {
                return Ok(Some(line));
            };
            if let Some(reply) = line
                .strip_prefix(prefix.as_str())
                .and_then(|rest| rest.strip_prefix(' '))
            {
                if !reply.trim().is_empty() {
                    *self = Self::Fresh;
                }
                return Ok(Some(reply.to_owned()));
            }
            input
                .chat_queue()
                .expect("read-ahead queue")
                .push_back(line);
            writeln!(output, "Queued for chat.").map_err(|error| error.to_string())?;
        }
    }
}

type Line = Result<Option<String>, String>;
const DISCONNECTED: &str = "Plain terminal input stopped unexpectedly";

#[derive(Default)]
pub(super) struct Terminal {
    stdin: Option<StdinLock<'static>>,
    reading: Option<Receiver<Line>>,
    eof: bool,
    queued: Option<VecDeque<String>>,
    buffer: Cursor<Vec<u8>>,
}

impl Terminal {
    fn received(&mut self, line: Line) -> Line {
        self.reading = None;
        // The shared line reader returns a partial final line only after EOF.
        self.eof =
            matches!(&line, Ok(text) if text.as_ref().is_none_or(|line| !line.ends_with('\n')));
        line
    }

    fn ready(&mut self) -> Result<Poll<Option<String>>, String> {
        if self.eof {
            return Ok(Poll::Ready(None));
        }
        let Some(reading) = &self.reading else {
            return Ok(Poll::Pending);
        };
        match reading.try_recv() {
            Ok(line) => self.received(line).map(Poll::Ready),
            Err(TryRecvError::Empty) => Ok(Poll::Pending),
            Err(TryRecvError::Disconnected) => Err(DISCONNECTED.into()),
        }
    }
}

impl ChatInput for Terminal {
    fn prefetch(&mut self) -> Result<(), String> {
        if self.reading.is_none()
            && self.queued.as_ref().is_none_or(VecDeque::is_empty)
            && !self.eof
        {
            // Pass ownership of the next cooked line to one reader. A read
            // already in progress may remain blocked only until CLI exit.
            self.stdin = None;
            let (send, receive) = mpsc::channel();
            std::thread::Builder::new()
                .name("jecode-plain-input".into())
                .spawn(move || {
                    let line = read_line(&mut io::stdin().lock());
                    let _ = send.send(line);
                })
                .map_err(|error| format!("Could not start plain input: {error}"))?;
            self.reading = Some(receive);
            self.queued.get_or_insert_with(VecDeque::new);
        }
        Ok(())
    }

    fn ready_line(&mut self) -> Result<Poll<Option<String>>, String> {
        match self.queued_line() {
            Some(line) => Ok(Poll::Ready(Some(line))),
            None => self.ready(),
        }
    }

    fn chat_queue(&mut self) -> Option<&mut VecDeque<String>> {
        self.queued.as_mut()
    }
}

impl Read for Terminal {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        if output.is_empty() {
            return Ok(0);
        }
        let available = self.fill_buf()?;
        let len = available.len().min(output.len());
        output[..len].copy_from_slice(&available[..len]);
        self.consume(len);
        Ok(len)
    }
}

impl BufRead for Terminal {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        if let Some(reading) = &self.reading {
            let line = reading.recv().map_err(|_| io::Error::other(DISCONNECTED))?;
            let line = self
                .received(line)
                .map_err(io::Error::other)?
                .unwrap_or_default();
            self.buffer = Cursor::new(line.into_bytes());
        }
        if !self.buffer.fill_buf()?.is_empty() || self.eof {
            return self.buffer.fill_buf();
        }
        self.stdin
            .get_or_insert_with(|| io::stdin().lock())
            .fill_buf()
    }

    fn consume(&mut self, amount: usize) {
        if let Some(stdin) = &mut self.stdin {
            stdin.consume(amount);
        } else {
            self.buffer.consume(amount);
        }
    }
}

#[cfg(test)]
pub(super) struct Blocking<'a, R>(pub(super) &'a mut R);

#[cfg(test)]
impl<R: BufRead> ChatInput for Blocking<'_, R> {}

#[cfg(test)]
impl<R: BufRead> Read for Blocking<'_, R> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        self.0.read(output)
    }
}

#[cfg(test)]
impl<R: BufRead> BufRead for Blocking<'_, R> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        self.0.fill_buf()
    }

    fn consume(&mut self, amount: usize) {
        self.0.consume(amount);
    }
}

#[cfg(test)]
mod tests;
