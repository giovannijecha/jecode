use super::describe_page;
use super::transport::{self, Options};
use super::url::Url;
use crate::cancel::Cancellation;
use crate::json::Value;
use crate::scratch::Area;
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::fs::OpenOptions;

mod options;
mod state;
use state::{append, boolean, integer, load, manifest_file, replay, save};

const RESULT_PAGES: usize = 20;
// Every page is synced to the manifest. Rewriting the whole queue and
// visited set is only necessary for a checkpoint or at a call boundary.
const CHECKPOINT_PAGES: usize = 20;

#[derive(Clone)]
struct Pending {
    url: String,
    depth: usize,
}

struct State {
    id: String,
    sequence: usize,
    seeds: Vec<String>,
    same_origin: bool,
    max_depth: usize,
    queue: VecDeque<Pending>,
    visited: HashSet<String>,
    pages_total: usize,
    options: Options,
}

struct Record {
    page: Value,
    discovered: Vec<Pending>,
}

pub(super) fn execute(
    area: &Area,
    arguments: &Value,
    cancellation: &Cancellation,
) -> Result<Value, String> {
    let max_pages = integer(arguments, "max_pages", 20, true)?;
    if arguments
        .get("crawl_id")
        .is_some_and(|id| id.as_str().is_none())
    {
        return Err("crawl_id must be a string".into());
    }
    let (mut state, manifest_repaired) =
        if let Some(id) = arguments.get("crawl_id").and_then(Value::as_str) {
            let mut state = load(area, id)?;
            options::resume(arguments, &state.options)?;
            if arguments.get("urls").is_some()
                || boolean(arguments, "same_origin", state.same_origin)? != state.same_origin
                || integer(arguments, "max_depth", state.max_depth, false)? != state.max_depth
            {
                return Err(
                    "Resume with crawl_id only; start a new crawl to change seeds or scope".into(),
                );
            }
            let repaired = replay(area, &mut state)?;
            (state, repaired)
        } else {
            let urls = arguments
                .get("urls")
                .and_then(Value::as_array)
                .ok_or("urls is required to start a crawl")?;
            if urls.is_empty() {
                return Err("urls must contain at least one URL".into());
            }
            let options = options::parse(arguments)?;
            let mut seeds = Vec::new();
            let mut seen = HashSet::new();
            for value in urls {
                let url = Url::parse(value.as_str().ok_or("urls must contain strings")?)?;
                if options
                    .path_prefix
                    .as_ref()
                    .is_some_and(|prefix| !prefix.allows(&url))
                {
                    return Err("Every starting URL must be within path_prefix".into());
                }
                if seen.insert(url.value.clone()) {
                    seeds.push(url.value);
                }
            }
            let id = transport::unique_id();
            let queue = seeds
                .iter()
                .map(|url| Pending {
                    url: url.clone(),
                    depth: 0,
                })
                .collect();
            let state = State {
                id,
                sequence: 0,
                seeds,
                same_origin: boolean(arguments, "same_origin", true)?,
                max_depth: integer(arguments, "max_depth", 1, false)?,
                queue,
                visited: HashSet::new(),
                pages_total: 0,
                options,
            };
            let path = manifest_file(area, &state.id)?;
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(path)
                .map_err(|error| format!("Could not create crawl manifest: {error}"))?;
            (state, false)
        };
    skip_visited(&mut state);
    let pages_dir = format!("web/crawls/{}/pages", state.id);
    // Build membership once per call, not from scratch for every page.
    let mut known = state.visited.clone();
    known.extend(state.queue.iter().map(|pending| pending.url.clone()));
    let header_origins = state
        .seeds
        .iter()
        .map(|seed| Url::parse(seed))
        .collect::<Result<Vec<_>, _>>()?;
    if state.sequence == 0 {
        save(area, &mut state)?;
    }
    let mut pages_in_call = 0;
    let mut fresh = Vec::new();
    let mut cancelled = false;
    while pages_in_call < max_pages {
        if cancellation.requested() {
            cancelled = true;
            break;
        }
        let Some(pending) = state.queue.front().cloned() else {
            break;
        };

        let url = Url::parse(&pending.url)?;
        let result = transport::fetch(
            area,
            &url,
            &state.options,
            &header_origins,
            &pages_dir,
            cancellation,
        )
        .map_err(|failure| failure.message)
        .and_then(|response| describe_page(area, &url, &response, true, cancellation));
        // A completed extraction already has a searchable text file. Commit
        // that page to the manifest before honoring cancellation; only an
        // interrupted request stays at the head of the queue for resume.
        if result.is_err() && cancellation.requested() {
            cancelled = true;
            break;
        }
        let record = match result {
            Ok(description) => {
                let final_url = description
                    .value
                    .get("final_url")
                    .and_then(Value::as_str)
                    .and_then(|url| Url::parse(url).ok());
                let in_scope = |url: &Url| {
                    (!state.same_origin || header_origins.iter().any(|seed| seed.same_origin(url)))
                        && state
                            .options
                            .path_prefix
                            .as_ref()
                            .is_none_or(|prefix| prefix.allows(url))
                };
                if let Some(final_url) = &final_url {
                    known.insert(final_url.value.clone());
                }
                let mut discovered = Vec::new();
                if pending.depth < state.max_depth && final_url.as_ref().is_some_and(in_scope) {
                    for link in description.links {
                        let Ok(link) = Url::parse(&link) else {
                            continue;
                        };
                        if in_scope(&link) && known.insert(link.value.clone()) {
                            discovered.push(Pending {
                                url: link.value,
                                depth: pending.depth + 1,
                            });
                        }
                    }
                }
                let mut page = description.value;
                if let Value::Object(fields) = &mut page {
                    fields.insert("depth".into(), Value::number(pending.depth));
                }
                Record { page, discovered }
            }
            Err(error) => Record {
                page: Value::object([
                    ("requested_url", Value::string(&url.value)),
                    ("depth", Value::number(pending.depth)),
                    ("error", Value::string(error)),
                ]),
                discovered: Vec::new(),
            },
        };
        append(area, &state.id, &record)?;
        apply(&mut state, &record)?;
        pages_in_call += 1;
        if fresh.len() < RESULT_PAGES {
            fresh.push(summary(&record.page));
        }
        if pages_in_call.is_multiple_of(CHECKPOINT_PAGES) {
            save(area, &mut state)?;
        }
    }
    cancelled |= cancellation.requested();
    if !pages_in_call.is_multiple_of(CHECKPOINT_PAGES) {
        save(area, &mut state)?;
    }
    let manifest_path = format!("tmp:web/crawls/{}/manifest.jsonl", state.id);
    Ok(Value::object([
        ("crawl_id", Value::string(&state.id)),
        ("manifest_path", Value::string(manifest_path)),
        (
            "pages_path",
            if state.pages_total == 0 {
                Value::Null
            } else {
                Value::string(format!("tmp:{pages_dir}/"))
            },
        ),
        ("complete", Value::Bool(state.queue.is_empty())),
        ("cancelled", Value::Bool(cancelled)),
        ("pages_total", Value::number(state.pages_total)),
        ("pages_in_call", Value::number(pages_in_call)),
        ("pages_truncated", Value::Bool(pages_in_call > fresh.len())),
        ("manifest_repaired", Value::Bool(manifest_repaired)),
        ("queued", Value::number(state.queue.len())),
        ("pages", Value::Array(fresh)),
    ]))
}

