//! External access: HTTP fetches and crawls, and local Chromium control.

use super::{boolean, integer, string, strings, tool};
use crate::json::Value;

pub(super) fn web(browser: bool) -> Value {
    let description = concat!(
        "Native HTTP(S). fetch/download take url, optional method, headers and body. Without method, default to GET or POST if body is set. Custom headers follow same-origin redirects only. Both return status, final_url, MIME and raw path. For text except HEAD, fetch adds preview and text_path. ",
        "Extraction: 4 MiB. HTML: up to 100 inline links, links_path for extracted links. Check extraction_truncated (includes links_truncated) before inferring absence. ",
        "crawl: GET only. Start with urls; path_prefix (/docs/) limits seeds, links and redirects. Defaults: same_origin true, max_depth 1, max_pages 20/call. Resume via crawl_id with saved options. Search pages_path (*.txt); manifest_path has JSONL records. ",
        "Per request: timeout_seconds (30) includes redirects and body. max_bytes limits each response if set.",
    );
    let rendered = if browser {
        " Use browser for rendered pages or search sites."
    } else {
        ""
    };
    tool(
        "web",
        &format!("{description}{rendered}"),
        Value::object([
            (
                "action",
                Value::object([
                    ("type", Value::string("string")),
                    (
                        "enum",
                        Value::Array(["fetch", "download", "crawl"].map(Value::string).into()),
                    ),
                ]),
            ),
            ("url", string()),
            ("urls", strings()),
            ("crawl_id", string()),
            ("path_prefix", string()),
            ("method", string()),
            (
                "headers",
                Value::object([
                    ("type", Value::string("object")),
                    ("additionalProperties", string()),
                ]),
            ),
            ("body", string()),
            ("timeout_seconds", integer(1, None)),
            ("max_bytes", integer(1, None)),
            ("max_pages", integer(1, None)),
            ("max_depth", integer(0, None)),
            ("same_origin", boolean()),
        ]),
        &["action"],
    )
}

pub(super) fn browser() -> Value {
    tool(
        "browser",
        concat!(
            "Control installed Chromium via CDP (JECODE_BROWSER overrides executable). open defaults to headless, temporary; visible:true for login or 2FA, profile for persistence. width+height set page viewport on open before url, or screenshot. ",
            "Defaults to newest browser_id and an available tab_id. snapshot returns refs (@1), role, name and state. selector accepts refs or CSS; wait takes selector/text. ",
            "press sends a key or chord; modifiers bitmask Alt=1 Ctrl=2 Meta=4 Shift=8. type sends key events (newline Enter, tab Tab); selector focuses once, then page focus applies. fill replaces the value of an enabled, writable text input or textarea without per-key events; selects and non-text inputs are unsupported. ",
            "screenshot saves to tmp:browser/ with an attachment ref. logs defaults to console/errors, max 200/page; pass next_cursor as cursor; missed counts evictions. cdp sends raw methods.",
        ),
        Value::object([
            (
                "action",
                Value::object([
                    ("type", Value::string("string")),
                    (
                        "enum",
                        Value::Array(
                            [
                                "open",
                                "tabs",
                                "navigate",
                                "snapshot",
                                "click",
                                "fill",
                                "press",
                                "type",
                                "scroll",
                                "wait",
                                "screenshot",
                                "evaluate",
                                "cdp",
                                "logs",
                                "close",
                                "stop",
                            ]
                            .map(Value::string)
                            .into(),
                        ),
                    ),
                ]),
            ),
            ("url", string()),
            ("visible", boolean()),
            ("profile", string()),
            ("browser_id", string()),
            ("tab_id", string()),
            ("selector", string()),
            ("text", string()),
            ("key", string()),
            ("modifiers", integer(0, Some(15))),
            ("expression", string()),
            ("method", string()),
            ("params", Value::object([("type", Value::string("object"))])),
            ("timeout_ms", integer(1, None)),
            ("x", integer(0, None)),
            ("y", integer(0, None)),
            (
                "delta_y",
                Value::object([("type", Value::string("integer"))]),
            ),
            ("width", integer(1, Some(10_000_000))),
            ("height", integer(1, Some(10_000_000))),
            (
                "filter",
                Value::object([
                    ("type", Value::string("string")),
                    (
                        "enum",
                        Value::Array(
                            ["default", "console", "errors", "network", "all"]
                                .map(Value::string)
                                .into(),
                        ),
                    ),
                ]),
            ),
            ("limit", integer(1, None)),
            ("cursor", string()),
        ]),
        &["action"],
    )
}
