use super::*;
use crate::test_support::Directory;

#[test]
fn short_selection_reports_omissions_and_preserves_saved_files_and_crawl_links() {
    let home = Directory::new();
    let project = Directory::new();
    let area = Area::new(
        home.path(),
        home.path().join("a/b/c"),
        project.path().to_path_buf(),
        "123-1-0",
    )
    .unwrap();
    let alias = "web/fetches/guide.body";
    let (_, path) = area.file(alias, true).unwrap();
    let source = "<nav><a href='/menu'>Menu</a></nav><main>Guide <a href='/next'>Next</a></main>";
    fs::write(&path, source).unwrap();
    let url = Url::parse("https://example.org/").unwrap();
    let response = Response {
        final_url: url.clone(),
        status: 200,
        mime: Some("text/html".into()),
        bytes: source.len() as u64,
        alias: alias.into(),
        path,
    };
    let description = describe_page(
        &area,
        &url,
        &response,
        Extraction::Fetch,
        &Cancellation::default(),
        &Redactor::empty(),
    )
    .unwrap();
    let result = description.value;
    assert_eq!(
        result.get("preview").and_then(Value::as_str),
        Some("Guide Next")
    );
    assert_eq!(
        result.get("preview_source").and_then(Value::as_str),
        Some("main")
    );
    assert_eq!(result.get("preview_truncated"), Some(&Value::Bool(true)));
    assert_eq!(
        result.get("extraction_truncated"),
        Some(&Value::Bool(false))
    );
    assert_eq!(
        description.links,
        ["https://example.org/next", "https://example.org/menu"]
    );
    let saved = |field| {
        let alias = result
            .get(field)
            .and_then(Value::as_str)
            .unwrap()
            .strip_prefix("tmp:")
            .unwrap();
        fs::read_to_string(area.file(alias, false).unwrap().1).unwrap()
    };
    assert_eq!(saved("path"), source);
    assert_eq!(saved("text_path"), "Menu\nGuide Next");
    assert_eq!(
        crate::json::parse(&saved("links_path")).unwrap(),
        Value::Array(description.links.iter().map(Value::string).collect())
    );
}
