use super::{
    boolean,
    page::Page,
    text::{Failure, Line, Lines, Needle},
    walk::Walk,
};
use crate::{cancel::Cancellation, json::Value, tools::optional_number};
use std::{collections::VecDeque, io::BufReader};

pub(super) fn run<'a>(
    arguments: &Value,
    cancellation: &Cancellation,
    walk: impl FnOnce() -> Result<Walk<'a>, String>,
) -> Result<Value, String> {
    let query = super::super::required_string(arguments, "query")?;
    if query.is_empty() || query.contains(['\r', '\n', '\0']) {
        return Err("query must be nonempty single-line literal text without NUL bytes".into());
    }
    let sensitive = boolean(arguments, "case_sensitive", true)?;
    let needle = Needle::new(query, sensitive);
    let context = optional_number(arguments, "context", 2, 0, 10)?;
    let mut page = Page::new(arguments, 100, 1000)?;
    let mut walk = walk()?;
    let mut searched = 0;
    'files: while let Some(entry) = walk.next()? {
        match entry.kind {
            "directory" => continue,
            "symlink" => {
                walk.skipped.links += 1;
                continue;
            }
            "other" => {
                walk.skipped.other += 1;
                continue;
            }
            _ => {}
        }
        if !walk.selected(&entry)? {
            continue;
        }
        let file = match walk.open_file(&entry.absolute) {
            Ok(file) => file,
            Err(error) => {
                walk.error(&entry.relative, error);
                continue;
            }
        };
        searched += 1;
        let mut lines = Lines::new(BufReader::new(file));
        // One sliding window per file. Delay a candidate until all of its
        // trailing context is available, or until the file ends.
        let path = walk.result_path(&entry.relative);
        let mut window: VecDeque<Line> = VecDeque::with_capacity(context * 2 + 1);
        let mut valid_lines = 0;
        loop {
            let line = match lines.next(&needle, cancellation) {
                Ok(Some(line)) => line,
                Ok(None) => break,
                Err(Failure::Error(error)) if cancellation.requested() => return Err(error),
                Err(error) => {
                    let io_error = matches!(&error, Failure::Error(_));
                    let message = match error {
                        Failure::Binary => {
                            walk.skipped.binary += 1;
                            "File contains binary data".into()
                        }
                        Failure::Encoding => {
                            walk.skipped.non_utf8 += 1;
                            "File is not UTF-8 text".into()
                        }
                        Failure::Error(error) => error,
                    };
                    // A non-text file is outside the text scope. A late failure can
                    // leave valid earlier matches, so its unsearched tail needs a warning.
                    // A named file is the whole scope: no match would otherwise
                    // read as absent text.
                    if valid_lines > 0 || io_error || walk.named_file() {
                        walk.error(&entry.relative, message);
                    }
                    break;
                }
            };
            valid_lines += 1;
            if window.len() == context * 2 + 1 {
                window.pop_front();
            }
            window.push_back(line);
            if window.len() > context {
                let hit = window.len() - context - 1;
                if window[hit].match_byte.is_some()
                    && !page.offer_match(&path, window.make_contiguous(), hit)
                {
                    break 'files;
                }
            }
        }
        // Flush the final candidates, including the valid prefix of a file
        // with a binary or malformed tail. Never borrow context from another file.
        let tail = window.make_contiguous();
        for hit in tail.len().saturating_sub(context)..tail.len() {
            let start = hit.saturating_sub(context);
            if tail[hit].match_byte.is_some()
                && !page.offer_match(&path, &tail[start..], hit - start)
            {
                break 'files;
            }
        }
    }
    page.finish(
        "blocks",
        &walk,
        [("files_searched", Value::number(searched))],
    )
}
