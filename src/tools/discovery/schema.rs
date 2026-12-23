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
            "List a project directory: path defaults '.', recursive defaults false (true returns shallower entries first). Entries have workspace-relative path (absolute outside the project in Full), type, depth (children start at 1) and file size. Hidden and Git-ignored entries default off; include_hidden/include_ignored opt in separately. Explicit path bypasses its own exclusion; links are listed without traversal. pattern selects results by glob. Use exclude, an array of globs, to omit matching entries before traversal, including generated folders such as node_modules; a trailing / limits an exclusion to directories. Globs support *, ?, ** and [classes]; no slash matches a basename, otherwise a workspace-relative path. Matching folds ASCII case on Windows. Git metadata needs include_ignored. offset defaults 1; limit defaults 200 (at most 2000 returned per page). Output <=64 KiB; continue with next_offset and identical arguments. Pages use live files; restart after changes. complete:false means more results or errors. Skipped counts entries filtered automatically. Local .gitignore and info/exclude apply, not global Git excludes.",
            Value::Object(list),
            &[],
        ),
        routine(
            "search",
            "Search literal single-line query in UTF-8 project files; no regex. path defaults '.' (recursive), or select one file. Results: workspace-relative path (absolute outside the project in Full), 1-based line, text, before/after context and byte_offset of the first match; one result per matching line. case_sensitive defaults true; false ignores ASCII case. context defaults 2 (0-10). Long lines stream; text_truncated marks previews centered on the first match. An oversized match has clipped:true and shortened text/context with text_truncated:true on shortened lines; recover the match with read(path,byte_offset), or context with read(path,offset). Hidden and Git-ignore filters follow list, and pattern selects paths by glob. Explicit path bypasses its own exclusion; implicit links are skipped. Non-text files are counted as skipped; invalid tails after valid lines and read failures yield errors, preserving earlier matches. path may also name one tmp: file (e.g. web's text_path), an absolute file path read recognizes in the session's temporary area, or an output: stream. These use the same access as read; results keep the supplied path and byte_offset works with read. pattern is refused for these paths; include_hidden/include_ignored have no effect. offset defaults 1; limit defaults 100 (at most 1000 returned per page); output <=64 KiB. Follow next_offset with identical arguments; restart after file changes. complete:false means pagination or errors; check skipped before concluding absence.",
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
