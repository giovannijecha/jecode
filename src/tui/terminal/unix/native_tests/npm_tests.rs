use super::*;
use std::path::PathBuf;

#[test]
#[ignore = "requires a native PTY and a staged npm package"]
fn npm_launcher_native_tui() {
    let node = PathBuf::from(
        std::env::var_os("JECODE_NPM_NODE").expect("set JECODE_NPM_NODE to the absolute node path"),
    );
    let launcher = PathBuf::from(
        std::env::var_os("JECODE_NPM_LAUNCHER")
            .expect("set JECODE_NPM_LAUNCHER to the packed bin/jecode.cjs"),
    );
    assert!(node.is_absolute() && node.is_file());
    assert!(launcher.is_absolute() && launcher.is_file());
    let mut terminal = driver::Pty::new_external(&node, &launcher);
    terminal.wait("1/5");
    terminal.send(b"router");
    terminal.wait("router");
    for (columns, rows) in [(44, 12), (80, 24)] {
        let at = terminal.mark();
        terminal.resize(columns, rows);
        terminal.wait_after("router", at);
    }
    terminal.send(b"\r");
    terminal.wait("2/5");
    let at = terminal.raw().len();
    terminal.send(b"\x11");
    terminal.wait_raw(b"\x1b[?1049l", at);
    terminal.finish("");
    terminal.ensure_no_text("jecode resume ", 0);
}
