use super::*;
use crate::test_support::{Directory, search_hits};
use std::fs;

fn page(project: &Directory, context: usize, offset: usize, limit: usize) -> Value {
    let result = execute(
        &fs::canonicalize(project.path()).unwrap(),
        "search",
        &Value::object([
            ("query", Value::string("hit")),
            ("context", Value::number(context)),
            ("offset", Value::number(offset)),
            ("limit", Value::number(limit)),
        ]),
        &Cancellation::default(),
    )
    .unwrap();
    assert!(result.encode().len() <= crate::tools::OUTPUT_LIMIT);
    assert!(result.get("matches").is_none());
    result
}

fn blocks(result: &Value) -> &[Value] {
    result.get("blocks").unwrap().as_array().unwrap()
}

fn lines(block: &Value) -> &[Value] {
    block.get("lines").unwrap().as_array().unwrap()
}

#[test]
fn page_windows_cover_exactly_the_requested_hits_and_their_neighbors() {
    let project = Directory::new();
    let source =
        "hit twice hit\r\nαhit\r\nbridge\r\nhit\r\n5\r\n6\r\n7\r\n8\r\n9\r\n10\r\n11\r\n🙂hit";
    fs::write(project.path().join("file"), source).unwrap();
    let original: Vec<_> = source.lines().collect();
    let hits = [1usize, 2, 4, 12];
    for context in [0, 1, 2, 10] {
        for limit in 1..=5 {
            for skip in 0..=hits.len() {
                let result = page(&project, context, skip + 1, limit);
                let expected = &hits[skip..(skip + limit).min(hits.len())];
                assert_eq!(search_hits(&result).len(), expected.len());
                let more = skip + limit < hits.len();
                assert_eq!(result.get("complete"), Some(&Value::Bool(!more)));
                assert_eq!(
                    result.get("next_offset").unwrap().as_usize(),
                    more.then_some(skip + limit + 1)
                );
                let mut actual = Vec::new();
                for block in blocks(&result) {
                    assert_eq!(block.get("path").and_then(Value::as_str), Some("file"));
                    let mut previous = None;
                    for entry in lines(block) {
                        let number = entry.get("line").unwrap().as_usize().unwrap();
                        if let Some(last) = previous {
                            assert_eq!(number, last + 1);
                        }
                        previous = Some(number);
                        actual.push(number);
                        assert_eq!(
                            entry.get("text").unwrap().as_str(),
                            Some(original[number - 1])
                        );
                        assert!(entry.get("text_truncated").is_none());
                        let offset = entry.get("byte_offset").and_then(Value::as_usize);
                        assert_eq!(offset.is_some(), expected.contains(&number));
                        if let Some(offset) = offset {
                            let start: usize = original[..number - 1]
                                .iter()
                                .map(|line| line.len() + 2)
                                .sum();
                            assert_eq!(offset, start + original[number - 1].find("hit").unwrap());
                            assert!(source[offset..].starts_with("hit"));
                        }
                    }
                }
                let union: Vec<_> = (1..=original.len())
                    .filter(|n| expected.iter().any(|at| at.abs_diff(*n) <= context))
                    .collect();
                assert_eq!(actual, union, "context={context} skip={skip} limit={limit}");
            }
        }
    }
}

#[test]
fn gaps_and_file_boundaries_split_blocks_even_at_the_same_line_numbers() {
    let project = Directory::new();
    for file in ["a", "b"] {
        fs::write(project.path().join(file), "hit\nhit\n3\n4\n5\nhit\n").unwrap();
    }
    let result = page(&project, 1, 1, 10);
    assert_eq!(search_hits(&result).len(), 6);
    assert_eq!(super::tests::paths(&result, "blocks"), ["a", "a", "b", "b"]);
    assert_eq!(
        blocks(&result)
            .iter()
            .map(|b| lines(b).len())
            .collect::<Vec<_>>(),
        [3, 2, 3, 2]
    );
}

#[test]
fn an_encoded_page_boundary_never_promotes_a_hit_from_the_next_page() {
    let project = Directory::new();
    let line = format!("{}hit{}\n", "界".repeat(150), "z".repeat(800));
    fs::write(project.path().join("long"), line.repeat(150)).unwrap();
    let mut offset = 1;
    let mut pages = 0;
    loop {
        let result = page(&project, 2, offset, 1000);
        assert_eq!(blocks(&result).len(), 1);
        let hits = search_hits(&result);
        assert!(!hits.is_empty());
        for entry in hits {
            assert_eq!(entry.get("line").unwrap().as_usize(), Some(offset));
            assert_eq!(
                entry.get("byte_offset").unwrap().as_usize(),
                Some((offset - 1) * line.len() + 450)
            );
            assert_eq!(entry.get("text_truncated"), Some(&Value::Bool(true)));
            assert!(entry.get("text").unwrap().as_str().unwrap().contains("hit"));
            offset += 1;
        }
        pages += 1;
        let Some(next) = result.get("next_offset").unwrap().as_usize() else {
            break;
        };
        assert_eq!(next, offset);
        assert!(
            lines(&blocks(&result)[0])
                .last()
                .unwrap()
                .get("byte_offset")
                .is_none()
        );
    }
    assert!(pages > 1);
    assert_eq!(offset, 151);
}

#[test]
fn clipped_context_can_be_promoted_without_losing_the_match_or_ending_the_page() {
    let project = Directory::new();
    let noise = "\u{1}".repeat(1000);
    let prefix = format!("{noise}\n").repeat(10);
    let hit = format!("{noise}hit\n");
    let source = format!("{prefix}{hit}{hit}{prefix}");
    fs::write(project.path().join("a"), &source).unwrap();
    fs::write(project.path().join("b"), "hit").unwrap();

    let first = page(&project, 10, 1, 1);
    let clipped = &blocks(&first)[0];
    assert_eq!(clipped.get("clipped"), Some(&Value::Bool(true)));
    let context = &lines(clipped)[11];
    assert!(context.get("byte_offset").is_none());
    let preview = context.get("text").unwrap().as_str().unwrap();
    assert_eq!(context.get("text_truncated"), Some(&Value::Bool(true)));
    assert!(!preview.is_empty() && !preview.contains("hit"));
    assert!(
        hit.starts_with(preview),
        "clipping must keep literal source text"
    );
    assert_eq!(first.get("next_offset"), Some(&Value::number(2)));

    let result = page(&project, 10, 1, 10);
    let hits = search_hits(&result);
    assert_eq!(hits.len(), 3);
    assert_eq!(lines(&blocks(&result)[0]).len(), 22);
    assert_eq!(blocks(&result).len(), 2);
    assert_eq!(result.get("complete"), Some(&Value::Bool(true)));
    for entry in &hits[..2] {
        let offset = entry.get("byte_offset").unwrap().as_usize().unwrap();
        assert!(source[offset..].starts_with("hit"));
        assert!(entry.get("text").unwrap().as_str().unwrap().contains("hit"));
    }
}
