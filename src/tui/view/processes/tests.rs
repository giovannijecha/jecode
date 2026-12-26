use super::*;

fn process(status: &'static str) -> Process {
    Process {
        id: "process-1".into(),
        command: "printf catalog".into(),
        status,
        exit_code: None,
        error: None,
        started: std::time::Instant::now(),
        finished: None,
        root: None,
    }
}

fn render(panel: &Panel, width: usize, height: usize) -> Vec<Line> {
    super::super::composer::panel_rows(&sheet(panel, width), width, height)
}

fn plain(panel: &Panel, width: usize, height: usize) -> String {
    render(panel, width, height)
        .iter()
        .map(Line::plain)
        .collect::<Vec<_>>()
        .join("\n")
}

fn logs(stream: usize) -> Logs {
    Logs {
        id: "process-1".into(),
        process: Some(process("running")),
        stream,
        views: Default::default(),
        interactive: false,
    }
}

#[test]
fn manual_controls_are_limited_to_streams_and_confirmed_stop() {
    let running = process("running");
    let mut panel = Panel::new(vec![running]);
    let shown = plain(&panel, 80, 24);
    assert!(
        shown.contains("Enter output") && shown.contains("Ctrl+D stop"),
        "{shown}"
    );
    assert!(!shown.contains("background") && !shown.contains("mute"));
    panel.logs = Some(Logs {
        interactive: true,
        ..logs(0)
    });
    let shown = plain(&panel, 44, 12);
    assert!(
        shown.contains("Tab errors") && !shown.contains("i input"),
        "{shown}"
    );
}

#[test]
fn a_legacy_app_keeps_manual_stop_without_background_or_input_controls() {
    let legacy = Process {
        id: "persistent-1-2-3".into(),
        command: "Legacy · app.exe".into(),
        ..process("running")
    };
    assert!(legacy.legacy());
    let mut panel = Panel::new(vec![legacy.clone()]);
    let list = plain(&panel, 100, 24);
    assert!(
        list.contains(&legacy.command) && list.contains(&legacy.id),
        "{list}"
    );
    assert!(list.contains("Ctrl+D stop"), "{list}");
    assert!(
        !list.contains("background") && !list.contains("input") && !list.contains("m mute"),
        "{list}"
    );
    panel.confirm_stop = Some(legacy);
    let confirm = plain(&panel, 44, 24);
    assert!(confirm.contains("Stop persistent-1-2-3"), "{confirm}");
}

#[test]
fn a_root_exit_keeps_the_running_descendants_visible() {
    let mut output = logs(0);
    let running = output.process.as_mut().unwrap();
    running.root = Some(crate::process::RootExit {
        pid: 40,
        exit_code: Some(7),
        elapsed: std::time::Duration::from_millis(85),
        remaining: Some(crate::process::Remaining {
            count: 2,
            processes: vec![(41, "child.exe".into()), (42, "java.exe".into())],
        }),
    });
    let mut panel = Panel::new(vec![running.clone()]);
    assert!(plain(&panel, 24, 24).contains("root exited 7"));
    panel.logs = Some(output);
    for width in [44, 80, 100] {
        let text = plain(&panel, width, 24);
        assert!(
            text.contains("root exited 7 · 2 descendants running"),
            "{text}"
        );
        assert!(
            text.contains("child.exe") && text.contains("java.exe"),
            "{text}"
        );
        assert!(!text.contains("m unmute"), "{text}");
        assert!(!text.contains("exited 0"), "{text}");
        assert!(
            render(&panel, width, 24)
                .iter()
                .all(|line| panel::cells(line) <= width)
        );
    }
}

#[test]
fn a_stopping_process_after_its_root_exit_keeps_a_short_state() {
    let mut stopping = process("stopping");
    stopping.root = Some(crate::process::RootExit {
        pid: 40,
        exit_code: Some(7),
        elapsed: std::time::Duration::from_millis(85),
        remaining: Some(crate::process::Remaining {
            count: 1,
            processes: vec![(41, "child.exe".into())],
        }),
    });
    assert_eq!(
        stopping.label(),
        "stopping · root exited 7 · 1 descendant running"
    );
    let mut panel = Panel::new(vec![stopping.clone()]);
    let shown = plain(&panel, 80, 24);
    assert!(
        shown.contains("stopping") && shown.contains("printf catalog"),
        "{shown}"
    );
    assert!(!shown.contains("descendants"), "{shown}");
    panel.logs = Some(Logs {
        process: Some(stopping),
        ..logs(0)
    });
    let output = plain(&panel, 80, 24);
    assert!(output.contains("stopping · "), "{output}");
    assert!(
        output.contains("root exited 7 · 1 descendant running"),
        "{output}"
    );
}

#[test]
fn a_timeout_keeps_the_earlier_root_code_without_claiming_live_descendants() {
    let mut output = logs(0);
    let process = output.process.as_mut().unwrap();
    process.status = "timed_out";
    process.finished = Some(std::time::Instant::now());
    process.root = Some(crate::process::RootExit {
        pid: 40,
        exit_code: Some(7),
        elapsed: std::time::Duration::from_millis(85),
        remaining: Some(crate::process::Remaining {
            count: 1,
            processes: vec![(41, "child.exe".into())],
        }),
    });
    let mut panel = Panel::new(vec![process.clone()]);
    panel.logs = Some(output);
    let shown = plain(&panel, 80, 24);
    assert!(
        shown.contains("timed out") && shown.contains("Root had exited 7"),
        "{shown}"
    );
    assert!(
        !shown.contains("descendants running") && !shown.contains("child.exe"),
        "{shown}"
    );
}

