//! Only own temporary directories are walkable. File references retain read access.
mod paging;
mod pinned;
use super::tests::{paths, put};
use crate::{
    cancel::Cancellation,
    json::Value,
    mode::Mode,
    scratch::{Area, environment_path},
    test_support::{Directory, link_directory, server},
    tools::Tools,
};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::time::Duration;

struct Fixture {
    _project: Directory,
    _home: Directory,
    tools: Tools,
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

        Self {
            _project: project,
            _home: home,
            tools,
        }
    }

    fn call(&self, name: &str, arguments: Value) -> Value {
        let arguments = arguments.encode();
        self.tools
            .execute_in(Mode::Inspect, name, &arguments, &Cancellation::default())
            .result
    }

    fn root(&self) -> std::path::PathBuf {
        self.tools.temporary().unwrap().ensure().unwrap()
    }

    fn list(&self, path: &str) -> Value {
        self.call("list", Value::object([("path", Value::string(path))]))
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
fn fetch_text_path_round_trips_in_inspect() {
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
        .get("blocks")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("{result:?}"));
    assert_eq!(matches.len(), 1, "{result:?}");
    assert_eq!(result.get("complete"), Some(&Value::Bool(true)));
    assert_eq!(result.get("files_searched"), Some(&Value::number(1)));
    assert_eq!(result.get("path").and_then(Value::as_str), Some(reference));
    let hit = crate::test_support::search_hits(&result)[0];
    let path = matches[0].get("path").unwrap();
    let line = hit.get("line").unwrap();
    let offset = hit.get("match_byte_offset").unwrap();
    assert_eq!(path.as_str(), Some(reference));
    assert_eq!(line, &Value::number(2));
    assert_eq!(offset.as_usize(), Some("caffè: ".len()));

    let read = fixture.call(
        "read",
        Value::object([
            ("path", path.clone()),
            ("offset", line.clone()),
            ("byte_offset", offset.clone()),
        ]),
    );
    assert_eq!(
        read.get("content").and_then(Value::as_str),
        Some("2: needle\r\n3: last line\r\n"),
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
        .get("blocks")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("{result:?}"));
    assert_eq!(hits.len(), 1, "{result:?}");
    let hit = crate::test_support::search_hits(&result)[0];
    assert_eq!(hits[0].get("path").and_then(Value::as_str), Some(absolute));
    let read = fixture.call(
        "read",
        Value::object([
            ("path", hits[0].get("path").unwrap().clone()),
            ("offset", hit.get("line").unwrap().clone()),
            ("byte_offset", hit.get("match_byte_offset").unwrap().clone()),
        ]),
    );
    assert_eq!(
        read.get("content").and_then(Value::as_str),
        Some("1: needle\n")
    );
}

