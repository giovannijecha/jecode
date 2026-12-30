//! Exact large-text edits with bounded working memory and a staged replacement.
use super::*;

#[cfg(test)]
mod measurements;
mod pieces;

const BLOCK: usize = 64 * 1024;

/// Streaming KMP includes overlapping occurrences and matches across reads.
fn locate(
    mut source: impl Read,
    pattern: &[u8],
    cancellation: &Cancellation,
) -> Result<(Option<u64>, Option<u64>), String> {
    let mut failure = vec![0; pattern.len()];
    for index in 1..pattern.len() {
        let mut matched = failure[index - 1];
        while matched > 0 && pattern[index] != pattern[matched] {
            matched = failure[matched - 1];
        }
        if pattern[index] == pattern[matched] {
            matched += 1;
        }
        failure[index] = matched;
    }
    let mut text = crate::utf8::Text::default();
    let mut buffer = [0; BLOCK];
    let mut matched = 0;
    let mut offset = 0u64;
    let mut position = None;
    let mut second = None;
    loop {
        check_cancelled(cancellation)?;
        let count = source
            .read(&mut buffer)
            .map_err(|error| error.to_string())?;
        if count == 0 {
            break;
        }
        text.push(&buffer[..count])?;
        for byte in &buffer[..count] {
            while matched > 0 && *byte != pattern[matched] {
                matched = failure[matched - 1];
            }
            if *byte == pattern[matched] {
                matched += 1;
            }
            offset += 1;
            if matched == pattern.len() {
                let found = offset - pattern.len() as u64;
                if position.is_some() {
                    second.get_or_insert(found);
                } else {
                    position = Some(found);
                }
                matched = failure[matched - 1];
            }
        }
    }
    text.finish()?;
    Ok((position, second))
}

fn mismatch(
    source: &mut fs::File,
    length: u64,
    error: &str,
    limit: u64,
    patterns: &crate::redact::BytePatterns,
) -> Result<Value, String> {
    let head = excerpt::read_window(0..length.min(limit), length, patterns, |pos, size| {
        excerpt::read_at(source, pos, size)
    })?;
    Ok(super::mismatch::receipt(
        length,
        error,
        head.text,
        head.end == length,
    ))
}

