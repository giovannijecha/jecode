use super::*;
use crate::agent::Agent;
use crate::{
    backend::openrouter::OpenRouter,
    sessions::{self, Store},
    test_support::{Directory, HttpFixture, completion, tool_call},
    tools::Tools,
};
use std::{
    fs,
    hint::black_box,
    path::Path,
    time::{Duration, Instant},
};

/// Collaborators `a1`..`aN` in one project, each with `tools` reads.
fn seeded(count: usize, tools: usize) -> (Observer, Directory) {
    let project = Directory::new();
    let observer = Observer::default();
    for number in 1..=count {
        let id = format!("a{number}");
        let seed = Value::object([
            ("id", Value::string(&id)),
            ("number", Value::number(number)),
            ("state", Value::string("returned")),
            ("directory", Value::string(project.path().to_string_lossy())),
            ("log", Value::Array(vec![])),
        ]);
        observer
            .0
            .state
            .lock()
            .unwrap()
            .records
            .push(Tracked::new(Record::from_value(&seed).unwrap()));
        for call in 0..tools {
            let call = format!("c{call}");
            let arguments = Value::object([("path", Value::string("src/main.rs"))]);
            observer.tool_started(&id, &call, "read", &arguments);
            let result = Value::object([("content", Value::string("fn main() {}\n".repeat(300)))]);
            observer.tool_finished(&id, &call, "read", "complete", &result);
        }
    }
    (observer, project)
}

#[test]
fn a_snapshot_copies_only_the_records_written_since_it_was_seen() {
    let (observer, _project) = seeded(2, 1);
    let entries = observer.snapshot_since(&[]).unwrap();
    assert!(entries.iter().all(|(_, value)| value.is_some()));
    let seen: Vec<Seen> = entries.into_iter().map(|(seen, _)| seen).collect();
    assert!(observer.snapshot_since(&seen).is_none(), "nothing changed");

    observer.message("a2", "Looking");
    let entries = observer.snapshot_since(&seen).unwrap();
    assert_eq!(entries[0], (seen[0].clone(), None), "a1 is not copied");
    assert_eq!(entries[1].0.0, "a2");
    assert_ne!(entries[1].0.1, seen[1].1);
    let activity = entries[1].1.as_ref().unwrap().get("activity");
    assert_eq!(activity, Some(&Value::string("Looking")));

    // Another collaboration never matches revisions seen here.
    let (other, _project) = seeded(2, 0);
    let entries = other.snapshot_since(&seen).unwrap();
    assert!(entries.iter().all(|(_, value)| value.is_some()));
}

