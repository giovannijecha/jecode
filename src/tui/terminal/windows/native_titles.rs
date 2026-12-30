use super::*;

#[test]
#[ignore = "requires Windows ConPTY for native title lifetime checks"]
fn native_windows_terminal_titles() {
    println!(
        "{}",
        run_scenario("title-variants", Duration::from_secs(60))
    );
}

pub(super) fn console() {
    // The encoded long title exceeds the Windows command-line limit. Recovery
    // must carry it without truncation, including after the adapter is killed.
    for previous in [
        String::new(),
        format!("{}🙂", "界".repeat(6000)),
        "Jecode".into(),
    ] {
        console_probe::set_title(&previous);
        assert_eq!(title(), previous);
        for killed in [false, true] {
            let mut terminal = Terminal::open().unwrap();
            assert_eq!(title(), "Jecode", "TUI did not replace the previous title");
            if killed {
                terminal.close_for_fixture();
            }
            drop(terminal);
            assert_eq!(title(), previous, "previous title was not restored");
        }
    }
    for killed in [false, true] {
        console_probe::set_title(CUSTOM_TITLE);
        let mut terminal = Terminal::open().unwrap();
        assert_eq!(title(), "Jecode");
        console_probe::set_title("Changed while Jecode runs β🙂");
        if killed {
            terminal.close_for_fixture();
        }
        drop(terminal);
        assert_eq!(title(), "Changed while Jecode runs β🙂");
    }
    console_probe::set_title(CUSTOM_TITLE);
}
