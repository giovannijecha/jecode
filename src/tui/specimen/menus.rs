// The command panel and every selector painted by the real renderer for review
// in a native terminal: cargo test --locked --offline specimen::menus -- --ignored --nocapture
use crate::{
    backend::{
        Charges, Endpoints, Model, Routing,
        openrouter::{endpoints::Endpoint, routing},
    },
    copy::Target,
    effort::Effort,
    sessions::Summary,
    tui::{
        line::Line,
        selector::Selector,
        state::State,
        theme::{MUTED, STRONG},
        view,
    },
};

const WIDE: usize = 80;
const NARROW: usize = 44;
const MODEL: &str = "anthropic/claude-sonnet-5.5";
const DIRECTORY: &str = r"C:\Projects\example";

fn state(columns: usize) -> State {
    State {
        width: columns,
        height: 30,
        effort: "high".into(),
        context: Some(crate::context::Status {
            tokens: Some(122_400),
            capacity: Some(200_000),
            auto_compact: 80,
            pending: None,
        }),
        ..State::default()
    }
}

fn command(columns: usize, draft: &str) -> State {
    let mut state = state(columns);
    state.editor.insert(draft);
    state.suggestions.refresh(draft);
    state
}

fn selecting(columns: usize, selector: Selector) -> State {
    let mut state = state(columns);
    state.selector = Some(selector);
    state
}

fn model(id: &str, name: &str) -> Model {
    Model {
        id: id.into(),
        name: name.into(),
        prompt_price: None,
        completion_price: None,
        efforts: vec![Effort::Default, Effort::High, Effort::Medium, Effort::Low],
    }
}

fn models() -> Vec<Model> {
    [
        ("anthropic/claude-opus-5.5", "Anthropic: Claude Opus 5.5"),
        (
            "anthropic/claude-sonnet-5.5",
            "Anthropic: Claude Sonnet 5.5",
        ),
        ("anthropic/claude-haiku-5.5", "Anthropic: Claude Haiku 5.5"),
        ("openai/gpt-6", "OpenAI: GPT-6"),
        ("openai/gpt-6-mini", "OpenAI: GPT-6 Mini"),
        ("google/gemini-3.5-pro", "Google: Gemini 3.5 Pro"),
        ("google/gemini-3.5-flash", "Google: Gemini 3.5 Flash"),
        ("deepseek/deepseek-v4", "DeepSeek: V4"),
        ("mistralai/devstral-3", "Mistral: Devstral 3"),
        ("qwen/qwen4-coder", "Qwen: Qwen4 Coder"),
        ("x-ai/grok-5", "xAI: Grok 5"),
        ("moonshotai/kimi-k3", "MoonshotAI: Kimi K3"),
    ]
    .into_iter()
    .map(|(id, name)| model(id, name))
    .collect()
}

fn sessions() -> Vec<Summary> {
    let now = crate::sessions::now();
    [
        ("current", "Rate limiting for /login", 30),
        ("a", "Explain the session store", 4 * 60),
        ("b", "Fix the Windows console resize flicker", 3 * 3600),
        (
            "c",
            "Add background processes and local controls",
            2 * 86_400,
        ),
    ]
    .into_iter()
    .zip(["K7M2AX", "P4Y6TD", "R3Z8QN", "A7T5YQ"])
    .map(|((id, preview, age), code)| Summary {
        id: id.into(),
        code: code.into(),
        created: 1_794_821_400_000,
        prompts: 3,
        preview: preview.into(),
        title: String::new(),
        updated: now - age * 1000,
        backend: "openrouter".into(),
        model: MODEL.into(),
    })
    .collect()
}

const ROUTED: &str = "deepseek/deepseek-v4";

