//! Launch waits and yielding.

use super::*;

pub(super) fn observer(tools: &Tools) -> Observer {
    tools.observe_processes(Redactor::empty())
}

pub(super) fn only(observer: &Observer) -> Process {
    let processes = observer.processes().unwrap();
    assert_eq!(processes.len(), 1, "{processes:?}");
    processes.into_iter().next().unwrap()
}

pub(super) fn fast_yield(tools: &Tools) {
    tools.set_default_wait(Duration::from_millis(50));
}

/// Runs `execute` on its own thread, for a call that blocks while the test acts.
pub(super) fn launch(
    tools: &Arc<Tools>,
    steps: &[&str],
    cancellation: &Cancellation,
) -> JoinHandle<Value> {
    let (tools, arguments, cancellation) = (
        Arc::clone(tools),
        execute_args(steps).encode(),
        cancellation.clone(),
    );
    thread::spawn(move || tools.execute_with_cancel("execute", &arguments, &cancellation))
}

#[test]
fn a_command_is_discoverable_and_controllable_during_its_initial_wait() {
    let directory = Directory::new();
    let tools = Arc::new(tools(&directory, Redactor::empty()));
    tools.set_default_wait(Duration::from_secs(30));
    let observer = observer(&tools);
    let cancellation = Cancellation::default();
    let call = launch(&tools, &["out:started", "sleep:20000"], &cancellation);
    wait_for(|| observer.processes().is_some_and(|list| !list.is_empty()));
    let running = only(&observer);
    assert_eq!(running.status, "running");
    assert!(running.command.contains("out:started"));
    wait_for(|| {
        observer
            .read(&running.id, 0, Window::Tail)
            .is_ok_and(|page| page.text == "started")
    });
    let listed = tools.execute("process", r#"{"action":"list"}"#);
    assert_eq!(
        listed.get("processes").unwrap().as_array().unwrap().len(),
        1
    );

    // An individual stop ends it, and the waiting call reports the final state.
    observer.request_stop(&running.id).unwrap();
    let result = call.join().unwrap();
    assert_eq!(text(&result, "status"), "cancelled", "{result:?}");
    assert_eq!(stream_head(&result, "stdout"), "started");
    assert!(observer.completions_since(0).1.is_empty());
}

#[test]
fn the_documented_default_wait_is_the_one_in_use() {
    assert_eq!(DEFAULT_WAIT, Duration::from_secs(10));
    let definition = crate::tools::definitions()
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool.get("name").and_then(Value::as_str) == Some("execute"))
        .unwrap();
    let encoded = definition.encode();
    assert!(encoded.contains("10000") || encoded.contains("10 seconds"));
}

#[test]
fn a_short_command_returns_unified_completed_observation() {
    let directory = Directory::new();
    let tools = tools(&directory, Redactor::empty());
    let observer = observer(&tools);
    let result = exec(&tools, &["out:out", "err:err", "exit:3"], &[]);
    assert!(result.get("process_id").is_some(), "{result:?}");
    assert_eq!(text(&result, "status"), "completed");
    assert_eq!(number(&result, "root_exit_code"), 3);
    assert_eq!(stream_head(&result, "stdout"), "out");
    assert_eq!(stream_head(&result, "stderr"), "err");
    assert_eq!(number(stream(&result, "stdout"), "stored_bytes"), 3);
    // The receipt carried the outcome, so nothing is announced after it.
    assert!(observer.completions_since(0).1.is_empty());
    assert!(!tools.process_completion_waiting());
    assert_eq!(only(&observer).label(), "exit 3");
}

