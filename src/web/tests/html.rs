use super::*;

#[test]
fn extracts_links_title_and_structure() {
    let base = Url::parse("http://example.com/a/page").unwrap();
    let document = extract(
        "<title>A &amp; B</title><script>hidden</script><h2>Heading</h2><p>Hello <a href='../b?x=1&amp;y=2'>there</a></p><pre>x\ny</pre><table><tr><td>one</td><td>two</td></tr></table>",
        &base,
        true,
        false,
    );
    assert_eq!(document.title.as_deref(), Some("A & B"));
    assert_eq!(document.links, ["http://example.com/b?x=1&y=2"]);
    assert!(document.text.contains("## Heading"));
    assert!(document.text.contains("```"));
    assert!(document.text.contains("one | two"));
    assert!(!document.text.contains("hidden"));
}

fn page(source: &str) -> Document {
    extract(
        source,
        &Url::parse("https://example.org/docs/start").unwrap(),
        true,
        false,
    )
}

#[test]
fn long_menu_does_not_hide_main_or_claim_its_links() {
    let menu = "<a href='/menu'>Navigation</a> ".repeat(900);
    let doc = page(&format!(
        "<title>Guide</title><nav>{menu}<a href='shared#top'>Earlier</a></nav>\
        <main><h1>Install</h1><a href='next'>Next</a> <a href='./shared'>Shared</a> \
        <a href='next#again'>Again</a></main><footer><a href='/end'>End</a></footer>"
    ));
    assert_eq!(doc.title.as_deref(), Some("Guide"));
    assert!(doc.text.find("# Install").unwrap() > 6000);
    assert!(doc.text.ends_with("End"));
    assert_eq!(doc.preview_source(), "main");
    assert_eq!(doc.preview(), "# Install\nNext Shared Again");
    assert_eq!(
        doc.links,
        [
            "https://example.org/docs/next",
            "https://example.org/docs/shared",
            "https://example.org/menu",
            "https://example.org/end"
        ]
    );
}

#[test]
fn skips_comments_and_raw_text_until_the_actual_end_tag() {
    let doc = page(
        r#"<title>A &amp; B</title><!-- > <main>Fake</main><base href='/bad/'> -->
        <ScRiPt>if (a < b) s = "</scripted><a href='no'>no</a>"; if (i < j) f()</SCRIPT >After script
        <style>.x::after { content: '<'; }</STYLE>after style
        <main>Before<!-- > <a href='not-this'> --> <a href='ok'>after</a></main>"#,
    );
    assert_eq!(doc.title.as_deref(), Some("A & B"));
    assert_eq!(doc.text, "After script after style\nBefore after");
    assert_eq!(doc.preview(), "Before after");
    assert_eq!(doc.links, ["https://example.org/docs/ok"]);
}

#[test]
fn first_resolvable_base_applies_to_the_whole_page() {
    let doc = page(
        "<a href='before'>First</a><base target='_blank'><base href='mailto:x'>\
        <base HREF='../a&amp;b/'><base href='https://other.invalid/'>\
        <a href='after'>Second</a><a href='/absolute'>Third</a>",
    );
    assert_eq!(
        doc.links,
        [
            "https://example.org/a&b/before",
            "https://example.org/a&b/after",
            "https://example.org/absolute"
        ]
    );
    let doc = page("<base href='//other.example/path/'><a href='x'>Cross origin</a>");
    assert_eq!(doc.links, ["https://other.example/path/x"]);
}

#[test]
fn role_main_tracks_nested_same_name_tags_and_preformatted_code() {
    let doc = page(
        "Résumé<div ROLE=' Main '><div>Example</div><pre><code>  if x < 3 {\n    a &amp; b\n  }</code></pre></div>End",
    );
    assert_eq!(doc.preview_source(), "main");
    assert_eq!(
        doc.preview(),
        "Example\n```\n  if x < 3 {\n    a & b\n  }\n```"
    );
    assert_eq!(doc.text, format!("Résumé\n{}\nEnd", doc.preview()));
}

#[test]
fn article_is_secondary_to_the_complete_main_index() {
    let doc =
        page("<nav>Index</nav><article><h2>Guide</h2>Introduction</article><footer>End</footer>");
    assert_eq!(doc.preview_source(), "article");
    assert_eq!(doc.preview(), "## Guide\nIntroduction");
    let doc = page(
        "<aside><article>Card</article></aside><main><article>One</article><article>Two</article></main>",
    );
    assert_eq!(doc.preview_source(), "main");
    assert_eq!(doc.preview(), "One\nTwo");
}

