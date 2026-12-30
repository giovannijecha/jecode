use super::{
    area,
    http::{Reply, site},
    run,
};
use crate::{cancel::Cancellation, json::Value, mode::Mode, tools::Tools, web::execute};

#[test]
fn prefix_filters_links_and_redirects_before_request_and_survives_resume() {
    let server = site(|req| match req.path.as_str() {
        "/docs" => Reply::page(
            "<a href='/docs-v2'>sibling</a><a href='/blog?path=/docs/'>blog</a>
        <a href='/docs/../other'>up</a><a href='/docs/%2E%2e/off'>escaped</a>
        <a href='/docs/%2fother'>slash</a><a href='/docs/topic?a=1#one'>topic</a>
        <a href='/docs/topic?a=1#two'>again</a><a href='/docs/exit'>redirect</a>",
        ),
        "/docs/exit" => Reply::redirect(302, "/other"),
        _ => Reply::page("<a href='/docs/two'>next</a><a href='/other'>outside</a>"),
    });
    let (_home, _project, area) = area();
    let first = run(
        &area,
        vec![
            ("action", Value::string("crawl")),
            (
                "urls",
                Value::Array(vec![Value::string(format!("{}/docs", server.endpoint))]),
            ),
            ("max_pages", Value::number(1)),
            ("max_depth", Value::number(2)),
            ("path_prefix", Value::string("/docs/")),
        ],
    );
    assert_eq!(first.get("queued"), Some(&Value::number(2)));
    let id = first.get("crawl_id").unwrap();
    for (key, value) in [
        ("path_prefix", Value::string("/")),
        ("same_origin", Value::Bool(false)),
        ("max_depth", Value::number(8)),
    ] {
        let changed = Value::object([
            ("action", Value::string("crawl")),
            ("crawl_id", id.clone()),
            (key, value),
        ]);
        assert!(execute(&area, &changed, &Cancellation::default()).is_err());
    }
    let resumed = run(
        &area,
        vec![("action", Value::string("crawl")), ("crawl_id", id.clone())],
    );
    assert_eq!(resumed.get("pages_path"), first.get("pages_path"));
    assert_eq!(resumed.get("complete"), Some(&Value::Bool(true)));
    let pages = resumed.get("pages").unwrap().as_array().unwrap();
    assert_eq!(pages.len(), 3);
    assert!(
        pages[1]
            .get("error")
            .unwrap()
            .as_str()
            .unwrap()
            .contains("path_prefix")
    );
    let paths = server
        .finish()
        .into_iter()
        .map(|r| r.path)
        .collect::<Vec<_>>();
    assert_eq!(
        paths,
        ["/docs", "/docs/topic?a=1", "/docs/exit", "/docs/two"]
    );
}

#[test]
fn invalid_scope_or_outside_seed_never_starts_a_request() {
    let server = site(|_| Reply::page("not expected"));
    let (_home, _project, area) = area();
    for path in [
        "docs",
        "",
        "//host",
        "/d?x=1",
        "/d#f",
        "/docs/../",
        "/%2e.",
        "/bad\\path",
        "/other",
        "/docs//",
    ] {
        let args = Value::object([
            ("action", Value::string("crawl")),
            (
                "urls",
                Value::Array(vec![Value::string(format!("{}/docs/", server.endpoint))]),
            ),
            ("path_prefix", Value::string(path)),
        ]);
        assert!(
            execute(&area, &args, &Cancellation::default())
                .unwrap_err()
                .contains("path_prefix")
        );
    }
    assert!(server.finish().is_empty());
}

