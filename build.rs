//! Compile owned platform adapters during the build, never at runtime.
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/native");
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo OUT_DIR"));
    let target = env::var("CARGO_CFG_TARGET_OS").expect("Cargo target OS");
    let arch = env::var("CARGO_CFG_TARGET_ARCH").expect("Cargo target architecture");
    // The Linux x32 ABI also reports x86_64, but uses 32-bit pointers.
    let width = env::var("CARGO_CFG_TARGET_POINTER_WIDTH").expect("Cargo target pointer width");
    if arch != "x86_64" || width != "64" || !matches!(target.as_str(), "windows" | "linux") {
        let triple = env::var("TARGET").expect("Cargo TARGET");
        panic!("Jecode supports only Windows x64 and Linux x64; requested {triple}");
    }
    let mut assets = Vec::new();
    shell(&out, &mut assets, &target);
    sandbox_probe(&out, &target);
    if target == "windows" {
        windows(&out, &mut assets);
    } else {
        linux(&out, &mut assets);
    }
    let mut table =
        String::from("fn asset(name: &str) -> Option<&'static [u8]> {\n    match name {\n");
    for (name, path) in assets {
        table.push_str(&format!(
            "        {name:?} => Some(include_bytes!({:?})),\n",
            path.to_string_lossy()
        ));
    }
    table.push_str("        _ => None,\n    }\n}\n");
    fs::write(out.join("native_assets.rs"), table).expect("Write embedded native assets");
}

fn shell(out: &Path, assets: &mut Vec<(String, PathBuf)>, target: &str) {
    println!("cargo:rerun-if-changed=src/shell.rs");
    println!("cargo:rerun-if-changed=src/shell");
    let binary = out.join(if target == "windows" {
        "jecode-shell.exe"
    } else {
        "jecode-shell"
    });
    let mut command = rust_command("jecode_shell", target);
    command.arg("src/shell/entry.rs").arg("-o").arg(&binary);
    checked(&mut command, "shell");
    assets.push(("shell".into(), binary));
}

fn sandbox_probe(out: &Path, target: &str) {
    let source = "src/test_support/sandbox_probe.rs";
    println!("cargo:rerun-if-changed={source}");
    let mut command = rust_command("jecode_sandbox_probe", target);
    // The same name on every system, so the test fixture can embed it.
    command
        .arg(source)
        .arg("-o")
        .arg(out.join("sandbox-probe-fixture"));
    checked(&mut command, "sandbox probe");
}

fn rust_command(name: &str, target: &str) -> Command {
    let compiler = env::var_os("RUSTC").expect("Cargo RUSTC");
    let triple = env::var("TARGET").expect("Cargo TARGET");
    let mut command = Command::new(&compiler);
    command.args([
        "--edition=2024",
        "--crate-name",
        name,
        "-Dunsafe_code",
        "-Copt-level=2",
    ]);
    command.arg("--target").arg(&triple);
    if let Some(linker) = env::var_os("RUSTC_LINKER") {
        command
            .arg("-C")
            .arg(format!("linker={}", linker.to_string_lossy()));
    } else if triple.ends_with("windows-gnullvm") {
        let output = Command::new(&compiler)
            .args(["--print", "sysroot"])
            .output()
            .expect("Rust sysroot");
        assert!(output.status.success(), "Could not locate the Rust linker");
        let sysroot = String::from_utf8(output.stdout).expect("UTF-8 sysroot");
        let linker =
            PathBuf::from(sysroot.trim()).join(format!("lib/rustlib/{triple}/bin/rust-lld.exe"));
        command
            .arg("-C")
            .arg(format!("linker={}", linker.display()));
    }
    if target == "windows" {
        command.arg("-Ctarget-feature=+crt-static");
    }
    command
}