#[test]
fn a_compact_receipt_restores_all_open_records_and_keeps_child_evidence() {
    fn object(value: &mut Value) -> &mut std::collections::BTreeMap<String, Value> {
        let Value::Object(fields) = value else {
            panic!("expected a structured value");
        };
        fields
    }

    let project = Directory::new();
    let home = Directory::new();
    let body = project.path().join("body.txt");
    let source = "source text ".repeat(1024);
    fs::write(&body, &source).unwrap();
    let read = |id, offset| {
        tool_call(
            id,
            "read",
            Value::object([
                ("path", Value::string("body.txt")),
                ("byte_offset", Value::number(offset)),
            ]),
        )
    };
    let fixture = HttpFixture::new(vec![
        (
            200,
            completion(
                "Checking the source.",
                vec![
                    read("large", 0),
                    read("small", source.len() - 8),
                    tool_call(
                        "check",
                        "execute",
                        crate::test_support::execute_args(&["pad:9000", "pad-err:9000", "exit:7"]),
                    ),
                ],
            ),
        ),
        (200, completion("Finished with a failed check.", vec![])),
        (200, completion("Separate report.", vec![])),
    ]);
    let make_agent = |root: &Path| {
        Agent::new(
            OpenRouter::fixture(fixture.endpoint.clone()),
            Tools::new(root).unwrap(),
        )
    };
    let mut parent = make_agent(project.path());
    parent.enable_sessions(home.path()).unwrap();
    let handle = parent.sessions().unwrap();
    let session = handle.id();
    let store = handle.store();
    let child_home = store.collaborator_home(&session);
    let observer = parent.collaboration();
    for id in ["a1", "a2"] {
        observer
            .create(
                project.path(),
                Spec {
                    title: format!("Check {id}"),
                    instructions: "Inspect and report".into(),
                    context: String::new(),
                },
                |root| {
                    let mut child = make_agent(root);
                    child.enable_sessions(&child_home)?;
                    child.modes().set(crate::mode::Mode::Full)?;
                    Ok(child)
                },
            )
            .unwrap();
        observer.release_created(&[id.into()]);
        let records = observer
            .wait(Some(id), Duration::from_secs(10), &Cancellation::default())
            .unwrap();
        assert_eq!(records[0].get("state"), Some(&Value::string("returned")));
    }

    let reviewed = observer
        .review("a1", 1, "Checked the report".into())
        .unwrap();
    let saved = store.read(&session).unwrap().events.pop().unwrap();
    assert_eq!(saved, reviewed);
    let full_records = observer.snapshot();
    // The full writer used these same records with identical receipt metadata.
    let mut full = saved.clone();
    object(&mut full).insert("records".into(), Value::Array(full_records.clone()));
    let (full_bytes, saved_bytes) = (full.encode().len(), saved.encode().len());
    println!(
        "Review receipt: {full_bytes} bytes full, {saved_bytes} bytes on disk (encoded event)"
    );
    assert!(full_bytes.saturating_sub(saved_bytes) > 20 * 1024);

    let compact = saved.get("records").unwrap().as_array().unwrap();
    let full_tools = full_records[0].get("tools").unwrap().as_array().unwrap();
    let saved_tools = compact[0].get("tools").unwrap().as_array().unwrap();
    assert_eq!(full_tools.len(), 3);
    assert_eq!(saved_tools.len(), 3);
    let mut expected = full_records.clone();
    let mut expected_tools = full_tools.to_vec();
    let read_result = object(&mut expected_tools[0]).get_mut("result").unwrap();
    assert!(object(read_result).remove("content").is_some());
    let exec_result = object(&mut expected_tools[2]).get_mut("result").unwrap();
    for stream in ["stdout", "stderr"] {
        let info = object(exec_result).get_mut(stream).unwrap();
        assert!(object(info).remove("tail").is_some());
    }
    object(&mut expected[0]).insert("tools".into(), Value::Array(expected_tools));
    assert_eq!(compact, expected);
    drop(observer);
    drop(handle);
    drop(parent);
    fs::remove_file(body).unwrap();

    let mut resumed = make_agent(project.path());
    resumed.enable_sessions(home.path()).unwrap();
    resumed.resume(&session).unwrap();
    let observer = resumed.collaboration();
    assert_eq!(observer.snapshot(), compact);
    let child_session = compact[0].get("child_session").unwrap().as_str().unwrap();
    let child = Store::new(child_home, project.path())
        .unwrap()
        .read(child_session)
        .unwrap();
    let recovered_results: Vec<_> = child
        .records()
        .into_iter()
        .filter_map(|record| match record {
            sessions::Record::Tool { result, .. } => Some(result),
            _ => None,
        })
        .collect();
    assert_eq!(
        recovered_results,
        full_tools
            .iter()
            .map(|tool| tool.get("result").unwrap().clone())
            .collect::<Vec<_>>()
    );

    observer.close("a1").unwrap();
    assert_eq!(observer.snapshot(), compact[1..]);
    let mut closed = compact[0].clone();
    object(&mut closed).insert("closed".into(), Value::Bool(true));
    assert_eq!(observer.inspect("a1").unwrap(), closed);
    assert_eq!(fixture.finish().len(), 3);
}

