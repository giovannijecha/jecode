use super::*;

#[test]
fn a_pdf_read_starts_a_file_capable_socket_and_keeps_it_for_later_requests() {
    let server = Server::start(|listener, stop| {
        let mut first = Peer::new(server::accept(&listener, &stop).unwrap());
        first.upgrade();
        first.message().unwrap();
        first.send(
            r#"{"type":"response.completed","response":{"status":"completed","output":[{"type":"function_call","name":"read","call_id":"c","arguments":"{\"path\":\"download.body\"}"}]}}"#,
        );
        if first.message().is_some() {
            first.send(r#"{"type":"error","status":400,"error":{"code":"unsupported_parameter","param":"input","message":"The 'input' parameter is not supported for this request."}}"#);
            return None;
        }

        let mut files = Peer::new(server::accept(&listener, &stop).unwrap());
        files.upgrade();
        let continuation = files.message()?;
        files.answer("Read");
        let follow_up = files.message()?;
        files.answer("Text");
        let repeated = files.message()?;
        files.answer("Read again");
        Some((continuation, follow_up, repeated))
    });
    let backend = backend(&server.endpoint);
    let directory = crate::test_support::Directory::new();
    let pool = Pool::new(directory.path().join("attachments"));
    let bytes = b"%PDF-1.4\n%%EOF\n";
    let pdf = pool.import_bytes("download.body", bytes).unwrap();
    let result = Value::object([("view", Value::string("pdf")), ("attachment", pdf.value())]);
    let prompt = Value::object([
        ("role", Value::string("user")),
        ("content", Value::string("Read download.body")),
    ]);
    let run = |messages: &[Value]| {
        backend
            .sample(messages, true, None, Some(&pool), &mut |_| Ok(()))
            .unwrap()
    };
    let call = run(std::slice::from_ref(&prompt));
    let tool = Value::object([
        ("role", Value::string("tool")),
        ("tool_call_id", Value::string(&call.calls[0].id)),
        ("content", Value::string(result.encode())),
    ]);
    let messages = [prompt, call.message, tool];
    let read = run(&messages);
    assert_eq!(read.text, "Read");
    let mut history = messages.to_vec();
    history.push(read.message);
    history.push(Value::object([
        ("role", Value::string("user")),
        ("content", Value::string("Text only")),
    ]));
    assert_eq!(run(&history).text, "Text");
    assert_eq!(run(&messages).text, "Read again");

    let (continuation, follow_up, repeated) = server.finish().unwrap();
    // The tool result stays in history, but its one-turn PDF view expires.
    assert!(!wire::has_input_file(&follow_up));
    assert_eq!(continuation, repeated);
    let input = continuation.get("input").unwrap().as_array().unwrap();
    assert_eq!(
        input[2].get("output"),
        Some(&Value::string(result.encode()))
    );
    assert_eq!(input[3].get("role").and_then(Value::as_str), Some("user"));
    let parts = input[3].get("content").unwrap().as_array().unwrap();
    assert_eq!(
        parts[1],
        Value::object([
            ("type", Value::string("input_file")),
            ("filename", Value::string("download.body")),
            (
                "file_data",
                Value::string(format!(
                    "data:application/pdf;base64,{}",
                    crate::attachments::base64::encode(bytes)
                ))
            ),
        ])
    );
}

#[test]
fn a_pdf_aborted_before_send_does_not_make_the_socket_file_capable() {
    let server = Server::start(|listener, stop| {
        let mut first = Peer::new(server::accept(&listener, &stop).unwrap());
        first.upgrade();
        let text = first.message().unwrap();
        assert!(!wire::has_input_file(&text));
        first.answer("Text");
        if first.message().is_some() {
            first.answer("Wrong socket");
            return;
        }
        let mut files = Peer::new(server::accept(&listener, &stop).unwrap());
        files.upgrade();
        assert!(wire::has_input_file(&files.message().unwrap()));
        files.answer("PDF");
    });
    let backend = backend(&server.endpoint);
    let directory = crate::test_support::Directory::new();
    let pool = Pool::new(directory.path().join("attachments"));
    let pdf = pool
        .import_bytes("report.pdf", b"%PDF-1.4\n%%EOF\n")
        .unwrap();
    let messages = [crate::attachments::Prompt::new("Read".into(), vec![pdf]).message()];
    let failure = backend
        .sample(
            &messages,
            false,
            None,
            Some(&pool),
            &mut |update| match update {
                backend::Update::Transport("socket") => Err("Stop before send".into()),
                _ => Ok(()),
            },
        )
        .err()
        .unwrap();
    assert_eq!(failure.message, "Stop before send");
    assert_eq!(sample(&backend, "Text only").unwrap().text, "Text");
    let reply = backend
        .sample(&messages, false, None, Some(&pool), &mut |_| Ok(()))
        .unwrap();
    assert_eq!(reply.text, "PDF");
    server.finish();
}
