//! External access: HTTP fetches and crawls, and local Chromium control.

use super::{boolean, integer, routine, string, strings};
use crate::json::Value;

pub(super) fn web(browser: bool) -> Value {
    let description = "Use native OS HTTP/TLS for HTTP(S) fetch, raw download or link crawl. fetch returns status, final_url, MIME, raw/text paths and preview. Text extraction reads up to 4 MiB. HTML shows up to 100 links; links_path lists extracted links. Check extraction_truncated (including links_truncated) before inferring absence. download saves raw bytes. fetch/download need url and accept method, headers, body; headers stay at the requested origin on redirects. crawl: GET only. Start with urls; optional path_prefix (/docs/) limits seeds, links and redirects. Defaults: same_origin true, max_depth 1, max_pages 20 per call. Resume via crawl_id with saved scope and request options. Search pages_path with pattern *.txt; manifest_path has full JSONL records. timeout_seconds is a total budget per request including redirects and body (default 30), not an idle timeout. max_bytes limits each response only when set.";
    let rendered = if browser {
        " Use browser for rendered pages or search sites."
    } else {
        ""
    };
    routine(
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
    routine(
        "browser",
        "Control installed Chromium locally via CDP. open defaults to isolated headless mode; visible:true opens a window, and profile names persistent profiles (default temporary). width+height set the page viewport on open (before url) or screenshot. Omitted browser_id selects newest; omitted tab_id selects an available tab, so specify it when needed. snapshot gives elements with refs such as @1, role, name and state; selector accepts refs or CSS. press sends a key or chord (Ctrl+z, Meta+z, Shift+Tab); modifiers is a CDP bitmask: Alt=1, Ctrl=2, Meta=4, Shift=8. type sends text as keyboard events, with newlines as Enter and tabs as Tab; optional selector focuses once, then input follows page focus. fill replaces an input value without per-character key events. Use type/press to test keyboard behavior. wait uses selector/text. screenshot saves to tmp:browser/ with a durable attachment reference. Standalone it shows the image next request; in steps, use read separately on the reference. logs pages events (default console and errors, at most 200 returned per page); pass next_cursor as cursor; missed counts evicted events. cdp sends a raw DevTools method. Use visible mode for login or two-factor prompts. Chromium must be installed; JECODE_BROWSER can name its executable.",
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