fn summary(page: &Value) -> Value {
    let fields = [
        "requested_url",
        "final_url",
        "status",
        "mime",
        "bytes",
        "title",
        "path",
        "text_path",
        "links_count",
        "depth",
        "error",
    ];
    Value::Object(
        fields
            .into_iter()
            .filter_map(|key| page.get(key).map(|value| (key.into(), value.clone())))
            .collect::<BTreeMap<_, _>>(),
    )
}

fn apply(state: &mut State, record: &Record) -> Result<(), String> {
    let requested = record
        .page
        .get("requested_url")
        .and_then(Value::as_str)
        .ok_or("Invalid crawl manifest page")?;
    if state.queue.front().is_none_or(|item| item.url != requested) {
        return Err("Crawl manifest does not match queued URL".into());
    }
    state.queue.pop_front();
    state.visited.insert(requested.to_string());
    if let Some(final_url) = record.page.get("final_url").and_then(Value::as_str) {
        state.visited.insert(final_url.to_string());
    }
    state.queue.extend(record.discovered.iter().cloned());
    // A redirect can satisfy another queued URL. Replay must advance past
    // those entries too, before matching the next durable manifest record.
    skip_visited(state);
    state.pages_total += 1;
    Ok(())
}

fn skip_visited(state: &mut State) {
    while state
        .queue
        .front()
        .is_some_and(|item| state.visited.contains(&item.url))
    {
        state.queue.pop_front();
    }
}
