use crate::{json::Value, tools::schema::routine};

pub(crate) fn definitions() -> Vec<Value> {
    let common = || {
        std::collections::BTreeMap::from([
            ("path".into(), text()),
            ("pattern".into(), text()),
            ("include_hidden".into(), boolean()),
            ("include_ignored".into(), boolean()),
            ("offset".into(), integer(1, None)),
        ])
    };
    let mut list = common();
    list.insert(
        "exclude".into(),
        Value::object([("type", Value::string("array")), ("items", text())]),
    );
    list.insert("recursive".into(), boolean());
    list.insert("limit".into(), integer(1, None));
    let mut search = common();
    search.insert("query".into(), text());
    search.insert("case_sensitive".into(), boolean());
    search.insert("context".into(), integer(0, Some(10)));
    search.insert("limit".into(), integer(1, None));
    vec![
        routine(
            "list",
            concat!(
                "List a directory (default '.') or own tmp: root/subdirectory. Set recursive:true for breadth-first traversal (default false). Returns workspace-relative, absolute outside (Full) or tmp: paths, type, depth from 1 and file size. ",
                "Set include_hidden and include_ignored separately (both default false); Git metadata needs include_ignored. Outside tmp: use local .gitignore and info/exclude, not global excludes. Explicit paths bypass their own exclusions. List links without following. ",
                "pattern selects entries; exclude prunes before traversal (/ suffix: directories). Globs: * ? ** [classes]; basename unless containing /, then relative to workspace or tmp: root. Windows folds ASCII case. ",
                "offset 1, limit 200 (max 2000). For list/search: 64 KiB/page; follow next_offset with other arguments unchanged. Restart after changes. complete:false means more pages or errors; check skipped before inferring absence.",
            ),
            Value::Object(list),
            &[],
        ),
        routine(
            "search",
            concat!(
                "Find literal single-line query in UTF-8 (no regex). Recurse from path (default '.', or own tmp: directory) or name a file. case_sensitive defaults true; false folds ASCII. context defaults 2 (0-10). ",
                "blocks contain path and contiguous lines (1-based line, text). Only this page's hits carry byte_offset of the first match. Paging counts hits, not blocks. text_truncated:true flags shortened text; clipped:true flags oversized blocks. Recover with read(path,byte_offset) or read(path,offset) for context. ",
                "Use list path, glob, filter and paging rules; offset 1, limit 100 (max 1000). Check errors, skipped and next_offset before concluding absence. Skip implicit links and non-text. Read failures or invalid tails report errors without losing prior hits. ",
                "Single tmp: files, absolute session temporary files and output: streams use read access and keep the given path; no pattern, hidden/ignore flags have no effect.",
            ),
            Value::Object(search),
            &["query"],
        ),
    ]
}

fn text() -> Value {
    Value::object([("type", Value::string("string"))])
}

fn boolean() -> Value {
    Value::object([("type", Value::string("boolean"))])
}

fn integer(minimum: usize, maximum: Option<usize>) -> Value {
    let mut fields = std::collections::BTreeMap::from([
        ("type".into(), Value::string("integer")),
        ("minimum".into(), Value::number(minimum)),
    ]);
    if let Some(maximum) = maximum {
        fields.insert("maximum".into(), Value::number(maximum));
    }
    Value::Object(fields)
}
