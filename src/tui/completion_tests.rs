//! Per-turn usage belongs to this conversation, not the last request or a child.

use super::*;
use crate::{
    backend::openrouter::OpenRouter,
    json::Value,
    test_support::{Directory, HttpFixture, Response, completion, tool_call},
    tools::Tools,
};

fn reported(mut response: Value, input: usize, output: usize, cached: Option<usize>) -> Value {
    if let Value::Object(fields) = &mut response {
        fields.insert(
            "usage".into(),
            Value::object([
                ("prompt_tokens", Value::number(input)),
                ("completion_tokens", Value::number(output)),
                (
                    "prompt_tokens_details",
                    Value::object([("cached_tokens", cached.map_or(Value::Null, Value::number))]),
                ),
            ]),
        );
    }
    response
}

#[test]
fn returned_collaborator_already_reviewed_does_not_replace_completion_statistics() {
    let home = Directory::new();
    let project = Directory::new();
    let create = Value::object([
        ("action", Value::string("create")),
        (
            "tasks",
            Value::Array(vec![Value::object([
                ("title", Value::string("Inspect notes")),
                ("instructions", Value::string("Report the findings")),
            ])]),
        ),
    ]);
    let wait = Value::object([
        ("action", Value::string("wait")),
        ("id", Value::string("a1")),
    ]);
    // Waiting in the same batch orders the child's response before the
    // main agent's final response, which already consumes the return.
    let fixture = HttpFixture::new(vec![
        (
            200,
            reported(
                completion(
                    "",
                    vec![
                        tool_call("delegate", "agent", create),
                        tool_call("wait", "agent", wait),
                    ],
                ),
                10_000,
                1_000,
                Some(5_000),
            ),
        ),
        (
            200,
            reported(completion("Child findings.", vec![]), 12_000, 200, Some(0)),
        ),
        (
            200,
            reported(
                completion("Reviewed all findings.", vec![]),
                30_000,
                3_000,
                Some(6_000),
            ),
        ),
    ]);
    let mut agent = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(project.path()).unwrap(),
    );
    agent.enable_sessions(home.path()).unwrap();
    let mut app = App::new(agent, tests::config(&project), None);
    app.state.width = 100;
    app.state.height = 29;
    app.dispatch("Inspect and review".into()).unwrap();
    app.state.activity = Some(activity::Activity::with_elapsed(Duration::from_secs(64)));
    tests::finish(&mut app);

    // Weighted share: 11k / 40k, not an average of 50% and 20%.
    let summary = "  1m 04s · ↑ 40k · ↓ 4k · 28% cache";
    assert!(app.state.ending.is_none());
    let rows = app.state.rows();
    let block = rows.last().unwrap();
    assert_eq!(block.len(), 2);
    assert_eq!(block[0].plain(), "");
    assert_eq!(block[1].plain(), summary);
    assert_eq!(block[1].spans[0].style, theme::MUTED);
    assert_eq!(block[1].spans[1].style, theme::DIM);
    for light in [false, true] {
        let changed = theme::set_light(light);
        for width in [44, 100] {
            app.state.width = width;
            let frame = view::frame(&app.state, "fixture/model", "fixture");
            let mut screen = test_screen::Screen::new(width, app.state.height);
            screen.feed(&render::Renderer::new().paint(&frame, width, app.state.height));
            let visible = screen.visible();
            assert_eq!(visible.matches(summary).count(), 1, "{visible}");
            assert!(!visible.contains("Done"), "{visible}");
        }
        if changed {
            theme::set_light(!light);
        }
    }
    app.state.width = 23;
    assert_eq!(
        app.state.rows().last().unwrap()[1].plain(),
        "  1m 04s · ↑ 40k · ↓ 4k"
    );
    app.state.width = 100;
    // Further idle polls cannot turn the consumed receipt into a fresh,
    // zero-duration worker or overwrite the finished status.
    for _ in 0..4 {
        app.poll().unwrap();
        assert!(app.worker.is_none());
        assert_eq!(app.state.rows().last().unwrap()[1].plain(), summary);
    }
    assert!(!app.agent.as_ref().unwrap().can_continue_collaboration());
    assert_eq!(fixture.finish().len(), 3);
}

#[test]
fn missing_counters_do_not_become_zero_or_carry_over_between_turns() {
    let project = Directory::new();
    let read = tool_call(
        "read",
        "read",
        Value::object([("path", Value::string("notes"))]),
    );
    let fixture = HttpFixture::streaming(vec![
        Response::Json(200, reported(completion("", vec![read]), 800, 24, None)),
        Response::Json(200, reported(completion("No notes.", vec![]), 200, 6, Some(200))),
        Response::Json(200, completion("Unknown.", vec![])),
        Response::Json(200, reported(completion("Zero.", vec![]), 0, 0, Some(0))),
        Response::Stream(vec![(Duration::ZERO, concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"Final.\"}}],\"usage\":{\"prompt_tokens\":400,\"completion_tokens\":1}}\n\n",
            "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":400,\"completion_tokens\":4,\"prompt_tokens_details\":{\"cached_tokens\":0}}}\n\n",
            "data: [DONE]\n\n",
        ).into())]),
    ]);
    let agent = Agent::new(
        OpenRouter::fixture(fixture.endpoint.clone()),
        Tools::new(project.path()).unwrap(),
    );
    let mut app = App::new(agent, tests::config(&project), None);
    app.state.width = 80;
    let expected = [
        "  3.2s · ↑ 1k · ↓ 30",
        "  3.2s",
        "  3.2s · ↑ 0 · ↓ 0",
        "  3.2s · ↑ 400 · ↓ 4 · 0% cache",
    ];
    for prompt in ["Find notes", "Unknown usage", "Zero usage", "Stream"] {
        app.dispatch(prompt.into()).unwrap();
        app.state.activity = Some(activity::Activity::with_elapsed(Duration::from_millis(
            3200,
        )));
        tests::finish(&mut app);
        assert!(app.state.ending.is_none());
    }
    let rows: Vec<_> = app
        .state
        .rows()
        .iter()
        .flatten()
        .map(line::Line::plain)
        .filter(|text| text.starts_with("  3.2s"))
        .collect();
    assert_eq!(rows, expected);
    assert_eq!(fixture.finish().len(), 5);
}
