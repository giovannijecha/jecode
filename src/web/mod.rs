//! Local HTTP retrieval through the native OS adapter.

mod crawl;
mod html;
mod transport;
mod url;

#[cfg(test)]
#[path = "tests/html_fetch.rs"]
mod html_fetch;
#[cfg(test)]
mod tests;

use crate::cancel::Cancellation;
use crate::json::Value;
use crate::redact::Redactor;
use crate::scratch::Area;
use std::fs;
use std::io::Read;
use transport::{Options, Response};
use url::Url;

const PREVIEW_BYTES: usize = 6_000;
const EXTRACT_BYTES: usize = 4 * 1024 * 1024;
const LINK_PREVIEW: usize = 100;

/// An HTTP error still supplies a useful response body and metadata.
pub(crate) fn http_error(page: &Value) -> bool {
    page.get("status")
        .and_then(Value::as_usize)
        .is_some_and(|status| status >= 400)
}

#[cfg(test)]
pub fn execute(
    area: &Area,
    arguments: &Value,
    cancellation: &Cancellation,
) -> Result<Value, String> {
    execute_with_redactor(area, arguments, cancellation, &Redactor::empty())
}

pub fn execute_with_redactor(
    area: &Area,
    arguments: &Value,
    cancellation: &Cancellation,
    redactor: &Redactor,
) -> Result<Value, String> {
    match arguments
        .get("action")
        .and_then(Value::as_str)
        .ok_or("action is required")?
    {
        action @ ("fetch" | "download") => {
            let url = Url::parse(
                arguments
                    .get("url")
                    .and_then(Value::as_str)
                    .ok_or("url is required")?,
            )?;
            let options = Options::from(arguments)?;
            let response = match transport::fetch(
                area,
                &url,
                &options,
                transport::Origins {
                    seeds: std::slice::from_ref(&url),
                    same_origin: false,
                },
                "web/fetches",
                cancellation,
            ) {
                Ok(response) => response,
                Err(failure) => return describe_failure(failure, options.timeout_seconds),
            };
            let extraction = if action == "fetch" && options.method != "HEAD" {
                Extraction::Fetch
            } else {
                Extraction::None
            };
            Ok(describe_page(area, &url, &response, extraction, cancellation, redactor)?.value)
        }
        "crawl" => crawl::execute(area, arguments, cancellation, redactor),
        _ => Err("action must be fetch, download, or crawl".into()),
    }
}

fn describe_failure(failure: transport::Failure, timeout_seconds: usize) -> Result<Value, String> {
    let Some(progress) = failure.progress else {
        return Err(failure.message);
    };
    // The top-level error field still marks the tool call as failed.
    Ok(Value::object([
        ("error", Value::string(failure.message)),
        ("phase", Value::string(progress.phase)),
        ("elapsed_ms", Value::number(progress.elapsed_ms)),
        ("timeout_seconds", Value::number(timeout_seconds)),
        ("bytes_received", Value::number(progress.bytes_received)),
        (
            "expected_bytes",
            progress.expected_bytes.map_or(Value::Null, Value::number),
        ),
    ]))
}

struct Description {
    value: Value,
    links: Vec<String>,
}

#[derive(PartialEq)]
enum Extraction {
    None,
    Fetch,
    Crawl,
}