/// Listed rates are already discounted; one endpoint lacks tools and one has no statistics yet.
fn endpoints() -> Endpoints {
    let endpoint = |tag: &str, prompt: f64, completion: f64, speed: Option<(f64, f64)>| Endpoint {
        tag: tag.into(),
        provider: None,
        prompt: Some(prompt),
        completion: Some(completion),
        cache_read: Some(prompt / 10.0),
        cache_write: None,
        discount: None,
        context: Some(163_840),
        output: Some(32_768),
        quantization: Some("fp8".into()),
        tier: None,
        status: Some(0),
        uptime: Some(99.6),
        throughput: speed.map(|(throughput, _)| throughput),
        latency: speed.map(|(_, latency)| latency),
        requests: speed.map(|_| 120),
        parameters: Some(vec!["tools".into(), "reasoning".into()]),
    };
    Endpoints {
        model: ROUTED.into(),
        list: vec![
            Endpoint {
                discount: Some(0.2),
                ..endpoint("deepinfra/fp8", 0.216, 0.72, Some((48.0, 900.0)))
            },
            endpoint("baidu/fp8", 0.27, 0.9, Some((61.0, 1200.0))),
            Endpoint {
                parameters: Some(vec!["reasoning".into()]),
                quantization: Some("bf16".into()),
                ..endpoint("lambda/bf16", 0.5, 1.5, Some((70.0, 600.0)))
            },
            endpoint("novita/fp8", 0.28, 1.0, Some((22.0, 2800.0))),
            endpoint("chutes/fp8", 0.2, 0.8, None),
        ],
        fetched: std::time::Instant::now(),
    }
}

fn routing(
    columns: usize,
    current: Routing,
    defaults: bool,
    listing: Option<&Endpoints>,
    notes: Vec<String>,
) -> State {
    let entries = routing::entries(listing, &current, true);
    selecting(
        columns,
        Selector::routing(ROUTED, defaults, entries, &current, notes),
    )
}