fn unchanged(path: &Path, file: &fs::File, expected: &fs::Metadata) -> Result<(), String> {
    // The public tool already resolved the path. Recheck both the live name
    // and handle so a displaced file cannot be installed over a new writer.
    let live = fs::symlink_metadata(path).map_err(|error| error.to_string())?;
    let opened = file.metadata().map_err(|error| error.to_string())?;
    if !live.is_file()
        || live.file_type().is_symlink()
        || live.len() != expected.len()
        || opened.len() != expected.len()
        || live.modified().ok() != expected.modified().ok()
        || opened.modified().ok() != expected.modified().ok()
        || live.created().ok() != expected.created().ok()
        || opened.created().ok() != expected.created().ok()
        || live.permissions() != expected.permissions()
        || opened.permissions() != expected.permissions()
    {
        return Err("The file changed while the edit was being prepared; read it and retry".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if live.ino() != expected.ino()
            || live.dev() != expected.dev()
            || live.ctime() != expected.ctime()
            || live.ctime_nsec() != expected.ctime_nsec()
            || opened.ctime() != expected.ctime()
            || opened.ctime_nsec() != expected.ctime_nsec()
        {
            return Err(
                "The file changed while the edit was being prepared; read it and retry".into(),
            );
        }
    }
    Ok(())
}

pub(super) fn edit(
    path: &Path,
    edits: &[(&str, &str)],
    cancellation: &Cancellation,
    redactor: &Redactor,
) -> Result<(Value, Option<crate::file_change::Change>), String> {
    check_cancelled(cancellation)?;
    let mut original = fs::File::open(path).map_err(|error| error.to_string())?;
    let metadata = original.metadata().map_err(|error| error.to_string())?;
    if !metadata.is_file() {
        return Err("The path must refer to a regular file".into());
    }
    if metadata.permissions().readonly() {
        return Err("File is read-only; its content was not changed".into());
    }
    let mut view = pieces::View::new(metadata.len());
    let mut changed = false;
    for (index, &(old, new)) in edits.iter().enumerate() {
        check_cancelled(cancellation)?;
        let (position, second) = locate(view.reader(&mut original), old.as_bytes(), cancellation)?;
        unchanged(path, &original, &metadata)?;
        let reason = if position.is_none() {
            Some((
                "old text was not found",
                "read the file and use exact current text",
            ))
        } else if second.is_some() {
            Some((
                "old text occurs more than once",
                "include more exact surrounding text",
            ))
        } else {
            None
        };
        if let Some((reason, initial_advice)) = reason {
            let patterns = redactor.byte_patterns();
            let mut result = mismatch(
                &mut original,
                metadata.len(),
                &edit_mismatch_error(index, reason, initial_advice),
                if second.is_some() { 1024 } else { 8192 },
                &patterns,
            )?;
            if let Some(second) = second {
                super::mismatch::matches(
                    &mut result,
                    if index == 0 { "original" } else { "staged" },
                    view.len(),
                    [position.unwrap(), second],
                    old.len(),
                    &patterns,
                    |start, size| {
                        view.read_range(&mut original, start, size)
                            .map_err(|error| error.to_string())
                    },
                )?;
            }
            return Ok((result, None));
        }
        if old == new {
            continue;
        }
        view.replace(position.unwrap(), old.len() as u64, new.as_bytes())?;
        changed = true;
    }
    if !changed
        || (view.len() == metadata.len()
            && matches_original(path, &mut original, &metadata, &view, cancellation)?)
    {
        return Ok((edit_receipt("unchanged", 0), None));
    }
    // All matching and sequential composition is complete before any staging
    // write. Materialize the final view once, independent of the edit count.
    let mut stage = staging::StagedFile::create(path, true, view.len())
        .map_err(|error| format!("Could not stage file: {error}"))?;
    let staged = (|| -> Result<(), String> {
        #[cfg(windows)]
        unchanged(path, &original, &metadata)?;
        copy_cancellable(view.reader(&mut original), &mut stage, cancellation)?;
        #[cfg(not(windows))]
        stage
            .set_permissions(metadata.permissions())
            .map_err(|error| error.to_string())?;
        check_cancelled(cancellation)?;
        stage.sync_all().map_err(|error| error.to_string())
    })();
    staged.map_err(|error| format!("Could not stage file: {error}"))?;
    let result = (|| -> Result<(), String> {
        check_cancelled(cancellation)?;
        unchanged(path, &original, &metadata)?;
        drop(original);
        check_cancelled(cancellation)?;
        stage
            .commit()
            .map_err(|error| format!("Could not replace file: {error}"))
    })();
    match result {
        Ok(()) => Ok((edit_receipt("edited", edits.len()), None)),
        Err(error) => Ok((failed(error), None)),
    }
}

fn matches_original(
    path: &Path,
    original: &mut fs::File,
    metadata: &fs::Metadata,
    view: &pieces::View,
    cancellation: &Cancellation,
) -> Result<bool, String> {
    let mut baseline = fs::File::open(path).map_err(|error| error.to_string())?;
    unchanged(path, &baseline, metadata)?;
    let mut rendered = view.reader(original);
    let mut left = [0u8; BLOCK];
    let mut right = [0u8; BLOCK];
    loop {
        check_cancelled(cancellation)?;
        let count = rendered
            .read(&mut left)
            .map_err(|error| error.to_string())?;
        if count == 0 {
            let extra = baseline
                .read(&mut right[..1])
                .map_err(|error| error.to_string())?;
            return Ok(extra == 0);
        }
        baseline
            .read_exact(&mut right[..count])
            .map_err(|error| error.to_string())?;
        if left[..count] != right[..count] {
            return Ok(false);
        }
    }
}

fn copy_cancellable(
    mut source: impl Read,
    output: &mut impl Write,
    cancellation: &Cancellation,
) -> Result<(), String> {
    let mut buffer = [0; BLOCK];
    loop {
        check_cancelled(cancellation)?;
        let count = source
            .read(&mut buffer)
            .map_err(|error| error.to_string())?;
        if count == 0 {
            return Ok(());
        }
        output
            .write_all(&buffer[..count])
            .map_err(|error| error.to_string())?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct CancelAfterRead<'a> {
        cancellation: &'a Cancellation,
        read: bool,
    }

    impl Read for CancelAfterRead<'_> {
        fn read(&mut self, output: &mut [u8]) -> std::io::Result<usize> {
            if self.read {
                return Ok(0);
            }
            self.read = true;
            output[0] = b'x';
            self.cancellation.cancel();
            Ok(1)
        }
    }

    #[test]
    fn streaming_search_checks_cancellation_between_reads() {
        let cancellation = Cancellation::default();
        let source = CancelAfterRead {
            cancellation: &cancellation,
            read: false,
        };
        assert!(
            locate(source, b"x", &cancellation)
                .unwrap_err()
                .contains("cancelled")
        );
    }

    #[test]
    fn matches_across_blocks_and_detects_overlaps() {
        let mut text = vec![b'x'; BLOCK - 2];
        text.extend_from_slice("é日🦀end".as_bytes());
        assert_eq!(
            locate(
                text.as_slice(),
                "é日🦀".as_bytes(),
                &Cancellation::default()
            )
            .unwrap(),
            (Some((BLOCK - 2) as u64), None)
        );
        assert_eq!(
            locate(b"ababa".as_slice(), b"aba", &Cancellation::default()).unwrap(),
            (Some(0), Some(2))
        );
        assert!(locate(b"one\xfftwo".as_slice(), b"one", &Cancellation::default()).is_err());
    }

    #[test]
    fn self_cancelling_streaming_edit_reports_unchanged() {
        let dir = crate::test_support::Directory::new();
        let path = dir.path().join("big.txt");
        let mut content = "x".repeat(crate::file_change::MAX_DIFF_BYTES + 128);
        content.push_str("\nunique-alpha-token\n");
        fs::write(&path, &content).unwrap();
        let (result, change) = edit(
            &path,
            &[
                ("unique-alpha-token", "unique-beta-token"),
                ("unique-beta-token", "unique-alpha-token"),
            ],
            &Cancellation::default(),
            &Redactor::empty(),
        )
        .unwrap();
        assert!(change.is_none());
        assert_eq!(result.get("status"), Some(&Value::string("unchanged")));
        assert_eq!(result.get("applied"), Some(&Value::number(0)));
        assert_eq!(fs::read_to_string(&path).unwrap(), content);
    }
}
