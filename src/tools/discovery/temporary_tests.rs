//! Search uses the same temporary references and Read permissions as read.
use crate::{
    cancel::Cancellation,
    json::Value,
    permissions::{Level, Permissions, Verdict},
    scratch::{Area, environment_path},
    test_support::{Directory, link_directory, server},
    tools::{Begun, Tools},
};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::time::Duration;

struct Fixture {
    _project: Directory,
    _home: Directory,
    tools: Tools,
    permissions: Permissions,
}

impl Fixture {
    fn new() -> Self {
        let project = Directory::new();
        let home = Directory::new();
        let mut tools = Tools::new(project.path()).unwrap();
        tools.configure_temporary(
            Area::new(
                home.path(),
                home.path().join("tmp"),
                tools.root().to_path_buf(),
                "123-1-0",
            )
            .unwrap(),
        );
        let permissions = Permissions::default();
        permissions.set_level(Level::Read).unwrap();
        Self {
            _project: project,
            _home: home,
            tools,
            permissions,
        }
    }

    fn call(&self, name: &str, arguments: Value) -> Value {
        let arguments = arguments.encode();
        let access = self.tools.access(name, &arguments);
        if let Some(access) = &access {
            assert!(matches!(self.permissions.check(access), Verdict::Allow));
        } else {
            assert_eq!(name, "web", "{name} must be a permitted read");
        }
        self.tools
            .execute_begun(
                Begun::default().with_permission(self.permissions.level(), access),
                name,
                &arguments,
                &Cancellation::default(),
            )
            .result
    }

    fn search(&self, path: &str, query: &str) -> Value {
        self.call(
            "search",
            Value::object([
                ("path", Value::string(path)),
                ("query", Value::string(query)),
            ]),
        )
    }
}

#[test]
fn fetch_text_path_round_trips_in_read_mode() {
    const BODY: &str = "first line\r\ncaffè: needle\r\nlast line\r\n";
    let server = server::Server::start(|listener, stop| {
        let mut stream = server::accept(&listener, &stop).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut request = BufReader::new(&mut stream);
        let mut line = String::new();
        loop {
            line.clear();
            assert_ne!(request.read_line(&mut line).unwrap(), 0);
            if line == "\r\n" {
                break;
            }
        }
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{BODY}",
            BODY.len(),
        )
        .unwrap();
    });
    let fixture = Fixture::new();
    let fetched = fixture.call(
        "web",
        Value::object([
            ("action", Value::string("fetch")),
            ("url", Value::string(&server.endpoint)),
            ("timeout_seconds", Value::number(5)),
        ]),
    );
    server.finish();
    assert_eq!(
        fetched.get("status"),
        Some(&Value::number(200)),
        "{fetched:?}"
    );
    let reference = fetched.get("text_path").and_then(Value::as_str).unwrap();
    assert!(reference.starts_with("tmp:"), "{reference}");

    let result = fixture.search(reference, "needle");
    let matches = result
        .get("matches")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("{result:?}"));
    assert_eq!(matches.len(), 1, "{result:?}");
    assert_eq!(result.get("complete"), Some(&Value::Bool(true)));
    assert_eq!(result.get("files_searched"), Some(&Value::number(1)));
    assert_eq!(result.get("path").and_then(Value::as_str), Some(reference));
    let hit = &matches[0];
    let path = hit.get("path").unwrap();
    let offset = hit.get("byte_offset").unwrap();
    assert_eq!(path.as_str(), Some(reference));
    assert_eq!(hit.get("line"), Some(&Value::number(2)));
    assert_eq!(offset.as_usize(), BODY.find("needle"));

    let read = fixture.call(
        "read",
        Value::object([("path", path.clone()), ("byte_offset", offset.clone())]),
    );
    assert_eq!(
        read.get("content").and_then(Value::as_str),
        Some("needle\r\nlast line\r\n"),
        "{read:?}"
    );
}