fn states(columns: usize) -> Vec<(&'static str, State)> {
    let mut search = Selector::models(&models(), false, MODEL);
    search.editor.insert("son");
    search.refresh();
    let mut delete = Selector::sessions(&sessions(), "current");
    delete.toggle_delete();
    let mut key = Selector::key("openrouter");
    key.editor.insert("example-key-input");

    let listing = endpoints();
    let charges = Charges {
        providers: vec!["DeepInfra".into()],
        requests: 1,
        priced: 1,
        cost: 0.0031,
        cached: 12_000,
        ..Charges::default()
    };
    let served = charges.describe().unwrap();

    vec![
        ("Commands", command(columns, "/")),
        ("Commands · /co", command(columns, "/co")),
        (
            "Commands · arguments",
            command(columns, "/model openai/gpt-6"),
        ),
        ("Commands · no match", command(columns, "/xyz")),
        (
            "Model",
            selecting(columns, Selector::models(&models(), false, MODEL)),
        ),
        (
            "Provider",
            selecting(
                columns,
                Selector::providers(
                    &[crate::backend::Services::fixture("http://127.0.0.1:1")],
                    false,
                    crate::tui::selector::ProviderGroup::ApiKeys,
                    "openrouter",
                    "openai",
                ),
            ),
        ),
        ("Model · search", selecting(columns, search)),
        (
            "Effort",
            selecting(
                columns,
                Selector::efforts(models().swap_remove(1), false, Effort::High),
            ),
        ),
        (
            "Settings",
            selecting(
                columns,
                Selector::settings(
                    MODEL,
                    Effort::High,
                    80,
                    Default::default(),
                    &crate::backend::openrouter::Routing::Auto,
                    Default::default(),
                    Default::default(),
                ),
            ),
        ),
        (
            "Providers",
            selecting(columns, Selector::providers_settings()),
        ),
        (
            "Credentials",
            selecting(columns, Selector::credentials(true, true)),
        ),
        (
            "API keys",
            selecting(
                columns,
                Selector::api_keys(&[
                    ("openrouter", true),
                    ("openai-api", true),
                    ("anthropic-api", false),
                ]),
            ),
        ),
        (
            "OpenAI accounts",
            selecting(
                columns,
                Selector::accounts(
                    "openai",
                    &[
                        crate::auth::Account {
                            id: "fixture-one".into(),
                            identity: "fixture-one:one".into(),
                            detail: "first.account@example.test".into(),
                            label: "First account".into(),
                            enabled: true,
                        },
                        crate::auth::Account {
                            id: "fixture-two".into(),
                            identity: "fixture-two:two".into(),
                            detail: "second.account@example.test".into(),
                            label: "Second account".into(),
                            enabled: false,
                        },
                    ],
                    Some("fixture-one"),
                ),
            ),
        ),
        (
            "OpenAI sign-in",
            selecting(columns, {
                let mut menu = Selector::loading(
                    "Continue with ChatGPT",
                    "Waiting for ChatGPT sign-in… · Open in browser: https://auth.openai.com/api/accounts/authorize?client_id=fixture&state=fixture",
                    false,
                );
                menu.parent = Some("OpenAI");
                menu
            }),
        ),
        (
            "Anthropic accounts",
            selecting(
                columns,
                Selector::accounts(
                    "anthropic",
                    &[crate::auth::Account {
                        id: "fixture-claude".into(),
                        identity: "fixture-claude".into(),
                        label: "claude.account@example.test".into(),
                        detail: String::new(),
                        enabled: true,
                    }],
                    Some("fixture-claude"),
                ),
            ),
        ),
        (
            "Anthropic sign-in",
            selecting(columns, {
                let mut menu = Selector::loading(
                    "Continue with Claude",
                    "Waiting for Claude sign-in… · Open in browser: https://claude.ai/oauth/authorize?state=fixture",
                    false,
                );
                menu.parent = Some("Anthropic");
                menu
            }),
        ),
        (
            "Routing",
            routing(
                columns,
                Routing::Auto,
                false,
                Some(&listing),
                vec![format!("Last turn · {served}")],
            ),
        ),
        (
            "Routing · pinned endpoint",
            routing(
                columns,
                Routing::Endpoint("baidu/fp8".into()),
                false,
                Some(&listing),
                vec![],
            ),
        ),
        (
            "Routing · listing unavailable",
            routing(
                columns,
                Routing::Endpoint("baidu/fp8".into()),
                false,
                None,
                vec!["Endpoint listing unavailable · OpenRouter returned HTTP 503".into()],
            ),
        ),
        (
            "Default routing",
            routing(columns, Routing::Auto, true, Some(&listing), vec![]),
        ),
        (
            "Context",
            selecting(
                columns,
                Selector::context_settings(80, crate::backend::CacheRetention::Short),
            ),
        ),
        (
            "Auto-compact at",
            selecting(columns, Selector::auto_compact(80)),
        ),
        (
            "Prompt cache",
            selecting(
                columns,
                Selector::prompt_cache(crate::backend::CacheRetention::Short),
            ),
        ),
        ("OpenRouter key", selecting(columns, key)),
        (
            "Loading",
            selecting(
                columns,
                Selector::loading("Model", "Loading model catalog…", false),
            ),
        ),
        (
            "Resume",
            selecting(columns, Selector::sessions(&sessions(), "current")),
        ),
        ("Resume · delete", selecting(columns, delete)),
        (
            "Copy",
            selecting(
                columns,
                Selector::copy(&[
                    Target {
                        name: "Last response".into(),
                        text: "The limiter now returns 429 with a Retry-After header.".into(),
                    },
                    Target {
                        name: "Code block · rust".into(),
                        text: "const LOGIN_LIMIT: u32 = 10;".into(),
                    },
                ]),
            ),
        ),
    ]
}

fn heading(rows: &mut Vec<(Line, usize)>, title: &str) {
    rows.push((Line::default(), WIDE));
    rows.push((Line::new(title, STRONG.bold()), WIDE));
    rows.push((Line::default(), WIDE));
}

#[test]
#[ignore = "prints the menus specimen for review in a native terminal"]
fn menus() {
    let mut rows = Vec::new();
    for columns in [WIDE, NARROW] {
        heading(&mut rows, &format!("Menus  ·  {columns} columns"));
        for (title, state) in states(columns) {
            rows.push((Line::new(title, MUTED), columns));
            for line in view::composer_frame(&state, MODEL, DIRECTORY).live {
                rows.push((line, columns));
            }
            rows.push((Line::default(), columns));
        }
    }
    let painted: String = rows
        .iter()
        .map(|(line, columns)| format!("{}\n", line.paint(*columns)))
        .collect();
    print!("{painted}");
}
