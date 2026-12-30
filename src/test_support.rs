use crate::json::{self, Value};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};
mod protocol;
pub mod server;
pub use protocol::{completion, stored_tool_call, tool_call};

fn message_text(message: &Value) -> Option<&str> {
    let content = message.get("content");
    content
        .and_then(Value::as_str)
        .or_else(|| content?.as_array()?.first()?.get("text")?.as_str())
}

fn is_snapshot(message: &Value) -> bool {
    message_text(message).is_some_and(|text| {
        text.starts_with(crate::context::PROJECT_HEADER)
            || text.starts_with(crate::context::SKILLS_HEADER)
    })
}

/// Whether a request message carries runtime state or an instruction
/// snapshot rather than conversation.
pub fn is_request_state(message: &Value) -> bool {
    message.get("jecode_request_state") == Some(&Value::Bool(true))
        || is_snapshot(message)
        || message_text(message).is_some_and(|text| text.starts_with("Jecode session state"))
}

fn request_items(body: &Value) -> &[Value] {
    body.get("messages")
        .or_else(|| body.get("input"))
        .and_then(Value::as_array)
        .expect("Fixture request has messages")
}

/// The last snapshot of either source, for single-source fixtures.
pub fn latest_snapshot(body: &Value) -> Option<String> {
    request_items(body)
        .iter()
        .rev()
        .find(|message| is_snapshot(message))
        .and_then(message_text)
        .map(str::to_owned)
}

/// Instruction snapshots in a request, in the order first sent.
pub fn snapshot_count(body: &Value) -> usize {
    request_items(body)
        .iter()
        .filter(|message| is_snapshot(message))
        .count()
}

/// History assertions exclude runtime state, which stays where it was first
/// sent; wire tests inspect it directly.
pub fn durable_messages(messages: &[Value]) -> Vec<Value> {
    messages
        .iter()
        .filter(|message| !is_request_state(message))
        .cloned()
        .collect()
}

/// The latest runtime state text in a request, wherever it was first sent.
pub fn latest_state(body: &Value) -> String {
    request_items(body)
        .iter()
        .rev()
        .find(|message| is_request_state(message) && !is_snapshot(message))
        .and_then(message_text)
        .map(str::to_owned)
        .expect("Fixture request has runtime state")
}

pub fn request_messages(body: &Value) -> Vec<Value> {
    durable_messages(
        body.get("messages")
            .or_else(|| body.get("input"))
            .and_then(Value::as_array)
            .expect("Fixture request has messages"),
    )
}

static NEXT_FIXTURE: AtomicU64 = AtomicU64::new(0);

pub(crate) fn fixture_base() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/test-fixtures")
        .join(std::env::consts::OS)
}

pub struct Directory {
    path: PathBuf,
}