#[test]
fn absolute_path_in_the_current_area_keeps_its_read_access() {
    let fixture = Fixture::new();
    let (_, file) = fixture
        .tools
        .temporary()
        .unwrap()
        .file("probe.txt", true)
        .unwrap();
    fs::write(&file, "probe needle\n").unwrap();
    let absolute = environment_path(&file);
    let absolute = absolute.to_str().unwrap();
    let result = fixture.search(absolute, "needle");
    let hits = result
        .get("matches")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("{result:?}"));
    assert_eq!(hits.len(), 1, "{result:?}");
    let hit = &hits[0];
    assert_eq!(hit.get("path").and_then(Value::as_str), Some(absolute));
    let read = fixture.call(
        "read",
        Value::object([
            ("path", hit.get("path").unwrap().clone()),
            ("byte_offset", hit.get("byte_offset").unwrap().clone()),
        ]),
    );
    assert_eq!(
        read.get("content").and_then(Value::as_str),
        Some("needle\n")
    );
}

#[test]
fn a_temporary_reference_does_not_search_a_directory_or_accept_a_pattern() {
    let fixture = Fixture::new();
    let (_, file) = fixture
        .tools
        .temporary()
        .unwrap()
        .file("nested/probe.txt", true)
        .unwrap();
    fs::write(file, "needle\n").unwrap();
    let directory = fixture.search("tmp:nested", "needle");
    assert_eq!(
        directory.get("complete"),
        Some(&Value::Bool(false)),
        "{directory:?}"
    );
    assert_eq!(directory.get("files_searched"), Some(&Value::number(0)));
    assert_eq!(directory.get("matches"), Some(&Value::Array(Vec::new())));
    let errors = directory.get("errors").and_then(Value::as_array).unwrap();
    assert_eq!(errors.len(), 1);
    assert_eq!(
        errors[0].get("path").and_then(Value::as_str),
        Some("tmp:nested")
    );

    let patterned = fixture.call(
        "search",
        Value::object([
            ("path", Value::string("tmp:nested/probe.txt")),
            ("query", Value::string("needle")),
            ("pattern", Value::string("*.txt")),
        ]),
    );
    assert!(
        patterned
            .get("error")
            .and_then(Value::as_str)
            .is_some_and(|error| error.starts_with("pattern selects project paths")),
        "{patterned:?}"
    );
}

#[test]
fn list_on_a_temporary_path_points_to_read_and_search() {
    let fixture = Fixture::new();
    let (root, file) = fixture
        .tools
        .temporary()
        .unwrap()
        .file("nested/probe.txt", true)
        .unwrap();
    fs::write(&file, "needle\n").unwrap();
    let root = environment_path(&root);
    let absolute = environment_path(file.parent().unwrap());
    for path in [
        "tmp:nested",
        absolute.to_str().unwrap(),
        "tmp:",
        root.to_str().unwrap(),
    ] {
        let listed = fixture.call("list", Value::object([("path", Value::string(path))]));
        assert_eq!(
            listed.get("error").and_then(Value::as_str),
            Some(
                "list needs a project directory; a session temporary path is not listed: use read or search on one tmp: file"
            ),
            "{listed:?}"
        );
    }
}

#[test]
fn temporary_search_refuses_invalid_paths_and_links_as_read_does() {
    let fixture = Fixture::new();
    let outside = Directory::new();
    let file = outside.path().join("probe.txt");
    fs::write(&file, "needle\n").unwrap();
    let root = fixture.tools.temporary().unwrap().ensure().unwrap();
    link_directory(outside.path(), &root.join("linked"));

    for (path, reason) in [
        ("tmp:linked/probe.txt", "link or junction"),
        ("tmp:../probe.txt", "without traversal"),
        ("tmp:missing.txt", "Could not inspect temporary path"),
    ] {
        let read = fixture.call("read", Value::object([("path", Value::string(path))]));
        let search = fixture.search(path, "needle");
        assert!(
            read.get("error")
                .and_then(Value::as_str)
                .is_some_and(|error| error.contains(reason)),
            "{read:?}"
        );
        assert_eq!(search.get("error"), read.get("error"), "{search:?}");
    }

    let arguments = Value::object([
        (
            "path",
            Value::string(environment_path(&file).to_str().unwrap()),
        ),
        ("query", Value::string("needle")),
    ]);
    let access = fixture.tools.access("search", &arguments.encode()).unwrap();
    assert!(access.outside);
    assert!(matches!(
        fixture.permissions.check(&access),
        Verdict::Unavailable(_)
    ));
}