fn describe_page(
    area: &Area,
    requested: &Url,
    response: &Response,
    extraction: Extraction,
    cancellation: &Cancellation,
    redactor: &Redactor,
) -> Result<Description, String> {
    let mime = response
        .mime
        .as_deref()
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let is_html = mime == "text/html" || mime == "application/xhtml+xml";
    let is_text = is_html
        || mime.starts_with("text/")
        || mime == "application/json"
        || mime.ends_with("+json")
        || mime == "application/xml"
        || mime.ends_with("+xml");
    let mut links = Vec::new();
    let mut title = None;
    let mut text_alias = None;
    let mut preview = None;
    let mut preview_source = None;
    let mut preview_truncated = false;
    let mut extraction_truncated = false;
    let mut links_alias = None;
    let mut links_truncated = false;
    if is_text && extraction != Extraction::None {
        if cancellation.requested() {
            return Err("Operation cancelled".into());
        }
        let overlap = redactor.boundary_overlap().unwrap_or(0);
        let mut bytes = Vec::new();
        fs::File::open(&response.path)
            .map_err(|error| format!("Could not open response: {error}"))?
            .take((EXTRACT_BYTES + overlap) as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| format!("Could not read response: {error}"))?;
        extraction_truncated = bytes.len() > EXTRACT_BYTES;
        let bytes = if extraction_truncated && overlap > 0 {
            redactor.byte_window(&bytes, 0, EXTRACT_BYTES)
        } else {
            bytes.truncate(EXTRACT_BYTES);
            bytes
        };
        let source = String::from_utf8_lossy(&bytes).into_owned();
        let text = if is_html {
            let document = html::extract(
                &source,
                &response.final_url,
                !extraction_truncated,
                mime == "application/xhtml+xml",
            );
            links_truncated = document.links_truncated;
            preview_source = Some(document.preview_source());
            let masked_preview = redactor.text(document.preview());
            let shown = first_bytes(&masked_preview, PREVIEW_BYTES);
            preview = Some(shown);
            title = document.title.map(|title| redactor.text(&title));
            links = document.links;
            let alias = format!("{}.links.json", response.alias.trim_end_matches(".body"));
            let (_, path) = area.file(&alias, true)?;
            fs::write(
                &path,
                Value::Array(links.iter().map(Value::string).collect()).encode(),
            )
            .map_err(|error| format!("Could not save page links: {error}"))?;
            links_alias = Some(alias);
            document.text
        } else {
            source
        };
        let alias = format!("{}.txt", response.alias.trim_end_matches(".body"));
        // Only committed crawl pages should match the advertised *.txt glob.
        let (_, path) = if extraction == Extraction::Crawl {
            area.file(&format!("{alias}.pending"), true)?
        } else {
            area.file(&alias, true)?
        };
        fs::write(&path, text.as_bytes())
            .map_err(|error| format!("Could not save page text: {error}"))?;
        let masked_text = redactor.text(&text);
        let shown = preview.get_or_insert_with(|| first_bytes(&masked_text, PREVIEW_BYTES));
        preview_truncated = shown.len() < masked_text.len() || extraction_truncated;
        text_alias = Some(alias);
    }
    let mut fields = std::collections::BTreeMap::from([
        ("requested_url".into(), Value::string(&requested.value)),
        ("final_url".into(), Value::string(&response.final_url.value)),
        ("status".into(), Value::number(response.status)),
        ("bytes".into(), Value::number(response.bytes)),
        (
            "path".into(),
            Value::string(format!("tmp:{}", response.alias)),
        ),
    ]);
    if let Some(mime) = &response.mime {
        fields.insert("mime".into(), Value::string(mime));
    }
    if let Some(alias) = text_alias {
        fields.insert("text_path".into(), Value::string(format!("tmp:{alias}")));
        fields.insert(
            "extraction_truncated".into(),
            Value::Bool(extraction_truncated || links_truncated),
        );
    }
    if let Some(title) = title {
        fields.insert("title".into(), Value::string(title));
    }
    if let Some(alias) = links_alias {
        fields.insert(
            "links".into(),
            Value::Array(links.iter().take(LINK_PREVIEW).map(Value::string).collect()),
        );
        fields.insert("links_count".into(), Value::number(links.len()));
        fields.insert("links_path".into(), Value::string(format!("tmp:{alias}")));
    }
    if let Some(preview) = preview {
        fields.insert("preview".into(), Value::string(preview));
        if links_truncated {
            fields.insert("links_truncated".into(), Value::Bool(true));
        }
        if let Some(source) = preview_source {
            fields.insert("preview_source".into(), Value::string(source));
        }
        fields.insert("preview_truncated".into(), Value::Bool(preview_truncated));
    }
    Ok(Description {
        value: Value::Object(fields),
        links,
    })
}

fn first_bytes(text: &str, limit: usize) -> String {
    text[..text.floor_char_boundary(limit)].to_string()
}