#[test]
fn a_single_file_refuses_listing_and_patterns() {
    let fixture = Fixture::new();
    put(&fixture.root(), "nested/probe.txt", "needle");
    assert!(fixture.list("tmp:nested/probe.txt").get("error").is_some());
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
fn directory_aliases_and_absolute_paths_return_reusable_tmp_paths_in_inspect() {
    let fixture = Fixture::new();
    let root = fixture.root();
    put(&root, "nested/probe.txt", "a.b");
    put(&root, "other.txt", "axb");
    put(fixture.tools.root(), "sentinel.txt", "a.b");
    let absolute = environment_path(&root);
    for path in ["tmp:", absolute.to_str().unwrap()] {
        let list = fixture.list(path);
        assert_eq!(list.get("path"), Some(&Value::string("tmp:")));
        assert_eq!(paths(&list, "entries"), ["tmp:nested", "tmp:other.txt"]);
        assert_eq!(
            paths(&fixture.search(path, "a.b"), "blocks"),
            ["tmp:nested/probe.txt"]
        );
    }
    let absolute = environment_path(&root.join("nested"));
    for path in ["tmp:nested", "tmp:nested/", absolute.to_str().unwrap()] {
        let list = fixture.list(path);
        assert_eq!(list.get("path"), Some(&Value::string("tmp:nested")));
        let files = paths(&list, "entries");
        assert_eq!(files, ["tmp:nested/probe.txt"]);
        assert_eq!(paths(&fixture.search(path, "a.b"), "blocks"), files);
        assert_eq!(paths(&fixture.search(files[0], "a.b"), "blocks"), files);
        let read = fixture.call(
            "read",
            Value::object([
                ("path", Value::string(files[0])),
                ("byte_offset", Value::number(0)),
            ]),
        );
        assert_eq!(read.get("content"), Some(&Value::string("1: a.b")));
    }
}

#[test]
fn area_relative_globs_page_without_project_or_nested_gitignore_rules() {
    let fixture = Fixture::new();
    let root = fixture.root();
    put(fixture.tools.root(), ".gitignore", "*.txt\n");
    put(&root, ".gitignore", "*.txt\n");
    put(&root, "web/.gitignore", "deep/\n");
    for path in [
        "web/a.txt",
        "web/deep/b.txt",
        "web/deep/c.md",
        "web/.hidden.txt",
        "outside.txt",
    ] {
        put(&root, path, "needle");
    }
    for (name, key) in [("list", "entries"), ("search", "blocks")] {
        let page = |pattern: &str, offset| {
            let option = if name == "list" {
                ("recursive", Value::Bool(true))
            } else {
                ("query", Value::string("needle"))
            };
            fixture.call(
                name,
                Value::object([
                    ("path", Value::string("tmp:web/")),
                    option,
                    ("pattern", Value::string(pattern)),
                    ("offset", Value::number(offset)),
                    ("limit", Value::number(1)),
                ]),
            )
        };
        let first = page("*.txt", 1);
        assert_eq!(paths(&first, key), ["tmp:web/a.txt"]);
        assert_eq!(first.get("next_offset"), Some(&Value::number(2)));
        let next = page("*.txt", 2);
        assert_eq!(paths(&next, key), ["tmp:web/deep/b.txt"]);
        assert_eq!(next.get("complete"), Some(&Value::Bool(true)));
        assert_eq!(
            paths(&page("web/deep/*.txt", 1), key),
            ["tmp:web/deep/b.txt"]
        );
        assert!(paths(&page("tmp:web/deep/*.txt", 1), key).is_empty());
    }
    let list = fixture.call(
        "list",
        Value::object([
            ("path", Value::string("tmp:web/")),
            ("recursive", Value::Bool(true)),
            ("include_hidden", Value::Bool(true)),
            ("pattern", Value::string("*.txt")),
            ("exclude", Value::Array(vec![Value::string("web/deep/")])),
        ]),
    );
    assert_eq!(
        paths(&list, "entries"),
        ["tmp:web/.hidden.txt", "tmp:web/a.txt"]
    );
}

#[test]
fn reserved_metadata_is_not_content_even_with_hidden_and_ignored_entries_enabled() {
    let fixture = Fixture::new();
    let root = fixture.root();
    put(&root, "nested/.JECODE-TMP.JSON", "jecode.temporary");
    put(&root, ".jecode-tmp.json-copy", "ordinary");
    for name in ["list", "search"] {
        let option = if name == "list" {
            ("recursive", Value::Bool(true))
        } else {
            ("query", Value::string("jecode.temporary"))
        };
        let result = fixture.call(
            name,
            Value::object([
                ("path", Value::string("tmp:")),
                option,
                ("include_hidden", Value::Bool(true)),
                ("include_ignored", Value::Bool(true)),
            ]),
        );
        assert_eq!(
            result.get("complete"),
            Some(&Value::Bool(true)),
            "{result:?}"
        );
        assert!(result.get("skipped").unwrap().get("other").is_none());
        if name == "list" {
            assert_eq!(
                paths(&result, "entries"),
                ["tmp:.jecode-tmp.json-copy", "tmp:nested"]
            );
        } else {
            assert!(paths(&result, "blocks").is_empty());
            assert_eq!(result.get("files_searched"), Some(&Value::number(1)));
        }
    }
    for path in [
        "tmp:.jecode-tmp.json",
        "tmp:nested/.JECODE-TMP.JSON",
        "tmp:../",
        "tmp:/",
        "tmp:a1:nested/",
    ] {
        assert!(fixture.list(path).get("error").is_some());
        assert!(fixture.search(path, "jecode").get("error").is_some());
    }
    fs::write(root.join(".jecode-tmp.json"), "{}").unwrap();
    assert!(fixture.list("tmp:").get("error").is_some());
    assert!(
        fixture
            .search("tmp:nested/", "jecode")
            .get("error")
            .is_some()
    );
}

#[test]
fn inherited_files_are_searchable_but_inherited_directories_are_never_walked() {
    let parent = Fixture::new();
    let mut child = Fixture::new();
    child.tools.inherit_references(&parent.tools);
    put(&parent.root(), "shared/report.txt", "needle");
    assert!(paths(&child.search("tmp:", "needle"), "blocks").is_empty());
    for path in ["tmp:shared", "tmp:shared/"] {
        assert!(child.list(path).get("error").is_some());
        let result = child.search(path, "needle");
        assert_eq!(result.get("files_searched"), Some(&Value::number(0)));
        assert_eq!(paths(&result, "errors"), [path]);
    }
    let file = "tmp:shared/report.txt";
    assert_eq!(paths(&child.search(file, "needle"), "blocks"), [file]);
}

#[test]
fn a_link_replacing_a_pending_parent_or_queued_directory_is_not_followed() {
    use super::walk::{Source, Walk};
    let outside = Directory::new();
    put(outside.path(), "probe.txt", "outside");
    for breadth_first in [false, true] {
        let fixture = Fixture::new();
        let root = fixture.root();
        put(&root, "child/probe.txt", "inside");
        let token = Cancellation::default();
        let mut walk = Walk::start(
            &root,
            root.clone(),
            Source::Temporary,
            &Value::object([]),
            true,
            &token,
        )
        .unwrap();
        if breadth_first {
            walk = walk.shallower_first();
        }
        assert_eq!(walk.next().unwrap().unwrap().relative, "child");
        fs::rename(root.join("child"), root.join("moved")).unwrap();
        link_directory(outside.path(), &root.join("child"));
        assert!(walk.next().unwrap().is_none());
        assert_eq!(walk.errors_count, 1);
        let path = if breadth_first {
            "tmp:child"
        } else {
            "tmp:child/probe.txt"
        };
        assert_eq!(walk.errors[0].get("path"), Some(&Value::string(path)));
    }
}

#[cfg(unix)]
#[test]
fn special_files_and_names_that_cannot_round_trip_are_not_searched() {
    let fixture = Fixture::new();
    let root = fixture.root();
    // UNIX socket paths are short. WSL mounts of Windows drives may not
    // support sockets at all; still exercise the link and invalid aliases.
    use std::os::fd::AsRawFd;
    let dir = fs::File::open(&root).unwrap();
    let socket = match std::os::unix::net::UnixListener::bind(format!(
        "/proc/self/fd/{}/socket",
        dir.as_raw_fd()
    )) {
        Ok(listener) => Some(listener),
        Err(error) if error.kind() == std::io::ErrorKind::Unsupported => None,
        Err(error) => panic!("Cannot create socket fixture: {error}"),
    };
    std::os::unix::fs::symlink(fixture.tools.root().join("secret.txt"), root.join("link")).unwrap();
    put(fixture.tools.root(), "secret.txt", "needle");
    put(&root, "a1:file", "needle");
    put(&root, r"one\two", "needle");
    let result = fixture.search("tmp:", "needle");
    assert_eq!(result.get("files_searched"), Some(&Value::number(0)));
    assert_eq!(result.get("complete"), Some(&Value::Bool(true)));
    assert_eq!(
        result.get("skipped").unwrap().get("other"),
        Some(&Value::number(2 + usize::from(socket.is_some())))
    );
    assert_eq!(
        result.get("skipped").unwrap().get("links"),
        Some(&Value::number(1))
    );
    let mut expected = vec!["tmp:link"];
    if socket.is_some() {
        expected.push("tmp:socket");
    }
    let listed = fixture.list("tmp:");
    assert_eq!(paths(&listed, "entries"), expected);
    assert_eq!(
        listed.get("skipped").unwrap().get("other"),
        Some(&Value::number(2))
    );
}

#[test]
fn temporary_search_refuses_invalid_paths_and_links_as_read_does() {
    let fixture = Fixture::new();
    let outside = Directory::new();
    let file = outside.path().join("probe.txt");
    fs::write(&file, "needle\n").unwrap();
    let root = fixture.tools.temporary().unwrap().ensure().unwrap();
    link_directory(outside.path(), &root.join("linked"));
    let listed = fixture.call(
        "list",
        Value::object([
            ("path", Value::string("tmp:")),
            ("recursive", Value::Bool(true)),
        ]),
    );
    assert_eq!(paths(&listed, "entries"), ["tmp:linked"]);
    assert!(fixture.list("tmp:linked/").get("error").is_some());
    let result = fixture.search("tmp:", "needle");
    assert_eq!(result.get("files_searched"), Some(&Value::number(0)));
    assert_eq!(
        result.get("skipped").unwrap().get("links"),
        Some(&Value::number(1))
    );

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
    assert_eq!(
        fixture.call("search", arguments).get("outcome"),
        Some(&Value::string("unavailable"))
    );
}

#[test]
fn a_parent_swapped_after_discovery_cannot_redirect_a_search() {
    use super::walk::{Source, Walk};
    let fixture = Fixture::new();
    let root = fixture.root();
    let outside = Directory::new();
    put(outside.path(), "probe.txt", "outside");
    put(&root, "child/probe.txt", "inside");
    let token = Cancellation::default();
    let mut walk = Walk::start(
        &root,
        root.clone(),
        Source::Temporary,
        &Value::object([]),
        true,
        &token,
    )
    .unwrap();
    assert_eq!(walk.next().unwrap().unwrap().relative, "child");
    let file = walk.next().unwrap().unwrap();
    assert_eq!(file.relative, "child/probe.txt");
    fs::rename(root.join("child"), root.join("moved")).unwrap();
    link_directory(outside.path(), &root.join("child"));
    assert!(walk.open_file(&file.absolute).is_err());
    assert!(
        super::pinned::Root::new(&root)
            .unwrap()
            .read_dir(&root.join("child"))
            .is_err()
    );
}
