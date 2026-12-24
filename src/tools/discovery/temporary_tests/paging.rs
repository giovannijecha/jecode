use super::{Fixture, Value, paths, put};

#[test]
fn long_references_page_dense_blocks_without_hiding_hits() {
    let fixture = Fixture::new();
    let line = format!("{}hit{}\n", "a".repeat(200), "b".repeat(790));
    put(&fixture.root(), "sub/file", line.repeat(40));
    // Redundant separators resolve to the same file, but the result keeps
    // the caller's exact reference in both the scope and the block.
    let path = format!("tmp:sub{}file", "/".repeat(19_000));
    let result = fixture.search(&path, "hit");
    assert!(result.encode().len() <= crate::tools::OUTPUT_LIMIT);
    let hits = crate::test_support::search_hits(&result);
    assert!(!hits.is_empty());
    assert!(
        hits.iter()
            .all(|hit| hit.get("text").unwrap().as_str().unwrap().contains("hit"))
    );
    assert_eq!(
        result.get("next_offset"),
        Some(&Value::number(hits.len() + 1))
    );
    assert_eq!(paths(&result, "blocks"), [path.as_str()]);
}

#[test]
fn long_references_that_cannot_fit_even_one_hit_report_a_bounded_error() {
    let fixture = Fixture::new();
    put(&fixture.root(), "sub/file", "hit");
    let path = format!("tmp:sub{}file", "/".repeat(33_000));
    let result = fixture.search(&path, "hit");
    assert!(result.encode().len() <= crate::tools::OUTPUT_LIMIT);
    assert!(result.get("error").is_some());
}