impl Directory {
    pub fn new() -> Self {
        let base = fixture_base();
        fs::create_dir_all(&base).unwrap();
        loop {
            let path = base.join(format!(
                "{}-{}",
                std::process::id(),
                NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&path) {
                Ok(()) => return Self { path },
                // A prior crashed test can leave this name behind, and the
                // operating system can later reuse its process identifier.
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("Could not create isolated fixture: {error}"),
            }
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        let base = fixture_base();
        assert!(self.path.starts_with(base));
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// A directory link: a symbolic link on Unix, a junction on Windows.
pub fn link_directory(target: &Path, link: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    {
        let created = std::process::Command::new("cmd.exe")
            .args(["/c", "mklink", "/J"])
            .arg(link.to_string_lossy().replace('/', "\\"))
            .arg(target.to_string_lossy().replace('/', "\\"))
            .output()
            .unwrap();
        assert!(created.status.success(), "{created:?}");
    }
}

/// A prior exchange large enough to make a synthetic provider rejection
/// recoverable without shrinking the original user request under test.
pub fn prior_compactable_exchange(bytes: usize) -> [Value; 2] {
    const PHRASE: &str = "Earlier assistant observation. ";
    // About three fifths of the fixed request leaves summary room after the
    // learned 75% ceiling without creating extra summary portions.
    [
        Value::object([
            ("role", Value::string("user")),
            ("content", Value::string("Review earlier observations.")),
        ]),
        Value::object([
            ("role", Value::string("assistant")),
            (
                "content",
                Value::string(PHRASE.repeat(bytes.saturating_mul(3).div_ceil(5 * PHRASE.len()))),
            ),
        ]),
    ]
}

/// A fixed loopback script cannot recover by retrying an extra request.
pub fn reject_unexpected_retry(event: crate::events::Event) -> Result<(), String> {
    if let crate::events::Event::Recovering { error, .. } = event {
        return Err(format!("Unexpected fixture retry: {error}"));
    }
    Ok(())
}

/// Matching lines in page order, excluding surrounding context.
pub fn search_hits(result: &Value) -> Vec<&Value> {
    let blocks = result
        .get("blocks")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("no blocks in {result:?}"));
    let hits: Vec<_> = blocks
        .iter()
        .flat_map(|block| block.get("lines").unwrap().as_array().unwrap())
        .filter(|line| line.get("match_byte_offset").is_some())
        .collect();
    assert_eq!(
        result.get("matches_returned").and_then(Value::as_usize),
        Some(hits.len())
    );
    hits
}

pub struct Request {
    pub headers: Vec<String>,
    pub body: Value,
}

pub struct HttpFixture {
    pub endpoint: String,
    server: server::Server<Vec<Request>>,
    expected: usize,
}

pub enum Response {
    Json(u16, Value),
    Http(u16, Vec<(String, String)>, Value),
    Stream(Vec<(Duration, String)>),
    GatedStream {
        head: String,
        tail: String,
        release: std::sync::mpsc::Receiver<()>,
    },
}

impl HttpFixture {
    pub fn new(responses: Vec<(u16, Value)>) -> Self {
        Self::responses(
            responses
                .into_iter()
                .map(|(status, value)| Response::Json(status, value))
                .collect(),
            Duration::from_secs(10),
        )
    }

    pub fn streaming(responses: Vec<Response>) -> Self {
        Self::responses(responses, Duration::from_secs(10))
    }
    pub fn streaming_with_wait(responses: Vec<Response>, wait: Duration) -> Self {
        Self::responses(responses, wait)
    }

    fn responses(responses: Vec<Response>, wait: Duration) -> Self {
        let expected = responses.len();
        let server = server::Server::start(move |listener, stop| {
            let mut requests = Vec::new();
            for response in responses {
                // Request preparation belongs to the client. Keep listening
                // until the owning fixture finishes or is dropped.
                let Ok(mut stream) = server::accept(&listener, &stop) else {
                    break;
                };
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                stream
                    .set_write_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut headers = Vec::new();
                let mut length = None;
                loop {
                    let mut line = String::new();
                    assert!(reader.read_line(&mut line).unwrap() > 0);
                    if line == "\r\n" {
                        break;
                    }
                    if let Some((name, value)) = line.split_once(':')
                        && name.eq_ignore_ascii_case("content-length")
                    {
                        length = Some(value.trim().parse::<usize>().unwrap());
                    }
                    headers.push(line.trim_end().into());
                }
                let length = length.unwrap_or(0);
                assert!(length <= 8 * 1024 * 1024);
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                requests.push(Request {
                    headers,
                    body: if body.is_empty() {
                        Value::Null
                    } else {
                        json::parse(std::str::from_utf8(&body).unwrap()).unwrap()
                    },
                });
                match response {
                    Response::Json(status, response) => {
                        let body = response.encode();
                        write!(stream, "HTTP/1.1 {status} Fixture\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
                    }
                    Response::Http(status, headers, response) => {
                        let body = response.encode();
                        write!(stream, "HTTP/1.1 {status} Fixture\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n", body.len()).unwrap();
                        for (name, value) in headers {
                            write!(stream, "{name}: {value}\r\n").unwrap();
                        }
                        write!(stream, "\r\n{body}").unwrap();
                    }
                    Response::Stream(chunks) => {
                        let length: usize = chunks.iter().map(|(_, chunk)| chunk.len()).sum();
                        write!(stream, "HTTP/1.1 200 Fixture\r\nContent-Type: text/event-stream\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n").unwrap();
                        stream.flush().unwrap();
                        for (delay, chunk) in chunks {
                            if stop.wait(delay).is_err() {
                                break;
                            }
                            if stream
                                .write_all(chunk.as_bytes())
                                .and_then(|_| stream.flush())
                                .is_err()
                            {
                                break;
                            }
                        }
                    }
                    Response::GatedStream {
                        head,
                        tail,
                        release,
                    } => {
                        write!(stream, "HTTP/1.1 200 Fixture\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{head}", head.len() + tail.len()).unwrap();
                        stream.flush().unwrap();
                        let started = Instant::now();
                        loop {
                            if stop.requested() {
                                return requests;
                            }
                            let remaining = wait.saturating_sub(started.elapsed());
                            match release.recv_timeout(remaining.min(Duration::from_millis(20))) {
                                Ok(()) => break,
                                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                                    if !remaining.is_zero() => {}
                                Err(_) => panic!("stream was not observed before completion"),
                            }
                        }
                        // A cancelled client may already have closed the socket.
                        let _ = stream
                            .write_all(tail.as_bytes())
                            .and_then(|_| stream.flush());
                    }
                }
            }
            requests
        });
        let endpoint = format!("{}/chat/completions", server.endpoint);
        Self {
            endpoint,
            server,
            expected,
        }
    }

    pub fn finish(self) -> Vec<Request> {
        let expected = self.expected;
        let requests = self.finish_received();
        assert_eq!(
            requests.len(),
            expected,
            "fixture did not receive every expected request"
        );
        requests
    }

    /// Stops a fixture with optional responses so a test can assert which
    /// requests were not made, without leaving an unexpected client blocked.
    pub fn finish_received(self) -> Vec<Request> {
        self.server.finish()
    }
}

#[test]
fn http_fixture_survives_slow_client_preparation() {
    // The stream gate budget must not limit how long the client has to connect.
    let fixture = HttpFixture::streaming_with_wait(
        vec![Response::Json(200, Value::Null)],
        Duration::from_millis(10),
    );
    thread::sleep(Duration::from_millis(100));
    let address = fixture
        .endpoint
        .strip_prefix("http://")
        .unwrap()
        .split('/')
        .next()
        .unwrap();
    let mut client =
        std::net::TcpStream::connect(address).expect("fixture must live until its client finishes");
    client
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    client
        .write_all(
            b"POST /chat/completions HTTP/1.1\r\nHost: localhost\r\nContent-Length: 2\r\n\r\n{}",
        )
        .unwrap();
    // Waiting for the close would race a concurrent test's child process
    // that briefly inherits the accepted socket; the status line suffices.
    let mut status = [0; 12];
    client.read_exact(&mut status).unwrap();
    assert_eq!(&status, b"HTTP/1.1 200");
    assert_eq!(fixture.finish().len(), 1);
}

#[test]
fn dropping_http_fixture_cancels_an_unreleased_stream() {
    let (_release, released) = std::sync::mpsc::channel();
    let fixture = HttpFixture::streaming_with_wait(
        vec![Response::GatedStream {
            head: "head".into(),
            tail: "tail".into(),
            release: released,
        }],
        Duration::from_secs(180),
    );
    let address = fixture
        .endpoint
        .strip_prefix("http://")
        .unwrap()
        .split('/')
        .next()
        .unwrap();
    let mut client = std::net::TcpStream::connect(address).unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    client
        .write_all(
            b"POST /chat/completions HTTP/1.1\r\nHost: localhost\r\nContent-Length: 2\r\n\r\n{}",
        )
        .unwrap();
    let mut reader = BufReader::new(client);
    let mut status = String::new();
    reader.read_line(&mut status).unwrap();
    assert!(status.starts_with("HTTP/1.1 200"));
    let started = Instant::now();
    drop(fixture);
    assert!(started.elapsed() < Duration::from_secs(2));
}

/// Compiles one small cross-platform native test runner with `rustc` once per
/// test binary, avoiding any external shell dependency on Windows or Unix.
pub(crate) fn command_fixture() -> &'static Path {
    static FIXTURE: std::sync::OnceLock<(Directory, PathBuf)> = std::sync::OnceLock::new();
    FIXTURE
        .get_or_init(|| {
            let directory = Directory::new();
            let source = directory.path().join("cmd_fixture.rs");
            fs::write(
                &source,
                r#"
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

fn main() {
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if let Some(text) = arg.strip_prefix("out:") {
            let mut out = io::stdout().lock();
            out.write_all(text.as_bytes()).unwrap();
            out.flush().unwrap();
        } else if let Some(text) = arg.strip_prefix("err:") {
            let mut err = io::stderr().lock();
            err.write_all(text.as_bytes()).unwrap();
            err.flush().unwrap();
        } else if let Some(rest) = arg.strip_prefix("write:") {
            let (path, text) = rest.split_once(':').unwrap();
            fs::write(path, text).unwrap();
        } else if let Some(rest) = arg.strip_prefix("append:") {
            let (path, text) = rest.split_once(':').unwrap();
            let mut file = OpenOptions::new().create(true).append(true).open(path).unwrap();
            file.write_all(text.as_bytes()).unwrap();
            file.flush().unwrap();
        } else if let Some(path) = arg.strip_prefix("wait:") {
            while !Path::new(path).exists() {
                thread::sleep(Duration::from_millis(20));
            }
        } else if let Some(ms) = arg.strip_prefix("sleep:") {
            thread::sleep(Duration::from_millis(ms.parse().unwrap()));
        } else if arg == "count-stdin" {
            let mut input = Vec::new();
            io::stdin().read_to_end(&mut input).unwrap();
            print!("{}", input.len());
            io::stdout().flush().unwrap();
        } else if let Some(count) = arg.strip_prefix("pad:") {
            let n: usize = count.parse().unwrap();
            let mut out = io::stdout().lock();
            out.write_all(&vec![b' '; n]).unwrap();
            out.write_all(b"y").unwrap();
            out.flush().unwrap();
        } else if let Some(count) = arg.strip_prefix("pad-err:") {
            let n: usize = count.parse().unwrap();
            let mut err = io::stderr().lock();
            err.write_all(&vec![b' '; n]).unwrap();
            err.write_all(b"y").unwrap();
            err.flush().unwrap();
        } else if let Some(path) = arg.strip_prefix("cat:") {
            let bytes = fs::read(path).unwrap();
            let mut out = io::stdout().lock();
            out.write_all(&bytes).unwrap();
            out.flush().unwrap();
        } else if arg == "cat-next" {
            let path = args.next().unwrap();
            let bytes = fs::read(path).unwrap();
            let mut out = io::stdout().lock();
            out.write_all(&bytes).unwrap();
            out.flush().unwrap();
        } else if let Some(path) = arg.strip_prefix("cat-err:") {
            let bytes = fs::read(path).unwrap();
            let mut err = io::stderr().lock();
            err.write_all(&bytes).unwrap();
            err.flush().unwrap();
        } else if arg == "check-tmp" {
            for var in ["JECODE_TMP", "TMPDIR", "TEMP", "TMP"] {
                let value = std::env::var(var).expect(var);
                assert!(!value.is_empty(), "{var} is empty");
            }
            let tmp = std::env::var("TMPDIR").unwrap();
            let created = Path::new(&tmp).join("check.tmp");
            fs::write(&created, "temp").unwrap();
            let mut out = io::stdout().lock();
            writeln!(out, "{}", created.display()).unwrap();
            out.flush().unwrap();
        } else if arg == "heartbeat" {
            Command::new(std::env::current_exe().unwrap())
                .arg("heartbeat-child")
                .stdin(Stdio::null())
                .stdout(Stdio::inherit())
                .stderr(Stdio::inherit())
                .spawn()
                .unwrap();
        } else if arg == "heartbeat-child" {
            loop {
                let mut file = OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open("heartbeat")
                    .unwrap();
                file.write_all(b"x").unwrap();
                file.flush().unwrap();
                thread::sleep(Duration::from_millis(50));
            }
        } else if let Some(rest) = arg.strip_prefix("short-child:") {
            let (ms, text) = rest.split_once(':').unwrap();
            Command::new(std::env::current_exe().unwrap())
                .args([&format!("sleep:{ms}"), &format!("out:{text}")])
                .stdin(Stdio::null())
                .stdout(Stdio::inherit())
                .stderr(Stdio::inherit())
                .spawn()
                .unwrap();
        } else if let Some(code) = arg.strip_prefix("exit:") {
            std::process::exit(code.parse().unwrap());
        }
    }
}
"#,
            )
            .unwrap();
            let executable = directory
                .path()
                .join(format!("cmd_fixture{}", std::env::consts::EXE_SUFFIX));
            let mut compiler = std::process::Command::new(
                std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()),
            );
            compiler
                .arg(&source)
                .args(["--edition=2024", "-o"])
                .arg(&executable);
            if let Some(linker) = std::env::var_os("CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_LINKER")
            {
                let mut option = std::ffi::OsString::from("linker=");
                option.push(linker);
                compiler.arg("-C").arg(option);
            }
            let status = compiler
                .status()
                .expect("rustc must compile the original command test fixture");
            assert!(status.success());
            (directory, executable)
        })
        .1
        .as_path()
}

pub(crate) fn execute_args(steps: &[&str]) -> Value {
    Value::object([
        (
            "executable",
            Value::string(command_fixture().to_string_lossy()),
        ),
        (
            "args",
            Value::Array(steps.iter().map(|step| Value::string(*step)).collect()),
        ),
    ])
}
