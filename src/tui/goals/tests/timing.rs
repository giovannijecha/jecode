use super::*;
use crate::tui::{Decoder, terminal::Input};
use std::{sync::mpsc, thread, time::Duration};

fn replace() -> Input {
    Input::Key(Key {
        code: 49,
        modifiers: 0,
        character: 49,
    })
}

#[test]
fn queued_goal_choice_requires_a_confirmation_frame() {
    let directory = Directory::new();
    let mut app = app(&directory, "http://127.0.0.1:1/chat/completions");
    submit(&mut app, "/goal Verify the Windows archive");
    submit(&mut app, "/goal pause");
    let original = app.goal_observer.current().unwrap();
    let (keys, queued) = mpsc::channel();
    keys.send(replace()).unwrap();
    keys.send(replace()).unwrap();
    app.goal_observer
        .propose(
            original.revision,
            "proposal",
            "Verify the Linux archive",
            None,
        )
        .unwrap()
        .unwrap();
    app.poll().unwrap();
    assert!(app.state.goal_confirmation.is_some());

    let mut decoder = Decoder::default();
    assert!(
        !app.terminal_event(queued.try_recv().unwrap(), &mut decoder)
            .unwrap()
    );
    assert_eq!(app.goal_observer.current().as_ref(), Some(&original));
    press(&mut app, 9, 0); // Buffered navigation cannot select a default either.
    assert_eq!(app.state.goal_confirmation.as_ref().unwrap().focus, None);

    assert!(render(&mut app).contains("Replace goal"));
    // A second queued key could have missed the bounded input pass.
    let pending = confirmation_drawn(&mut app.state, || queued.try_recv().ok()).unwrap();
    assert!(!app.terminal_event(pending, &mut decoder).unwrap());
    assert_eq!(app.goal_observer.current().as_ref(), Some(&original));
    paint(&mut app);
    press(&mut app, 13, 0); // No default even after the confirmation was painted.
    assert_eq!(app.goal_observer.current().as_ref(), Some(&original));

    // A frame covered by a different input owner must not leave the choice armed.
    app.state.quitting = Some(vec![]);
    assert!(!paint(&mut app).contains("Replace goal"));
    press(&mut app, 27, 0);
    assert!(!app.terminal_event(replace(), &mut decoder).unwrap());
    assert_eq!(app.goal_observer.current().as_ref(), Some(&original));

    assert!(paint(&mut app).contains("Replace goal"));
    keys.send(replace()).unwrap();
    assert!(
        !app.terminal_event(queued.try_recv().unwrap(), &mut decoder)
            .unwrap()
    );
    assert_eq!(
        app.goal_observer.current().unwrap().objective,
        "Verify the Linux archive"
    );
}

#[test]
fn stop_keys_pause_a_ready_goal_before_its_first_worker() {
    for (code, modifiers, reason) in [(27, 0, "stopped with Esc"), (67, 4, "stopped with Ctrl+C")] {
        let fixture = HttpFixture::new(vec![(
            200,
            completion("Ordinary chat still works.", vec![]),
        )]);
        let directory = Directory::new();
        let mut app = app(&directory, &fixture.endpoint);
        submit(&mut app, "/goal Verify outputs");
        assert!(app.worker.is_none() && app.goal_observer.ready());
        submit(&mut app, "/goal");
        press(&mut app, code, modifiers);
        assert!(app.state.goal_sheet.is_none() && app.goal_observer.ready());
        press(&mut app, code, modifiers);
        assert_eq!(
            app.goal_observer.current().unwrap().detail.as_deref(),
            Some(reason)
        );
        app.poll().unwrap();
        assert!(app.worker.is_none() && app.state.activity.is_none());

        submit(&mut app, "An ordinary message after the stop");
        tests::finish(&mut app);
        assert_eq!(
            tests::task_content(&fixture.finish()[0]),
            "An ordinary message after the stop"
        );
        assert_eq!(app.goal_observer.current().unwrap().status, Status::Paused);
    }
}

#[test]
fn stop_keys_pause_an_eligible_goal_when_its_worker_has_just_finished() {
    for (code, modifiers) in [(27, 0), (67, 4)] {
        let fixture = HttpFixture::new(vec![(200, goal_call("again", "continue", &[]))]);
        let directory = Directory::new();
        let mut app = app(&directory, &fixture.endpoint);
        submit(&mut app, "/goal Verify outputs");
        assert!(app.start_goal_continuation());
        wait_for_ready_goal_worker(&app);
        press(&mut app, code, modifiers);
        assert_eq!(app.goal_observer.current().unwrap().status, Status::Paused);
        assert!(!app.state.activity.as_ref().unwrap().stopping);
        app.poll().unwrap();
        assert!(app.worker.is_none());
        assert_eq!(fixture.finish().len(), 1);
    }
}

fn wait_for_ready_goal_worker(app: &App) {
    // Observe completion without polling, so the finished worker still owns the agent.
    let start = Instant::now();
    while !app.worker.as_ref().unwrap().finished() {
        assert!(start.elapsed() < Duration::from_secs(15));
        thread::sleep(Duration::from_millis(1));
    }
    assert!(app.goal_observer.ready());
}

#[test]
fn foreground_loop_leaves_an_eligible_goal_behind_buffered_terminal_input() {
    let fixture = HttpFixture::new(vec![
        (200, goal_call("again", "continue", &[])),
        (200, goal_call("done", "completed", &[])),
    ]);
    let directory = Directory::new();
    let mut app = app(&directory, &fixture.endpoint);
    submit(&mut app, "/goal Verify outputs");
    assert!(app.start_goal_continuation());
    wait_for_ready_goal_worker(&app);
    let (keys, queued) = mpsc::channel();
    keys.send(Input::Key(Key {
        code: 27,
        modifiers: 0,
        character: 0,
    }))
    .unwrap();

    app.poll_with_goal(false).unwrap();
    assert!(
        app.worker.is_none(),
        "poll must not start a sequel before input"
    );
    let mut pending = None;
    // The bounded input pass has yet to reach the queued Esc.
    assert!(!app.schedule_goal_after_input(&mut pending, |_| queued.try_recv().ok()));
    assert!(app.worker.is_none());
    assert!(
        !app.terminal_event(pending.take().unwrap(), &mut Decoder::default())
            .unwrap()
    );
    assert_eq!(app.goal_observer.current().unwrap().status, Status::Paused);
    assert!(!app.schedule_goal_after_input(&mut pending, |_| queued.try_recv().ok()));

    submit(&mut app, "/goal resume");
    assert!(app.schedule_goal_after_input(&mut pending, |_| queued.try_recv().ok()));
    tests::finish(&mut app);
    assert_eq!(
        app.goal_observer.current().unwrap().status,
        Status::Completed
    );
    assert_eq!(fixture.finish().len(), 2);
}
