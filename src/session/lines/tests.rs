use super::*;

// Stand in for the raw console after the real Terminal has collected one
// cooked line through its read-ahead channel.
struct Cooked {
    terminal: Terminal,
    console: Cursor<&'static str>,
}

impl Cooked {
    fn prefetched(&self) -> bool {
        self.terminal.reading.is_some()
            || self.terminal.buffer.position() < self.terminal.buffer.get_ref().len() as u64
    }
}

impl Read for Cooked {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        let len = self.fill_buf()?.read(output)?;
        self.consume(len);
        Ok(len)
    }
}

impl BufRead for Cooked {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        if self.prefetched() {
            self.terminal.fill_buf()
        } else {
            self.console.fill_buf()
        }
    }

    fn consume(&mut self, amount: usize) {
        if self.prefetched() {
            self.terminal.consume(amount);
        } else {
            self.console.consume(amount);
        }
    }
}

impl ChatInput for Cooked {
    fn ready_line(&mut self) -> Result<Poll<Option<String>>, String> {
        self.terminal.ready_line()
    }

    fn chat_queue(&mut self) -> Option<&mut VecDeque<String>> {
        self.terminal.chat_queue()
    }
}

#[test]
fn a_late_prefetch_and_extra_cooked_lines_are_chat_not_replies() {
    let (send, receive) = mpsc::channel();
    let mut input = Cooked {
        terminal: Terminal {
            reading: Some(receive),
            queued: Some(VecDeque::from(["already queued\n".into()])),
            ..Terminal::default()
        },
        console: Cursor::new("2\r\n/goal pause\nfresh 3\nsecond answer\n"),
    };
    assert_eq!(
        input.ready_line().unwrap(),
        Poll::Ready(Some("already queued\n".into()))
    );
    assert_eq!(input.ready_line().unwrap(), Poll::Pending);
    // The pending reader delivers its original chat line after the check.
    send.send(Ok(Some("1\n".into()))).unwrap();
    let mut reply = Reply::Prefixed("fresh".into());
    let mut output = Vec::new();
    assert_eq!(
        reply
            .read(&mut input, &mut output, "Choose: ")
            .unwrap()
            .as_deref(),
        Some("3\n")
    );
    assert_eq!(
        reply
            .read(&mut input, &mut output, "Answer: ")
            .unwrap()
            .as_deref(),
        Some("second answer\n")
    );
    for line in ["1\n", "2\r\n", "/goal pause\n"] {
        assert_eq!(input.ready_line().unwrap(), Poll::Ready(Some(line.into())));
    }
    assert_eq!(input.ready_line().unwrap(), Poll::Pending);
    assert!(
        matches!(Reply::new(&mut input), Reply::Prefixed(_)),
        "guard stays armed after the queue drains"
    );
    assert_eq!(
        String::from_utf8(output)
            .unwrap()
            .matches("Queued for chat.")
            .count(),
        3
    );
}

#[test]
fn guarded_reply_does_not_accept_a_partial_final_line() {
    for (bytes, mut reply) in [
        ("1\nfresh 2", Reply::Prefixed("fresh".into())),
        ("2", Reply::Fresh),
    ] {
        let mut input = Cooked {
            terminal: Terminal {
                queued: Some(VecDeque::new()),
                ..Terminal::default()
            },
            console: Cursor::new(bytes),
        };
        assert_eq!(
            reply.read(&mut input, &mut Vec::new(), "Choose: ").unwrap(),
            None
        );
        if bytes.starts_with("1\n") {
            assert_eq!(input.next_line().unwrap().as_deref(), Some("1\n"));
        }
        assert_eq!(input.next_line().unwrap(), None);
    }
}

#[test]
fn goal_boundary_can_observe_eof_without_a_new_read() {
    let (send, receive) = mpsc::channel();
    let mut input = Terminal {
        reading: Some(receive),
        ..Terminal::default()
    };
    send.send(Ok(None)).unwrap();
    assert_eq!(input.ready_line().unwrap(), Poll::Ready(None));
    input.prefetch().unwrap();
    assert!(input.reading.is_none());
    assert_eq!(input.next_line().unwrap(), None);
}

#[test]
fn a_prefetched_partial_final_line_does_not_read_the_terminal_again() {
    let (send, receive) = mpsc::channel();
    let mut input = Terminal {
        reading: Some(receive),
        ..Terminal::default()
    };
    send.send(Ok(Some("1".into()))).unwrap();
    assert_eq!(read_line(&mut input).unwrap().as_deref(), Some("1"));
    assert_eq!(input.next_line().unwrap(), None);
}