#[test]
fn ambiguous_empty_and_incomplete_landmarks_keep_full_text_and_source_order() {
    for body in [
        "<main>First</main><section role=main>Other</section>",
        "<main>Outer<main>Inner</main></main>",
        "<article>One</article><article>Two</article>",
        "<article>Card</article><p>More important content</p>",
        "<article><a href='card'>Card</a></article>",
        "<main>  <br></main>",
        "<main hidden>Hidden</main>",
        "<div aria-hidden='true'><article>Hidden card</article></div>",
        "<main>Partial",
        "<main><div>Broken</main></div>",
        "<main>Complete</main><!-- cut",
        "<main>Complete</main><style>cut",
        "<main>Complete</main><div role='ma",
        "<main>Complete</main><section>",
        "<nav><article>Menu</article></nav>",
    ] {
        let doc = page(&format!("<a href='/first'>First</a>{body}"));
        assert_eq!(doc.preview_source(), "full", "{body}");
        assert_eq!(doc.preview(), doc.text, "{body}");
        assert_eq!(doc.links[0], "https://example.org/first", "{body}");
    }
}

#[test]
fn extraction_cap_disables_even_closed_landmarks() {
    let doc = extract(
        "<a href='/first'>Menu</a><main>Guide <a href='/second'>Next</a></main>",
        &Url::parse("https://example.org/").unwrap(),
        false,
        false,
    );
    assert_eq!(doc.preview(), doc.text);
    assert_eq!(
        doc.links,
        ["https://example.org/first", "https://example.org/second"]
    );
}

#[test]
fn a_main_link_index_promotes_links_even_without_prose() {
    let doc = page(
        "<nav><a href='/old'>Menu</a></nav><main><a href='/new'>New</a><a href='/old'>Old</a></main>",
    );
    assert_eq!(
        doc.links,
        ["https://example.org/new", "https://example.org/old"]
    );
}

#[test]
fn self_closing_svg_styles_and_literal_tags_do_not_change_page_links() {
    let doc = page(
        "<title>Use <base href='/bad/'> &amp; tags</title><textarea><base href='/other/'><a href='bad'>Example</a></textarea><svg><style/><script/></svg><main>Guide <a href='next'>Next</a></main>",
    );
    assert_eq!(doc.title.as_deref(), Some("Use <base href='/bad/'> & tags"));
    assert!(doc.text.contains("<base href='/other/'>"));
    assert_eq!(doc.preview(), "Guide Next");
    assert_eq!(doc.links, ["https://example.org/docs/next"]);
}

#[test]
fn nested_navigation_stays_in_saved_text_but_not_ahead_of_content() {
    let menu = "<a href='/menu'>Navigation</a> ".repeat(900);
    let doc = page(&format!(
        "<main><nav>{menu}</nav><h1>Guide</h1><a href='next'>Next</a><aside>Related</aside>End</main>"
    ));
    assert!(doc.text.find("# Guide").unwrap() > 6000);
    assert!(doc.text.contains("Related"));
    assert_eq!(
        doc.links,
        ["https://example.org/docs/next", "https://example.org/menu"]
    );
    assert_eq!(doc.preview(), "# Guide\nNext\nEnd");
}

#[test]
fn inert_templates_do_not_define_page_landmarks_or_urls() {
    let doc = page(
        "<template><template><base href='/bad/'></template><main><a href='sample'>Demo</a></main></template><main><a href='next'>Next</a></main>",
    );
    assert_eq!(doc.links, ["https://example.org/docs/next"]);
    assert_eq!(doc.preview_source(), "main");
    assert_eq!(doc.preview(), "Next");
}

#[test]
fn xhtml_empty_elements_do_not_consume_the_following_markup() {
    let doc = extract(
        "<title/><script/><textarea/><main><a href='next'>Next</a></main>",
        &Url::parse("https://example.org/").unwrap(),
        true,
        true,
    );
    assert_eq!(doc.preview_source(), "main");
    assert_eq!(doc.preview(), "Next");
    assert_eq!(doc.links, ["https://example.org/next"]);
}

#[test]
fn a_long_base_cannot_expand_links_without_limit() {
    let base = "x".repeat(64 * 1024);
    let doc = page(&format!(
        "<base href='/{base}/'><main>Guide</main>{}",
        "<a href='a'>A</a>".repeat(300)
    ));
    assert!(doc.links_truncated);
    assert_eq!(doc.links.len(), 1);
    assert_eq!(doc.preview(), "Guide");
    assert!(doc.text.ends_with(&"A".repeat(300)));
}

#[test]
fn hidden_alternatives_do_not_disqualify_a_visible_main() {
    let doc = page("<main hidden>Old</main><main>Current</main>");
    assert_eq!(doc.preview_source(), "main");
    assert_eq!(doc.preview(), "Current");
    assert!(doc.text.contains("Old"));
}

#[test]
fn uppercase_hex_character_references_are_decoded() {
    let doc = page("<title>It&#X27;s</title><main><a href='a&#X2F;b'>It&#X27;s ok</a></main>");
    assert_eq!(doc.title.as_deref(), Some("It's"));
    assert_eq!(doc.preview(), "It's ok");
    assert_eq!(doc.links, ["https://example.org/docs/a/b"]);
}
