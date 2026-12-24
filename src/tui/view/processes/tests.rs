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
        awaited: false,
        alerts: None,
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
        input_mode: false,
    }
}

#[test]
fn alerts_share_the_time_and_tab_rows_without_replacing_status_or_controls() {
    let mut running = process("running");
    running.alerts = Some(true);
    running.awaited = true;
    running.command = "watch changes ".repeat(12);
    running.id = "process-1793119373364-13804-6".into();
    let mut panel = Panel::new(vec![running.clone()]);
    for width in [44, 72, 80, 120] {
        let text = plain(&panel, width, 24);
        for part in [
            "› running  watch",
            "alerts on · ",
            "b background",
            "m mute",
            "Ctrl+D stop",
        ] {
            assert!(text.contains(part), "{text}");
        }
        if width >= 80 {
            assert!(text.contains(&running.id), "{text}");
        }
    }
    panel.confirm_stop = Some(running.clone());
    assert!(!plain(&panel, 80, 24).contains("m mute"));
    panel.confirm_stop = None;
    running.alerts = Some(false);
    panel.logs = Some(Logs {
        id: running.id.clone(),
        process: Some(running),
        ..logs(0)
    });
    for width in [24, 40, 44, 80] {
        let text = plain(&panel, width, 24);
        assert!(text.contains("m unmute"), "{text}");
        if width >= 44 {
            assert!(text.contains("muted · following"), "{text}");
        }
        if width >= 40 {
            assert!(text.contains("Output   Errors"), "{text}");
        }
        assert!(
            render(&panel, width, 24)
                .iter()
                .all(|line| panel::cells(line) <= width)
        );
    }
}

#[test]
fn a_filter_alone_does_not_enable_controls_on_stale_or_interactive_logs() {
    let mut panel = Panel::new(vec![process("running")]);
    assert!(panel.selected_monitor().is_none());
    for status in ["exited", "stopping", "running"] {
        let mut target = process(status);
        target.alerts = Some(true);
        panel.logs = Some(Logs {
            interactive: status == "running",
            process: Some(target),
            ..logs(0)
        });
        assert!(panel.selected_monitor().is_none());
        let text = plain(&panel, 80, 24);
        assert!(
            !text.contains("alerts on") && !text.contains("m mute"),
            "{text}"
        );
    }
}

#[test]
fn a_legacy_app_keeps_manual_stop_without_background_or_input_controls() {
    let legacy = Process {
        id: "persistent-1-2-3".into(),
        command: "Legacy · app.exe".into(),
        alerts: Some(true),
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
    assert!(confirm.contains("Stop this process?"), "{confirm}");
}

#[test]
fn a_root_exit_keeps_the_running_descendants_visible() {
    let mut output = logs(0);
    let running = output.process.as_mut().unwrap();
    running.alerts = Some(false);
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
    assert!(plain(&panel, 24, 24).contains("› root exited 7"));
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
        assert!(text.contains("m unmute"), "{text}");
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
    assert!(text.contains("Processes › powershell"), "{text}");
    assert!(
        text.contains(" · process-1793119373364-13804-6") && text.contains("exited 0"),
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
    assert!(!ordinary.contains("process-1793"), "{ordinary}");
    let wide = plain(&panel, 120, 12);
    assert!(wide.contains("exited 1 · 2m 14s · process-1793"), "{wide}");
}

#[test]
fn one_row_stop_confirmation_keeps_its_question_visible() {
    let mut panel = Panel::new(vec![process("running")]);
    panel.confirm_stop = Some(process("running"));
    assert!(plain(&panel, 40, 1).contains("Stop this process?"));
}

#[test]
fn list_is_a_standard_menu_with_status_command_id_and_empty_message() {
    let active = plain(&Panel::new(vec![process("running")]), 80, 10);
    assert!(active.contains("Processes · this conversation"));
    assert!(active.contains("1 running"), "{active}");
    assert!(active.contains("› running  printf catalog"), "{active}");
    assert!(active.contains("process-1"), "{active}");
    assert!(active.contains(" Ctrl+D stop"), "{active}");
    let empty = plain(&Panel::new(vec![]), 80, 8);
    assert!(empty.contains("No processes yet"));
    assert!(empty.contains(" Esc close"));
}

#[test]
fn stop_confirmation_replaces_the_key_row_and_marks_the_target() {
    let mut panel = Panel::new(vec![process("running")]);
    panel.confirm_stop = Some(process("running"));
    let rows = render(&panel, 80, 10);
    let text = plain(&panel, 80, 10);
    assert!(text.contains("Stop this process?"), "{text}");
    assert!(text.contains(" Enter stop"));
    assert!(text.contains(" Esc cancel"));
    assert!(!text.contains("Ctrl+D"));
    let target = rows
        .iter()
        .find(|row| row.plain().contains("printf catalog"))
        .unwrap();
    assert!(
        target
            .spans
            .iter()
            .any(|span| span.text.contains("printf catalog") && span.style == BAD)
    );
    panel.logs = Some(logs(0));
    assert!(plain(&panel, 80, 10).contains("Stop this process?"));
    panel.confirm_stop = Some(process("exited"));
    let finished = plain(&panel, 80, 10);
    assert!(finished.contains("Already finished"));
    assert!(finished.contains(" Enter back"));
}

#[test]
fn output_has_breadcrumb_status_stream_tabs_and_follow_mode() {
    let mut panel = Panel::new(vec![process("running")]);
    panel.logs = Some(logs(1));
    let view = plain(&panel, 80, 12);
    assert!(view.contains("Processes › printf catalog"), "{view}");
    assert!(view.contains("running · "), "{view}");
    assert!(view.contains(" · process-1"), "{view}");
    assert!(view.contains("Output   Errors"), "{view}");
    assert!(view.contains("following"));
    assert!(view.contains("No output yet"));
    assert!(view.contains("Tab Output"));
    assert!(view.contains(" Esc back"));
    let rows = render(&panel, 80, 12);
    let underline = rows.iter().find(|row| row.plain().contains('━')).unwrap();
    // The active section's underline sits under "Errors".
    let start = underline.plain().chars().position(|c| c == '━').unwrap();
    let names = rows
        .iter()
        .find(|row| row.plain().contains("Output   Errors"))
        .unwrap()
        .plain();
    assert_eq!(names.chars().position(|c| c == 'E'), Some(start));
}

#[test]
fn interactive_output_shows_input_entry_and_explicit_exit_keys() {
    let mut panel = Panel::new(vec![process("running")]);
    let mut log = logs(0);
    log.interactive = true;
    panel.logs = Some(log);
    let browsing = plain(&panel, 80, 14);
    assert!(browsing.contains("i input"), "{browsing}");

    panel.logs.as_mut().unwrap().input_mode = true;
    let typing = plain(&panel, 80, 14);
    assert!(typing.contains("Ctrl+] back"), "{typing}");
    assert!(typing.contains("Ctrl+C interrupt"), "{typing}");
    assert!(!typing.contains("Tab Errors"), "{typing}");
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
