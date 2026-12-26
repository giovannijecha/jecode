//! Settled interactions: decoded input, draft capture and render-to-VT preparation.
use super::{Directory, Display, Instant, drain, mixed_app};
use crate::tui::{keys::Decoded, selector::Purpose, terminal::Key};

fn key(code: u16, modifiers: u8) -> Decoded {
    Decoded::Key(Key {
        code,
        modifiers,
        character: 0,
    })
}

/// Time from the end of session replay to the first VT frame containing the
/// final answer, then to completed layout. No terminal writes or provider calls.
#[test]
#[ignore = "release resume and cold layout timings; synthetic history"]
fn resume_frames() {
    println!("META,120x30,turns,first_us,complete_us,passes,first_pass");
    for turns in [1, 200, 1000] {
        let (home, directory) = (Directory::new(), Directory::new());
        let mut app = mixed_app(turns, &home, &directory);
        app.state.width = 120;
        app.state.height = 30;
        let mut display = Display::new((120, 30));
        let mut first = None;
        let start = Instant::now();
        for pass in 1..=4096 {
            let frame = display.update(
                &app.state,
                "fixture/model",
                "fixture directory",
                Instant::now(),
            );
            let elapsed = start.elapsed().as_micros();
            if first.is_none() && frame.contains("FINAL-ANSWER-MARK") {
                first = Some((elapsed, pass));
            }
            if !display.needs_draw(&app.state, Instant::now()) {
                let (seen, first_pass) = first.expect("missing last answer");
                println!("LAYOUT,{turns},{seen},{elapsed},{pass},{first_pass}");
                break;
            }
        }
        assert!(!display.needs_draw(&app.state, Instant::now()));
    }
}

#[test]
#[ignore = "release menu and input timings; synthetic history, no terminal writes"]
fn menu_frames() {
    println!("META,120x30,turns,repeat,action,input_ns,capture_ns,render_ns,vt_bytes");
    for turns in [0, 200, 1000] {
        let (home, directory) = (Directory::new(), Directory::new());
        let mut app = mixed_app(turns, &home, &directory);
        app.state.width = 120;
        app.state.height = 30;
        app.renderer = Display::new((120, 30));
        assert_eq!(app.state.items.is_empty(), turns == 0);
        let start = Instant::now();
        drain(&mut app.renderer, &app.state);
        println!("LAYOUT,{turns},{}", start.elapsed().as_micros());
        for repeat in -5..100 {
            for (name, event) in [
                ("type", Decoded::Text("x".into())),
                ("erase", key(8, 0)),
                ("open", key(71, 4)),
                ("down", key(40, 0)),
                ("wheel", Decoded::Scroll(3)),
                ("filter", Decoded::Text("settings".into())),
                ("settings", key(13, 0)),
                ("back", key(27, 0)),
                ("close", key(27, 0)),
                ("slash", Decoded::Text("/".into())),
                ("clear", key(8, 0)),
                ("scroll", Decoded::Scroll(-3)),
                ("return", Decoded::Scroll(3)),
            ] {
                if turns == 0 && matches!(name, "scroll" | "return") {
                    continue;
                }
                let start = Instant::now();
                let quit = app.input(event).unwrap();
                let handled = Instant::now();
                app.capture_input();
                app.persist_input(false);
                let captured = Instant::now();
                let bytes = drain(&mut app.renderer, &app.state);
                let render = captured.elapsed();
                assert!(!quit && bytes > 0, "{turns} {name}");
                match name {
                    "open" => assert!(matches!(
                        app.state.selector.as_ref().unwrap().purpose,
                        Purpose::Commands { .. }
                    )),
                    "settings" => assert!(matches!(
                        app.state.selector.as_ref().unwrap().purpose,
                        Purpose::Settings
                    )),
                    "close" => assert!(app.state.selector.is_none()),
                    "slash" => assert!(app.state.suggestions.panel),
                    "clear" => assert!(app.state.editor.text.is_empty()),
                    "scroll" => assert!(app.renderer.reading()),
                    "return" => assert!(!app.renderer.reading()),
                    _ => {}
                }
                if repeat >= 0 {
                    println!(
                        "STEP,{turns},{repeat},{name},{},{},{},{bytes}",
                        (handled - start).as_nanos(),
                        (captured - handled).as_nanos(),
                        render.as_nanos()
                    );
                }
            }
        }
    }
}