#[test]
fn long_output_commands_leave_room_for_the_exit_status() {
    let mut panel = Panel::new(vec![]);
    let mut output = logs(0);
    output.id = "process-1793119373364-13804-6".into();
    let process = output.process.as_mut().unwrap();
    process.command = format!("powershell.exe {}", "long arguments ".repeat(20));
    process.status = "exited";
    process.exit_code = Some(0);
    panel.logs = Some(output);
    let text = plain(&panel, 80, 12);
    assert!(text.contains("powershell.exe"), "{text}");
    assert!(
        text.contains("process-1793119373364-13804-6") && text.contains("exited 0"),
        "{text}"
    );
}

#[test]
fn the_outcome_outranks_the_process_id_on_a_short_rule() {
    let mut panel = Panel::new(vec![]);
    let mut output = logs(0);
    output.id = "process-1793119373364-13804-6".into();
    let process = output.process.as_mut().unwrap();
    process.command = format!("cargo test {}", "--long-flag ".repeat(20));
    process.status = "exited";
    process.exit_code = Some(1);
    process.started = std::time::Instant::now() - std::time::Duration::from_secs(134);
    process.finished = Some(std::time::Instant::now());
    panel.logs = Some(output);
    let ordinary = plain(&panel, 80, 12);
    assert!(ordinary.contains("exited 1 · 2m 14s"), "{ordinary}");
    assert!(ordinary.contains("process-1793"), "{ordinary}");
    let wide = plain(&panel, 120, 12);
    assert!(
        wide.contains("exited 1 · 2m 14s") && wide.contains("process-1793"),
        "{wide}"
    );
}

#[test]
fn stream_heading_and_output_follow_the_selected_command() {
    let next = Process {
        id: "process-2".into(),
        command: "next command".into(),
        ..process("running")
    };
    let mut panel = Panel::new(vec![process("running"), next]);
    let mut output = logs(0);
    output.views[0]
        .pages
        .push_back(crate::tools::processes::Page {
            text: "first line\nlast line\n".into(),
            ..Default::default()
        });
    panel.logs = Some(output);
    let rows = render(&panel, 80, 24);
    let at = rows
        .iter()
        .position(|r| r.plain().contains("printf catalog"))
        .unwrap();
    assert!(rows[at + 1].plain().contains("process-1 · Output"));
    assert_eq!(rows[at + 2].plain().trim(), "first line");
    assert_eq!(rows[at + 3].plain().trim(), "last line");
    assert!(rows[at + 4].plain().contains("next command"));

    // A different match must not inherit the output or stop prompt.
    panel.filter.insert("process-2");
    let shown = plain(&panel, 80, 24);
    assert!(shown.contains("printf catalog") && shown.contains("last line"));
    assert!(!shown.contains("next command"));
    panel.confirm_stop = panel.selected_process().cloned();
    let shown = plain(&panel, 80, 24);
    assert!(shown.contains("Stop process-1") && !shown.contains("next command"));
    assert!(!shown.contains("last line"));
}

#[test]
fn stop_confirmation_marks_the_target_even_when_resized() {
    let target = process("running");
    let mut panel = Panel::new(vec![target.clone()]);
    panel.logs = Some(logs(1));
    panel.confirm_stop = Some(target);
    for (width, height) in [(44, 12), (100, 29)] {
        let shown = plain(&panel, width, height);
        assert!(
            shown.contains("Stop process-1")
                && shown.contains("Enter stop")
                && shown.contains("Esc cancel"),
            "{shown}"
        );
        assert!(!shown.contains("Ctrl+D"));
    }
}

#[test]
fn terminal_log_view_strips_vt_without_changing_saved_stream_bytes() {
    let mut panel = Panel::new(vec![process("running")]);
    let mut log = logs(0);
    log.interactive = true;
    let raw = "\x1b]0;secret title\x07hello\rDONE\x1b[31m\n";
    log.views[0].pages.push_back(crate::tools::processes::Page {
        text: raw.into(),
        start: 0,
        end: raw.len() as u64,
        length: raw.len() as u64,
    });
    panel.logs = Some(log);
    let rendered = plain(&panel, 80, 14);
    assert!(rendered.contains("DONEo"), "{rendered}");
    assert!(!rendered.contains("[ESC]"), "{rendered}");
    assert!(!rendered.contains("secret title"), "{rendered}");
    assert_eq!(panel.logs.as_ref().unwrap().views[0].text(), raw);
}

#[test]
fn paused_output_wraps_at_spaces_inside_the_inset() {
    let mut panel = Panel::new(vec![process("running")]);
    let mut view = logs(0);
    view.views[0]
        .pages
        .push_back(crate::tools::processes::Page {
            start: 0,
            text: "alpha beta gamma delta epsilon zeta eta theta iota kappa\n".into(),
            ..Default::default()
        });
    view.views[0].follow = false;
    panel.logs = Some(view);
    let text = plain(&panel, 30, 14);
    assert!(text.contains("paused"), "{text}");
    for word in ["alpha", "epsilon", "kappa"] {
        assert!(text.contains(word), "{word} split:\n{text}");
    }
}