fn windows(out: &Path, assets: &mut Vec<(String, PathBuf)>) {
    let root = env::var_os("SystemRoot").expect("Windows builds need SystemRoot");
    let framework = PathBuf::from(root).join("Microsoft.NET/Framework64/v4.0.30319");
    let compiler = framework.join("csc.exe");
    let mut compile = |name: &str, sources: &[&str], references: &[&str]| {
        let binary = out.join(format!("jecode-{name}.exe"));
        let mut command = Command::new(&compiler);
        command.args(["/nologo", "/optimize+", "/target:exe", "/platform:anycpu"]);
        command.arg(format!("/out:{}", binary.display()));
        for reference in references {
            command.arg(format!("/reference:{reference}"));
        }
        for source in sources {
            println!("cargo:rerun-if-changed={source}");
            let source = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join(source);
            command.arg(source.to_string_lossy().replace('/', "\\"));
        }
        checked(&mut command, name);
        assets.push((name.into(), binary));
    };
    compile(
        "supervisor",
        &[
            "src/process/windows.cs",
            "src/process/windows_command.cs",
            "src/process/windows_sandbox.cs",
            "src/process/windows_sandbox_policy.cs",
            "src/process/windows_sandbox_spec.cs",
        ],
        &[],
    );
    compile(
        "pty",
        &["src/pty/windows.cs", "src/process/windows_command.cs"],
        &[],
    );
    compile(
        "launch",
        &[
            "src/tools/launch/windows.cs",
            "src/tools/launch/windows_nested.cs",
            "src/process/windows_command.cs",
        ],
        &[],
    );
    compile(
        "terminal",
        &["src/tui/terminal.cs", "src/native/terminal_entry.cs"],
        &[],
    );
    compile("openai_crypto", &["src/auth/openai/native.cs"], &[]);
    compile(
        "http",
        &["src/native/winhttp.cs", "src/native/winhttp_socket.cs"],
        &[],
    );
}

fn linux(out: &Path, assets: &mut Vec<(String, PathBuf)>) {
    println!("cargo:rerun-if-changed=src/pty/unix_session.h");
    for (name, source, link_dl) in [
        ("pty_unix", "src/pty/unix.c", false),
        ("process_unix", "src/native/process.c", false),
        ("terminal_unix", "src/native/terminal.c", false),
        ("openai_crypto", "src/native/linux_crypto.c", true),
        ("http", "src/native/linux_http.c", true),
    ] {
        println!("cargo:rerun-if-changed={source}");
        let binary = out.join(format!("jecode-{name}"));
        let mut command = c_compiler();
        command.args(["-std=c11", source, "-o"]).arg(&binary);
        if link_dl {
            command.arg("-ldl");
        }
        checked(&mut command, name);
        assets.push((name.into(), binary));
    }
    let fixture = "src/test_support/linux_http_target.c";
    println!("cargo:rerun-if-changed={fixture}");
    let mut command = c_compiler();
    command
        .args(["-std=c11", fixture, "-o"])
        .arg(out.join("http-target-fixture"))
        .arg("-ldl");
    checked(&mut command, "http-target-fixture");

    let binary = out.join("jecode-clipboard_linux");
    let mut command = c_compiler();
    command.arg("-std=c11");
    for source in [
        "src/native/linux_clipboard.c",
        "src/native/linux_clipboard_x11.c",
        "src/native/linux_clipboard_wayland.c",
        "src/native/linux_image.c",
    ] {
        command.arg(source);
    }
    command.arg("-o").arg(&binary).arg("-ldl");
    checked(&mut command, "clipboard_linux");
    assets.push(("clipboard_linux".into(), binary));
}

/// Cross builds use CC_<target>, TARGET_CC or CC. Deny warnings in development
/// only, so a newer system compiler cannot break release builds.
fn c_compiler() -> Command {
    let triple = env::var("TARGET").expect("Cargo TARGET");
    let host = env::var("HOST").expect("Cargo HOST");
    let names = [
        format!("CC_{triple}"),
        format!("CC_{}", triple.replace('-', "_")),
        "TARGET_CC".into(),
        "CC".into(),
    ];
    for name in &names {
        println!("cargo:rerun-if-env-changed={name}");
    }
    let configured = names.iter().find_map(env::var_os);
    let mut command = if let Some(compiler) = configured {
        Command::new(compiler)
    } else if triple == host {
        Command::new("cc")
    } else {
        panic!(
            "Cross-compiling Jecode's C adapters for {triple} on {host} needs a target C \
             compiler: set CC_{} or TARGET_CC",
            triple.replace('-', "_")
        );
    };
    command.args(["-O2", "-Wall", "-Wextra"]);
    if env::var("PROFILE").as_deref() == Ok("debug") {
        command.arg("-Werror");
    }
    command
}

fn checked(command: &mut Command, name: &str) {
    let output = command
        .output()
        .unwrap_or_else(|error| panic!("Could not compile owned {name} adapter: {error}"));
    assert!(
        output.status.success(),
        "Could not compile owned {name} adapter:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