#[test]
fn inspect_searches_the_whole_crawl_offline_without_inline_snippets() {
    let server = site(|req| {
        if req.path == "/docs/" {
            let links = (1..20)
                .map(|i| format!("<a href='/docs/{i}'>page {i}</a>"))
                .collect::<String>();
            Reply::page(format!("<title>Index</title><main>{links}</main>"))
        } else {
            let answer = if req.path == "/docs/19" {
                "refresh_token"
            } else {
                "unrelated"
            };
            Reply::page(format!(
                "<title>Reference</title><main><p>{}</p><p>{answer}</p></main>",
                "intro ".repeat(45)
            ))
        }
    });
    let (_home, project, area) = area();
    let mut tools = Tools::new(project.path()).unwrap();
    tools.configure_temporary(area);
    let call = |name: &str, args: Value| {
        tools
            .execute_in(
                Mode::Inspect,
                name,
                &args.encode(),
                &Cancellation::default(),
            )
            .result
    };
    let result = call(
        "web",
        Value::object([
            ("action", Value::string("crawl")),
            (
                "urls",
                Value::Array(vec![Value::string(format!("{}/docs/", server.endpoint))]),
            ),
            ("path_prefix", Value::string("/docs")),
        ]),
    );
    assert_eq!(
        result.get("pages_total"),
        Some(&Value::number(20)),
        "{result:?}"
    );
    assert_eq!(server.finish().len(), 20);
    assert!(!result.encode().contains("refresh_token"));
    let dir = result.get("pages_path").unwrap();
    let listed = call(
        "list",
        Value::object([("path", dir.clone()), ("pattern", Value::string("*.txt"))]),
    );
    assert_eq!(listed.get("entries").unwrap().as_array().unwrap().len(), 20);
    let found = call(
        "search",
        Value::object([
            ("path", dir.clone()),
            ("pattern", Value::string("*.txt")),
            ("query", Value::string("refresh_token")),
            ("context", Value::number(0)),
        ]),
    );
    assert_eq!(
        found.get("files_searched"),
        Some(&Value::number(20)),
        "{found:?}"
    );
    let hits = found.get("blocks").unwrap().as_array().unwrap();
    assert_eq!(hits.len(), 1);
    let hit = crate::test_support::search_hits(&found)[0];
    let path = hits[0].get("path").unwrap();
    assert_eq!(
        Some(path),
        result.get("pages").unwrap().as_array().unwrap()[19].get("text_path")
    );
    let line = hit.get("line").unwrap();
    let read = call(
        "read",
        Value::object([
            ("path", path.clone()),
            ("offset", line.clone()),
            ("byte_offset", hit.get("match_byte_offset").unwrap().clone()),
        ]),
    );
    assert!(
        read.get("content")
            .unwrap()
            .as_str()
            .unwrap()
            .starts_with(&format!("{}: refresh_token", line.as_usize().unwrap()))
    );
}

#[test]
fn replay_skips_queued_redirect_targets_between_checkpoints() {
    let server = site(|req| match req.path.as_str() {
        "/docs/" => {
            Reply::page("<a href='alias'>alias</a><a href='topic'>topic</a><a href='end'>end</a>")
        }
        "/docs/alias" => Reply::redirect(302, "/docs/topic"),
        _ => Reply::page("ok"),
    });
    let (_home, _project, area) = area();
    let first = run(
        &area,
        vec![
            ("action", Value::string("crawl")),
            (
                "urls",
                Value::Array(vec![Value::string(format!("{}/docs/", server.endpoint))]),
            ),
            ("path_prefix", Value::string("/docs")),
        ],
    );
    let id = first.get("crawl_id").unwrap().as_str().unwrap();
    let newest = area
        .file(&format!("web/crawls/{id}/state-0.json"), false)
        .unwrap()
        .1;
    std::fs::remove_file(newest).unwrap();
    let replayed = run(
        &area,
        vec![
            ("action", Value::string("crawl")),
            ("crawl_id", Value::string(id)),
        ],
    );
    assert_eq!(replayed.get("pages_total"), Some(&Value::number(3)));
    assert_eq!(replayed.get("pages_in_call"), Some(&Value::number(0)));
    assert_eq!(replayed.get("complete"), Some(&Value::Bool(true)));
    assert_eq!(server.finish().len(), 4);
}

#[test]
fn default_scope_blocks_a_cross_origin_redirect_even_inside_the_prefix() {
    let foreign = site(|_| Reply::page("not expected"));
    let target = format!("{}/docs/end", foreign.endpoint);
    let seed = site(move |_| Reply::redirect(302, &target));
    let (_home, _project, area) = area();
    let result = run(
        &area,
        vec![
            ("action", Value::string("crawl")),
            (
                "urls",
                Value::Array(vec![Value::string(format!("{}/docs", seed.endpoint))]),
            ),
            ("path_prefix", Value::string("/docs")),
        ],
    );
    assert_eq!(seed.finish().len(), 1);
    assert!(foreign.finish().is_empty());
    assert!(
        result.get("pages").unwrap().as_array().unwrap()[0]
            .get("error")
            .unwrap()
            .as_str()
            .unwrap()
            .contains("same_origin")
    );
}

