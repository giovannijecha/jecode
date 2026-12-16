use super::{Context, Failure, Manage, Report, Store, Value, confirm, usage};
use crate::attachments::size;
use std::io::{self, Write};

pub(super) fn run(context: &Context, store: &Store, command: &Manage) -> Result<Report, Failure> {
    let Some(target) = command.operands.first() else {
        return list(context, store);
    };
    let (parent, child) = match target.split_once('/') {
        Some((parent, child)) => (parent, Some(child)),
        None => (target.as_str(), None),
    };
    if !crate::sessions::valid_id(parent) || child.is_some_and(|id| !crate::sessions::valid_id(id))
    {
        return Err(usage(
            "expected SESSION_ID or PARENT_ID/CHILD_ID from jecode sessions tmp",
        ));
    }
    let clean = command.action == "clean-tmp";
    let plan = store.prepare_temporary(parent, child, clean)?;
    let (files, directories, bytes) = plan.contents()?;
    let redactor = context.redactor()?;
    const LIMIT: usize = 10;
    // Sort before limiting, so text shows the start of the JSON list.
    let mut references: Vec<_> = plan.references().collect();
    references.sort();
    let counts = format!(
        "Files: {files}  Directories: {directories}  Size: {} ({bytes} logical bytes)",
        size(bytes)
    );
    let empty = files == 0 && directories == 0;
    let impact = if empty {
        "The temporary area is already empty; nothing was removed."
    } else if files == 0 {
        "Only empty directories are affected. No tmp: files will be lost."
    } else {
        "Earlier tmp: references will no longer retrieve these files. History, output:, attachments and other areas stay intact."
    };
    let mut preview = format!("Temporary files of {target}\n{counts}\n{impact}\n");
    for reference in references.iter().take(LIMIT) {
        preview.push_str(&format!("  {}\n", printable(&redactor.text(reference))));
    }
    if files > LIMIT {
        preview.push_str(&format!(
            "  ... and {} more (use jecode sessions tmp {target} --json for all)\n",
            files - LIMIT
        ));
    }
    let text = if empty {
        preview
    } else if !clean {
        format!("{preview}Preview only. To clear this area: jecode sessions clean-tmp {target}")
    } else {
        // Show the exact locked plan even for --yes, leaving stdout for JSON.
        let mut status = io::stderr().lock();
        status
            .write_all(redactor.text(&preview).as_bytes())
            .and_then(|()| status.flush())
            .map_err(|error| error.to_string())?;
        drop(status);
        if !confirm(
            command.flag("yes"),
            "Clear only this temporary area?",
            "clean",
        )? {
            return Err("Cancelled; temporary files were kept".into());
        }
        plan.clean()?;
        format!("Cleared temporary files of {target}\n{counts}")
    };
    Ok(Report::new(
        Value::object([
            ("target", Value::string(target)),
            ("cleaned", Value::Bool(clean && !empty)),
            ("files", Value::number(files)),
            ("directories", Value::number(directories)),
            ("bytes", Value::number(bytes)),
            ("impact", Value::string(impact)),
            (
                "references",
                Value::Array(references.into_iter().map(Value::string).collect()),
            ),
        ]),
        text,
    )
    .redact(&redactor))
}

/// Escapes terminal controls and bidirectional formatting in a displayed
/// path. Quotes, backslashes and combining marks stay as written, so the
/// line remains the exact `tmp:` reference.
fn printable(text: &str) -> String {
    let mut shown = String::with_capacity(text.len());
    for character in text.chars() {
        if character.is_control()
            || matches!(
                character,
                '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
            )
        {
            shown.extend(character.escape_unicode());
        } else {
            shown.push(character);
        }
    }
    shown
}

fn list(context: &Context, store: &Store) -> Result<Report, Failure> {
    let inventory = store.temporary_inventory()?;
    let mut rows = Vec::new();
    let mut total = 0u64;
    let mut text = String::new();
    for (target, info) in inventory.areas {
        total = total
            .checked_add(info.bytes)
            .ok_or("Temporary byte count overflow")?;
        let kind = if target.contains('/') {
            "collaborator"
        } else {
            "session"
        };
        text.push_str(&format!("{:>10}  {kind:12}  {target}", size(info.bytes)));
        if info.skipped > 0 {
            text.push_str(&format!(
                "  ({} links or special files skipped; cleanup blocked)",
                info.skipped
            ));
        }
        text.push('\n');
        rows.push(Value::object([
            ("target", Value::string(target)),
            ("kind", Value::string(kind)),
            ("files", Value::number(info.files)),
            ("directories", Value::number(info.directories)),
            ("bytes", Value::number(info.bytes)),
            ("skipped", Value::number(info.skipped)),
        ]));
    }
    for warning in &inventory.warnings {
        text.push_str(&format!("Warning: {warning}\n"));
    }
    if rows.is_empty() {
        text.push_str("No temporary areas found in this folder.");
    } else {
        text.push_str(&format!("Total measured: {} ({total} logical bytes).\nPreview one area with jecode sessions tmp TARGET.", size(total)));
    }
    Ok(Report::new(
        Value::object([
            (
                "directory",
                Value::string(store.directory().to_string_lossy()),
            ),
            ("bytes", Value::number(total)),
            ("areas", Value::Array(rows)),
            (
                "warnings",
                Value::Array(inventory.warnings.into_iter().map(Value::string).collect()),
            ),
        ]),
        text,
    )
    .redact(&context.redactor()?))
}
