//! Plain chat uses cooked terminal input. Read at most one line ahead while
//! Goal work runs. Its next boundary can take a submitted line without waiting
//! for one; otherwise keep the ordinary synchronous stdin path.

use crate::input::read_line;
use std::io::{self, BufRead, Cursor, Read, StdinLock};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::task::Poll;

pub(super) trait ChatInput: BufRead + Sized {
    fn prefetch(&mut self) -> Result<(), String> {
        Ok(())
    }

    fn ready_line(&mut self) -> Result<Poll<Option<String>>, String> {
        Ok(Poll::Pending)
    }

    fn keep_ready_line(&mut self) -> Result<(), String> {
        Ok(())
    }

    fn next_line(&mut self) -> Result<Option<String>, String> {
        read_line(self)
    }
}

type Line = Result<Option<String>, String>;
const DISCONNECTED: &str = "Plain terminal input stopped unexpectedly";

#[derive(Default)]
pub(super) struct Terminal {
    stdin: Option<StdinLock<'static>>,
    reading: Option<Receiver<Line>>,
    eof: bool,
    deferred: Option<String>,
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
        if self.reading.is_none() && self.deferred.is_none() && !self.eof {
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
        }
        Ok(())
    }

    fn ready_line(&mut self) -> Result<Poll<Option<String>>, String> {
        match self.deferred.take() {
            Some(line) => Ok(Poll::Ready(Some(line))),
            None => self.ready(),
        }
    }

    fn keep_ready_line(&mut self) -> Result<(), String> {
        // A submitted chat line isn't a reply to a question shown afterward.
        if self.deferred.is_none()
            && let Poll::Ready(Some(line)) = self.ready()?
        {
            self.deferred = Some(line);
        }
        Ok(())
    }

    fn next_line(&mut self) -> Line {
        match self.deferred.take() {
            Some(line) => Ok(Some(line)),
            None => read_line(self),
        }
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