#[test]
fn queued_excludes_redirect_targets_even_behind_unvisited_entries() {
    let server = site(|req| match req.path.as_str() {
        "/alias" => Reply::redirect(302, "/topic"),
        _ => Reply::page("ok"),
    });
    let (_home, _project, area) = area();
    let urls = ["alias", "other", "topic"]
        .map(|path| Value::string(format!("{}/{path}", server.endpoint)));
    let first = run(
        &area,
        vec![
            ("action", Value::string("crawl")),
            ("urls", Value::Array(urls.into())),
            ("max_pages", Value::number(1)),
        ],
    );
    assert_eq!(first.get("queued"), Some(&Value::number(1)));
    let last = run(
        &area,
        vec![
            ("action", Value::string("crawl")),
            ("crawl_id", first.get("crawl_id").unwrap().clone()),
        ],
    );
    assert_eq!(last.get("pages_in_call"), Some(&Value::number(1)));
    assert_eq!(last.get("complete"), Some(&Value::Bool(true)));
    assert_eq!(server.finish().len(), 3);
}

#[test]
fn replay_publishes_staged_text_and_preserves_a_long_title_in_the_manifest() {
    let title = "語".repeat(200);
    let body = format!("<title>{title}</title><main>Guide</main>");
    let server = site(move |_| Reply::page(&body));
    let (_home, _project, area) = area();
    let first = run(
        &area,
        vec![
            ("action", Value::string("crawl")),
            ("urls", Value::Array(vec![Value::string(&server.endpoint)])),
        ],
    );
    assert_eq!(server.finish().len(), 1);
    let id = first.get("crawl_id").unwrap().as_str().unwrap();
    let page = &first.get("pages").unwrap().as_array().unwrap()[0];
    assert_eq!(page.get("title_truncated"), Some(&Value::Bool(true)));
    assert_eq!(page.get("title"), Some(&Value::string("語".repeat(85))));
    let path = |value: &Value| {
        area.file(value.as_str().unwrap().strip_prefix("tmp:").unwrap(), false)
            .unwrap()
            .1
    };
    let manifest = std::fs::read_to_string(path(first.get("manifest_path").unwrap())).unwrap();
    assert!(manifest.contains(&title));
    // Simulate process loss after append but before publishing and checkpointing.
    let text = path(page.get("text_path").unwrap());
    let staged = text.with_extension("txt.pending");
    std::fs::rename(&text, &staged).unwrap();
    std::fs::remove_file(
        area.file(&format!("web/crawls/{id}/state-0.json"), false)
            .unwrap()
            .1,
    )
    .unwrap();
    let replayed = run(
        &area,
        vec![
            ("action", Value::string("crawl")),
            ("crawl_id", Value::string(id)),
        ],
    );
    assert_eq!(replayed.get("pages_in_call"), Some(&Value::number(0)));
    assert_eq!(std::fs::read_to_string(text).unwrap(), "Guide");
    assert!(!staged.exists());
}

#[test]
fn crawl_distinguishes_partial_extractions_from_short_previews() {
    let server = site(|request| {
        if request.path == "/large" {
            Reply::page(format!(
                "{}outside extraction",
                " ".repeat(crate::web::EXTRACT_BYTES)
            ))
        } else {
            Reply::page("x".repeat(crate::web::PREVIEW_BYTES + 1))
        }
    });
    let (_home, _project, area) = area();
    let result = run(
        &area,
        vec![
            ("action", Value::string("crawl")),
            (
                "urls",
                Value::Array(
                    ["/large", "/short"]
                        .map(|path| Value::string(format!("{}{path}", server.endpoint)))
                        .into(),
                ),
            ),
        ],
    );
    assert_eq!(server.finish().len(), 2);
    let pages = result.get("pages").unwrap().as_array().unwrap();
    assert_eq!(
        pages[0].get("extraction_truncated"),
        Some(&Value::Bool(true))
    );
    assert!(pages[0].get("links_truncated").is_none());
    assert!(pages[1].get("extraction_truncated").is_none());
    let saved = |field| {
        let alias = pages[0]
            .get(field)
            .unwrap()
            .as_str()
            .unwrap()
            .strip_prefix("tmp:")
            .unwrap();
        std::fs::read_to_string(area.file(alias, false).unwrap().1).unwrap()
    };
    assert!(!saved("text_path").contains("outside extraction"));
    assert!(saved("path").ends_with("outside extraction"));
}