#[test]
fn a_full_receipt_without_a_confirmed_child_source_stays_full_on_resume() {
    let (seeded, project) = seeded(1, 0);
    // A session ID in an older receipt does not prove that the journal can
    // supply this call's result. The parent is the only copy in this fixture.
    seeded
        .0
        .state
        .lock()
        .unwrap()
        .record("a1")
        .unwrap()
        .child_session = Some("1-2-3".into());
    let arguments = Value::object([("path", Value::string("body.txt"))]);
    let result = Value::object([("content", Value::string("old body ".repeat(1024)))]);
    seeded.tool_started("a1", "read", "read", &arguments);
    seeded.tool_finished("a1", "read", "read", "complete", &result);
    let expected = seeded.snapshot();
    let home = Directory::new();
    let make_agent = || {
        let mut agent = Agent::new(
            OpenRouter::fixture("http://127.0.0.1:1".into()),
            Tools::new(project.path()).unwrap(),
        );
        agent.enable_sessions(home.path()).unwrap();
        agent
    };
    let original = make_agent();
    let handle = original.sessions().unwrap();
    let session = handle.id();
    let old = handle
        .append_event(
            &original.archive(),
            Value::object([
                ("type", Value::string("collaboration")),
                ("sequence", Value::number(1)),
                ("kind", Value::string("returned")),
                ("id", Value::string("a1")),
                ("records", Value::Array(expected.clone())),
            ]),
        )
        .unwrap();
    drop(handle);
    drop(original);

    let mut resumed = make_agent();
    resumed.resume(&session).unwrap();
    let observer = resumed.collaboration();
    assert_eq!(observer.snapshot(), expected);
    let next = observer
        .receipt("created", None, 0, "Agents", vec![])
        .unwrap();
    assert_eq!(next.get("records").unwrap().as_array().unwrap(), expected);
    let events = resumed
        .sessions()
        .unwrap()
        .store()
        .read(&session)
        .unwrap()
        .events;
    assert!(events.contains(&old));
    assert_eq!(events.last(), Some(&next));
}

#[test]
#[ignore = "synthetic release benchmark; no network or personal configuration"]
fn collaborator_refresh_before_and_after() {
    let redactor = crate::redact::Redactor::new("fixture-secret-value".into());
    let median = |mut times: Vec<f64>| {
        times.sort_by(f64::total_cmp);
        times[times.len() / 2]
    };
    for tools in [100, 400] {
        let (observer, _project) = seeded(4, tools);
        for write in [false, true] {
            // Before: every tick copied, redacted twice and compared all records.
            let mut previous = Vec::new();
            let mut before = Vec::new();
            for _ in 0..21 {
                if write {
                    observer.message("a4", "Working");
                }
                let started = Instant::now();
                let records: Vec<_> = observer
                    .snapshot()
                    .iter()
                    .map(|record| redactor.value(&redactor.value(record)))
                    .collect();
                if black_box(records != previous) {
                    previous = records;
                }
                before.push(started.elapsed().as_secs_f64() * 1e6);
            }
            // After: only records written since the last tick are copied.
            let mut seen: Vec<Seen> = Vec::new();
            let mut after = Vec::new();
            for _ in 0..21 {
                if write {
                    observer.message("a4", "Working");
                }
                let started = Instant::now();
                if let Some(entries) = observer.snapshot_since(&seen) {
                    seen = entries
                        .into_iter()
                        .map(|(seen, value)| {
                            black_box(value.map(|value| redactor.value(&redactor.value(&value))));
                            seen
                        })
                        .collect();
                }
                after.push(started.elapsed().as_secs_f64() * 1e6);
            }
            let name = if write { "one_working" } else { "idle" };
            println!(
                "SUMMARY,collaborator_tick_{name},4x{tools},before_us={:.1},after_us={:.1}",
                median(before),
                median(after)
            );
        }
    }
}