#[test]
fn a_long_command_yields_keeps_running_and_never_restarts() {
    let directory = Directory::new();
    let tools = tools(&directory, Redactor::empty());
    fast_yield(&tools);
    let observer = observer(&tools);
    let started = Instant::now();
    let first = exec(
        &tools,
        &["append:runs:run\n", "out:early", "wait:go", "out:late"],
        &[],
    );
    assert!(started.elapsed() < Duration::from_secs(8), "{first:?}");
    assert_eq!(text(&first, "status"), "running");
    let id = text(&first, "process_id");
    assert_eq!(observer.active_count(), 1);

    // Other work continues while it runs, and ends within its own wait.
    tools.set_default_wait(Duration::from_secs(30));
    let read = exec(&tools, &["out:independent"], &[]);
    assert_eq!(stream_head(&read, "stdout"), "independent");
    assert_eq!(
        observer.processes().unwrap()[0].status,
        "running",
        "the yielded command keeps running"
    );

    release(&directory, "go");
    wait_for(|| tools.process_completion_waiting());
    assert_eq!(
        std::fs::read_to_string(directory.path().join("runs")).unwrap(),
        "run\n"
    );
    let completions = tools.process_completions(&Redactor::empty());
    assert_eq!(completions.len(), 1);
    assert_eq!(completions[0].id, id);
    assert_eq!(completions[0].status, "completed");
    assert_eq!(completions[0].exit_code, Some(0));
    // The receipt and the poll hold all the output between them, once.
    let rest = process(&tools, "poll", &id, None);
    assert_eq!(
        stream_head(&first, "stdout") + &stream_head(&rest, "stdout"),
        "earlylate"
    );
}

#[test]
fn an_explicit_wait_elapses_without_ending_the_command() {
    let directory = Directory::new();
    let tools = tools(&directory, Redactor::empty());
    let waited = exec(&tools, &["wait:go"], &[("wait_ms", Value::number(30))]);
    assert_eq!(text(&waited, "status"), "running");
    release(&directory, "go");
    let id = text(&waited, "process_id");
    assert_eq!(
        text(&process(&tools, "poll", &id, Some(10_000)), "status"),
        "completed"
    );
}

#[test]
fn interrupting_a_foreground_wait_stops_it_and_an_explicit_wait_preserves_it() {
    let directory = Directory::new();
    let tools = Arc::new(tools(&directory, Redactor::empty()));
    tools.set_default_wait(Duration::from_secs(60));
    let observer = observer(&tools);
    let cancellation = Cancellation::default();
    let call = launch(&tools, &["out:partial", "sleep:20000"], &cancellation);
    wait_for(|| {
        observer.processes().is_some_and(|list| {
            list.first().is_some_and(|first| {
                observer
                    .read(&first.id, 0, Window::Tail)
                    .is_ok_and(|page| page.text == "partial")
            })
        })
    });
    let started = Instant::now();
    cancellation.cancel();
    let result = call.join().unwrap();
    assert!(started.elapsed() < Duration::from_secs(8));
    assert_eq!(text(&result, "status"), "cancelled", "{result:?}");
    assert_eq!(stream_head(&result, "stdout"), "partial");
    assert!(observer.completions_since(0).1.is_empty());

    // The same interruption of an explicit wait leaves the process alone.
    let cancellation = Cancellation::default();
    let explicit = {
        let (tools, cancellation) = (Arc::clone(&tools), cancellation.clone());
        let mut arguments = execute_args(&["wait:go", "out:finished"]);
        if let Value::Object(fields) = &mut arguments {
            fields.insert("wait_ms".into(), Value::number(60_000));
        }
        let encoded = arguments.encode();
        thread::spawn(move || tools.execute_with_cancel("execute", &encoded, &cancellation))
    };
    wait_for(|| {
        observer
            .processes()
            .is_some_and(|list| list.iter().any(|process| process.active()))
    });
    cancellation.cancel();
    let waited = explicit.join().unwrap();
    assert_eq!(waited.get("wait_cancelled"), Some(&Value::Bool(true)));
    assert_eq!(text(&waited, "status"), "running");
    release(&directory, "go");
    let id = text(&waited, "process_id");
    let finished = process(&tools, "poll", &id, Some(10_000));
    assert_eq!(stream_head(&finished, "stdout"), "finished");
}
