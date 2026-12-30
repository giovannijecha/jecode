use crate::{
    json::Value,
    tools::schema::{boolean, integer, string, strings, tool},
};

pub(crate) fn definitions() -> Vec<Value> {
    let common = || {
        std::collections::BTreeMap::from([
            ("path".into(), string()),
            ("pattern".into(), string()),
            ("exclude".into(), strings()),
            ("include_hidden".into(), boolean()),
            ("include_ignored".into(), boolean()),
            ("offset".into(), integer(1, None)),
        ])
    };
    let mut list = common();
    list.insert("recursive".into(), boolean());
    list.insert("limit".into(), integer(1, None));
    let mut search = common();
    search.insert("query".into(), string());
    search.insert("case_sensitive".into(), boolean());
    search.insert("context".into(), integer(0, Some(10)));
    search.insert("limit".into(), integer(1, None));
    vec![
        tool(
            "list",
            concat!(
                "List a directory (default '.') or own tmp: directory. recursive:true walks breadth-first (default false). Returns workspace-relative, absolute outside (Full) or tmp: paths, type, depth (default 1) and file size. ",
                "Set include_hidden and include_ignored separately (both default false); Git metadata needs include_ignored. Outside tmp: use local .gitignore and info/exclude, not global excludes. Explicit paths bypass their own exclusions. List links without following. ",
                "pattern selects entries; exclude prunes before traversal (/ suffix: directories). Globs: * ? ** [classes], no brace expansion; basename unless containing /, then relative to workspace or tmp: root. Windows folds ASCII case. ",
                "offset 1, limit 200 (max 2000). List/search: 64 KiB/page; follow next_offset, keeping other args. Restart after changes. complete:false means more pages or errors. Check skipped (nonzero counts) before inferring absence.",
            ),
            Value::Object(list),
            &[],
        ),
        tool(
            "search",
            concat!(
                "Find a single-line literal query in UTF-8 text (not a regex). Recurse from path (default '.', or own tmp: directory) or name a file. case_sensitive defaults true; false folds ASCII. context defaults 0 (0-10). ",
                "blocks contain path and contiguous lines (1-based line, text). Hit lines carry match_byte_offset (0-based within the line). Lines over 1 KiB return a centered 1 KiB window with byte_offset (window start within the line) and text_truncated:true. Recover omitted text with read(path, offset=line, byte_offset=...). ",
                "Use list path, glob, exclude, filter and paging rules; offset 1, limit 100 (max 1000). Check errors_count, skipped and next_offset before concluding absence. Skip implicit links and non-text. ",
                "Single tmp: files, absolute session temporary files and output: streams use read access and keep the given path; no pattern, hidden/ignore flags have no effect.",
            ),
            Value::Object(search),
            &["query"],
        ),
    ]
}
