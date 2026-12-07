use super::*;

#[test]
fn goal_boundary_does_not_wait_and_a_ready_line_survives_an_inline_prompt() {
    let (send, receive) = mpsc::channel();
    let mut input = Terminal {
        reading: Some(receive),
        ..Terminal::default()
    };
    assert_eq!(input.ready_line().unwrap(), Poll::Pending);
    send.send(Ok(Some("/goal pause\n".into()))).unwrap();
    input.keep_ready_line().unwrap();

    let (send, receive) = mpsc::channel();
    input.reading = Some(receive);
    send.send(Ok(Some("1\n".into()))).unwrap();
    // The inline answer is read separately from already submitted chat input.
    assert_eq!(read_line(&mut input).unwrap().as_deref(), Some("1\n"));
    assert_eq!(
        input.ready_line().unwrap(),
        Poll::Ready(Some("/goal pause\n".into()))
    );
    assert_eq!(input.ready_line().unwrap(), Poll::Pending);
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
