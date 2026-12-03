//! `web_search`: the node searches the web for a caller through the one
//! provider the operator configured (`[search]`), and returns titles, links
//! and snippets.
//!
//! There is no fallback: a provider that fails fails the call, and says why.
//! The tool is not offered at all on a node without `[search] provider`.
//! A search reads no page and opens none for fetching: each result is read
//! with `web_fetch`, under its own decision. Each search costs `[search]
//! usd_per_search` when the provider bills it, counted toward `[spend]
//! infra_usd_per_day`; once the day's infrastructure spend reaches that
//! limit, a search is refused before the provider is called. Every search,
//! and every one that failed, is recorded as a `web_searched` event with
//! what it cost.

use std::time::Duration;

use serde_json::{json, Value};

use crate::config::Search;

pub const WEB_SEARCH: &str = "web_search";

/// The most results one search returns, and how many when neither the call
/// nor `[search] max_results` says.
pub const MAX_LIMIT: u32 = 20;
pub const DEFAULT_LIMIT: u32 = 10;
/// The longest query a search takes, in characters.
pub const MAX_QUERY_CHARS: usize = 400;
/// The longest snippet a result shows, in characters.
const SNIPPET_CHARS: usize = 240;
const DEFAULT_TIMEOUT_SECS: u64 = 30;
/// The most body a provider's answer is read to.
const MAX_BODY_BYTES: usize = 4 * 1024 * 1024;
/// What the node calls itself to a provider that wants a User-Agent: a
/// generic client name, naming no person.
const USER_AGENT: &str = "Mozilla/5.0 (compatible; tracon-search/1.0)";

/// The search providers. One is configured; none stands in for another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    Kagi,
    DuckDuckGo,
}

impl Provider {
    pub fn parse(name: &str) -> Option<Self> {
        match name.trim() {
            "kagi" => Some(Self::Kagi),
            "duckduckgo" => Some(Self::DuckDuckGo),
            _ => None,
        }
    }

    /// As `[search] provider` spells it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Kagi => "kagi",
            Self::DuckDuckGo => "duckduckgo",
        }
    }

    /// As a person reads it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Kagi => "Kagi",
            Self::DuckDuckGo => "DuckDuckGo",
        }
    }

    fn default_endpoint(self) -> &'static str {
        match self {
            Self::Kagi => "https://kagi.com/api/v1/search",
            Self::DuckDuckGo => "https://html.duckduckgo.com/html/",
        }
    }
}

/// The configured provider, when `[search]` names one this build knows.
pub fn configured(search: &Search) -> Option<Provider> {
    search.provider.as_deref().and_then(Provider::parse)
}

/// How recent the results must be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recency {
    Day,
    Week,
    Month,
    Year,
}

impl Recency {
    fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "day" => Some(Self::Day),
            "week" => Some(Self::Week),
            "month" => Some(Self::Month),
            "year" => Some(Self::Year),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Day => "day",
            Self::Week => "week",
            Self::Month => "month",
            Self::Year => "year",
        }
    }

    fn days(self) -> i64 {
        match self {
            Self::Day => 1,
            Self::Week => 7,
            Self::Month => 30,
            Self::Year => 365,
        }
    }

    /// DuckDuckGo's `df` letter.
    fn ddg(self) -> &'static str {
        &self.as_str()[..1]
    }

    /// Kagi's `filters.after`: the UTC date this far before `now_ms`.
    fn after(self, now_ms: i64) -> String {
        let then = now_ms - self.days() * 86_400_000;
        crate::session::exhaustion::utc(then)[..10].to_string()
    }
}

/// One search as the caller asked it, read and bounded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    pub query: String,
    pub recency: Option<Recency>,
    pub limit: u32,
}

/// Read a call's arguments: a query of 1 to 400 characters, an optional
/// recency, and a limit clamped to 1..=20 (the configured default when
/// absent).
pub fn asked(args: &Value, default_limit: u32) -> Result<Asked, String> {
    let query = args
        .get("query")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default();
    if query.is_empty() {
        return Err("name what to search for in `query`".into());
    }
    if query.chars().count() > MAX_QUERY_CHARS {
        return Err(format!("a query is at most {MAX_QUERY_CHARS} characters"));
    }
    let recency = match args.get("recency") {
        None | Some(Value::Null) => None,
        Some(v) => match v.as_str().and_then(Recency::parse) {
            Some(r) => Some(r),
            None => {
                return Err(format!(
                    "recency is one of day, week, month or year, not {v}"
                ))
            }
        },
    };
    let limit = match args.get("limit").and_then(Value::as_i64) {
        Some(n) => n.clamp(1, MAX_LIMIT as i64) as u32,
        None => default_limit.clamp(1, MAX_LIMIT),
    };
    Ok(Asked {
        query: query.to_string(),
        recency,
        limit,
    })
}

/// One result.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Hit {
    pub title: String,
    pub url: String,
    pub snippet: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub published: Option<String>,
}

/// What a provider found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Found {
    pub hits: Vec<Hit>,
    pub related: Vec<String>,
    /// Kagi's trace id, which its support asks for.
    pub trace: Option<String>,
}

/// Why a search failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchError {
    /// 401 or 403: the credential was refused.
    Refused {
        status: u16,
        trace: Option<String>,
    },
    /// 429, or DuckDuckGo's bot check.
    Limited,
    Timeout,
    /// Any other status.
    Status {
        status: u16,
        detail: String,
        trace: Option<String>,
    },
    /// A body the parser could not read.
    Unreadable {
        status: u16,
        why: String,
    },
    /// The provider could not be reached.
    Network(String),
}

impl SearchError {
    /// What the evidence records as its status.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Refused { .. } => "refused",
            Self::Limited => "rate_limited",
            Self::Timeout => "timeout",
            Self::Status { .. } => "status",
            Self::Unreadable { .. } => "unreadable",
            Self::Network(_) => "network",
        }
    }

    /// What the caller is told. Never the token.
    pub fn message(&self, provider: Provider, credential: Option<&str>) -> String {
        let name = provider.label();
        let trace = |t: &Option<String>| {
            t.as_deref()
                .map(|t| format!(" (trace {t})"))
                .unwrap_or_default()
        };
        match self {
            Self::Refused { status, trace: t } => format!(
                "{name} refused the node's credential {} (HTTP {status}){}; the operator should check it",
                credential.unwrap_or("(none)"),
                trace(t)
            ),
            Self::Limited => format!(
                "{name} is rate limiting or challenging the node; try again later"
            ),
            Self::Timeout => format!("{name} did not answer in time"),
            Self::Status {
                status,
                detail,
                trace: t,
            } => format!(
                "{name} answered HTTP {status}{}{}",
                if detail.is_empty() {
                    String::new()
                } else {
                    format!(": {detail}")
                },
                trace(t)
            ),
            Self::Unreadable { status, why } => {
                format!("{name}'s answer (HTTP {status}) could not be read: {why}")
            }
            Self::Network(why) => format!("{name} could not be reached: {why}"),
        }
    }
}

pub fn definitions(search: &Search) -> Vec<Value> {
    let Some(provider) = configured(search) else {
        return Vec::new();
    };
    vec![json!({
        "name": WEB_SEARCH,
        "description": format!(
            "Search the web with {} through the node. Returns numbered results: each a title, \
             URL and snippet, with related searches when the provider gives any. Only those: \
             no page is read. Read a result with `web_fetch`, which decides each URL under \
             the channel's fetch allow list as usual. Provider operators such as `site:` \
             and quoted phrases are passed through as written.",
            provider.label()
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "description": format!("What to search for, 1 to {MAX_QUERY_CHARS} characters."),
                },
                "recency": {
                    "type": "string",
                    "enum": ["day", "week", "month", "year"],
                    "description": "Only results from the last day, week, month or year.",
                },
                "limit": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": MAX_LIMIT,
                    "description": format!(
                        "How many results, 1 to {MAX_LIMIT}. Left out: {}.",
                        default_limit(search)
                    ),
                },
            },
            "required": ["query"],
        },
    })]
}

fn default_limit(search: &Search) -> u32 {
    search
        .max_results
        .unwrap_or(DEFAULT_LIMIT)
        .clamp(1, MAX_LIMIT)
}

fn timeout(search: &Search) -> Duration {
    Duration::from_secs(
        search
            .timeout_secs
            .filter(|s| *s > 0)
            .unwrap_or(DEFAULT_TIMEOUT_SECS),
    )
}

/// Read a response's body, at most [`MAX_BODY_BYTES`].
async fn body(response: reqwest::Response, status: u16) -> Result<String, SearchError> {
    let bytes = response.bytes().await.map_err(|e| {
        if e.is_timeout() {
            SearchError::Timeout
        } else {
            SearchError::Network(e.to_string())
        }
    })?;
    if bytes.len() > MAX_BODY_BYTES {
        return Err(SearchError::Unreadable {
            status,
            why: format!("it is over {} MB", MAX_BODY_BYTES / (1024 * 1024)),
        });
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn sent(e: reqwest::Error) -> SearchError {
    if e.is_timeout() {
        SearchError::Timeout
    } else {
        SearchError::Network(e.to_string())
    }
}

/// The Kagi Search API, v1: `POST` with a bearer token and a JSON body.
/// `Ok` is a search Kagi bills.
pub async fn kagi(
    http: &reqwest::Client,
    endpoint: &str,
    token: &str,
    asked: &Asked,
    within: Duration,
    now_ms: i64,
) -> Result<Found, SearchError> {
    let mut request = json!({
        "query": asked.query,
        "workflow": "search",
        "limit": asked.limit,
    });
    if let Some(recency) = asked.recency {
        request["filters"] = json!({ "after": recency.after(now_ms) });
    }
    let response = http
        .post(endpoint)
        .timeout(within)
        .bearer_auth(token)
        .header("accept", "application/json")
        .json(&request)
        .send()
        .await
        .map_err(sent)?;
    let status = response.status().as_u16();
    let header_trace = response
        .headers()
        .get("x-kagi-trace")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let text = body(response, status).await?;
    let parsed: Option<Value> = serde_json::from_str(&text).ok();
    let trace = parsed
        .as_ref()
        .and_then(|v| v["meta"]["trace"].as_str())
        .map(str::to_string)
        .or(header_trace);
    match status {
        401 | 403 => return Err(SearchError::Refused { status, trace }),
        429 => return Err(SearchError::Limited),
        200..=299 => {}
        _ => {
            return Err(SearchError::Status {
                status,
                detail: parsed
                    .as_ref()
                    .and_then(kagi_error)
                    .unwrap_or_else(|| cut(text.trim(), 200)),
                trace,
            })
        }
    }
    let Some(parsed) = parsed else {
        return Err(SearchError::Unreadable {
            status,
            why: "it is not JSON".into(),
        });
    };
    if let Some(detail) = kagi_error(&parsed) {
        return Err(SearchError::Status {
            status,
            detail,
            trace,
        });
    }
    let mut found = parse_kagi(&parsed).map_err(|why| SearchError::Unreadable { status, why })?;
    found.trace = trace;
    Ok(found)
}

/// The first message in Kagi's error envelope, if it has one.
fn kagi_error(v: &Value) -> Option<String> {
    match &v["error"] {
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
        Value::Array(list) => list.iter().find_map(|e| {
            ["message", "msg"]
                .iter()
                .find_map(|k| e[*k].as_str().filter(|s| !s.trim().is_empty()))
                .map(|s| s.trim().to_string())
                .or_else(|| e["code"].as_i64().map(|c| format!("error {c}")))
        }),
        _ => None,
    }
}

/// Kagi's answer, mapped: results from `data.search`, related searches and
/// questions from `data.related_search` and `data.adjacent_question`.
pub fn parse_kagi(v: &Value) -> Result<Found, String> {
    let data = &v["data"];
    if !(data.is_object() || data.is_null()) {
        return Err("its `data` is not an object".into());
    }
    let text = |item: &Value, keys: &[&str]| {
        keys.iter()
            .find_map(|k| item[*k].as_str().map(str::trim).filter(|s| !s.is_empty()))
            .map(str::to_string)
    };
    let hits = data["search"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let url = text(item, &["url"])?;
            Some(Hit {
                title: text(item, &["title"]).unwrap_or_else(|| url.clone()),
                snippet: text(item, &["snippet"]).unwrap_or_default(),
                published: text(item, &["published", "time"]),
                url,
            })
        })
        .collect();
    let mut related = Vec::new();
    for key in ["related_search", "adjacent_question"] {
        for item in data[key].as_array().into_iter().flatten() {
            let said = match item {
                Value::String(s) => Some(s.trim().to_string()).filter(|s| !s.is_empty()),
                // v0 put a related search's terms in `list`.
                _ if item["list"].is_array() => {
                    for term in item["list"].as_array().into_iter().flatten() {
                        if let Some(t) = term.as_str().map(str::trim).filter(|t| !t.is_empty()) {
                            related.push(t.to_string());
                        }
                    }
                    None
                }
                _ => text(&item["props"], &["question", "query"])
                    .or_else(|| text(item, &["title", "query"])),
            };
            if let Some(said) = said {
                related.push(said);
            }
        }
    }
    related.dedup();
    Ok(Found {
        hits,
        related,
        trace: None,
    })
}

/// DuckDuckGo's HTML frontend: a form `POST` with no credential. It has no
/// web results API; the HTML page is the interface.
pub async fn duckduckgo(
    http: &reqwest::Client,
    endpoint: &str,
    asked: &Asked,
    within: Duration,
) -> Result<Found, SearchError> {
    let form = {
        let mut form = url::form_urlencoded::Serializer::new(String::new());
        form.append_pair("q", &asked.query);
        if let Some(recency) = asked.recency {
            form.append_pair("df", recency.ddg());
        }
        form.finish()
    };
    let response = http
        .post(endpoint)
        .timeout(within)
        .header("user-agent", USER_AGENT)
        .header("content-type", "application/x-www-form-urlencoded")
        .body(form)
        .send()
        .await
        .map_err(sent)?;
    let status = response.status().as_u16();
    let html = body(response, status).await?;
    match status {
        429 => return Err(SearchError::Limited),
        401 | 403 if is_challenge(&html) => return Err(SearchError::Limited),
        200..=299 => {}
        _ => {
            return Err(SearchError::Status {
                status,
                detail: String::new(),
                trace: None,
            })
        }
    }
    let mut hits = parse_duckduckgo(&html)?;
    hits.truncate(asked.limit as usize);
    Ok(Found {
        hits,
        related: Vec::new(),
        trace: None,
    })
}

/// Whether a page is DuckDuckGo's bot check rather than results.
fn is_challenge(html: &str) -> bool {
    html.contains("anomaly-modal") || html.contains("anomaly.js")
}

/// The results on a DuckDuckGo HTML page, in order: each `div.result`'s
/// `a.result__a` (title and link, the `uddg` redirect unwrapped) and its
/// `.result__snippet`. Ads are left out. The bot check is
/// [`SearchError::Limited`].
pub fn parse_duckduckgo(html: &str) -> Result<Vec<Hit>, SearchError> {
    use std::sync::LazyLock;
    static BLOCK: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r#"<div\b[^>]*\bclass="[^"]*\bresult\b[^"]*"[^>]*>"#).unwrap()
    });
    static TITLE: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
            r#"(?s)<a\b[^>]*\bclass="[^"]*\bresult__a\b[^"]*"[^>]*\bhref="([^"]+)"[^>]*>(.*?)</a>"#,
        )
        .unwrap()
    });
    static TITLE_HREF_FIRST: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
            r#"(?s)<a\b[^>]*\bhref="([^"]+)"[^>]*\bclass="[^"]*\bresult__a\b[^"]*"[^>]*>(.*?)</a>"#,
        )
        .unwrap()
    });
    static SNIPPET: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
            r#"(?s)<(a|div|span)\b[^>]*\bclass="[^"]*\bresult__snippet\b[^"]*"[^>]*>(.*?)</(?:a|div|span)>"#,
        )
        .unwrap()
    });
    if is_challenge(html) {
        return Err(SearchError::Limited);
    }
    let starts: Vec<usize> = BLOCK.find_iter(html).map(|m| m.start()).collect();
    let mut hits = Vec::new();
    for (i, start) in starts.iter().enumerate() {
        let end = starts.get(i + 1).copied().unwrap_or(html.len());
        let block = &html[*start..end];
        let Some(title) = TITLE
            .captures(block)
            .or_else(|| TITLE_HREF_FIRST.captures(block))
        else {
            continue;
        };
        let Some(url) = unwrap_ddg(&title[1]) else {
            continue;
        };
        let title_text = html_text(&title[2]);
        if title_text.is_empty() || hits.iter().any(|h: &Hit| h.url == url) {
            continue;
        }
        hits.push(Hit {
            title: title_text,
            url,
            snippet: SNIPPET
                .captures(block)
                .map(|c| html_text(&c[2]))
                .unwrap_or_default(),
            published: None,
        });
    }
    Ok(hits)
}

/// A DuckDuckGo result link as the page it leads to: the `uddg` target of
/// a `//duckduckgo.com/l/?uddg=` redirect, a protocol-relative link made
/// https, or an absolute one as it is. An ad's click redirect is `None`.
fn unwrap_ddg(href: &str) -> Option<String> {
    let href = href.replace("&amp;", "&");
    if href.contains("duckduckgo.com/y.js") {
        return None;
    }
    let absolute = if href.starts_with("//") {
        format!("https:{href}")
    } else if href.starts_with('/') {
        format!("https://duckduckgo.com{href}")
    } else {
        href.clone()
    };
    let parsed = url::Url::parse(&absolute).ok()?;
    if let Some((_, target)) = parsed.query_pairs().find(|(k, _)| k == "uddg") {
        let target = url::Url::parse(&target).ok()?;
        return matches!(target.scheme(), "http" | "https").then(|| target.to_string());
    }
    if parsed
        .host_str()
        .is_some_and(|h| h.ends_with("duckduckgo.com"))
    {
        return None;
    }
    matches!(parsed.scheme(), "http" | "https").then(|| parsed.to_string())
}

/// Markup as text: tags dropped, the entities a results page uses decoded,
/// whitespace collapsed.
fn html_text(markup: &str) -> String {
    use std::sync::LazyLock;
    static TAG: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"<[^>]*>").unwrap());
    static NUMERIC: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"&#(x[0-9a-fA-F]+|[0-9]+);").unwrap());
    let text = TAG.replace_all(markup, " ");
    let text = NUMERIC.replace_all(&text, |c: &regex::Captures| {
        let code = &c[1];
        let n = match code.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16).ok(),
            None => code.parse().ok(),
        };
        n.and_then(char::from_u32)
            .map(String::from)
            .unwrap_or_default()
    });
    let text = text
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&amp;", "&");
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn cut(text: &str, chars: usize) -> String {
    match text.char_indices().nth(chars) {
        Some((at, _)) => format!("{}…", text[..at].trim_end()),
        None => text.to_string(),
    }
}

/// The results as the agent reads them: numbered, so they can be cited.
pub fn render(provider: Provider, asked: &Asked, found: &Found) -> String {
    let mut out = String::new();
    if found.hits.is_empty() {
        out.push_str(&format!(
            "No results from {} for {:?}.\n",
            provider.label(),
            asked.query
        ));
    }
    for (i, hit) in found.hits.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        out.push_str(&format!("[{}] {}", i + 1, hit.title));
        if let Some(published) = &hit.published {
            out.push_str(&format!(" ({published})"));
        }
        out.push('\n');
        out.push_str(&hit.url);
        out.push('\n');
        if !hit.snippet.is_empty() {
            out.push_str(&cut(&hit.snippet, SNIPPET_CHARS));
            out.push('\n');
        }
    }
    if !found.related.is_empty() {
        out.push_str("\n## Related\n");
        for related in &found.related {
            out.push_str(&format!("- {related}\n"));
        }
    }
    out
}

/// The provider's token, from the broker credential `[search] credential`
/// names, resolved node-wide. Never shown to the caller or recorded.
fn token(
    broker: &crate::broker::SharedBroker,
    credential: &str,
    node_id: &str,
) -> Result<String, String> {
    let broker = broker
        .read()
        .map_err(|_| "the credential store is unavailable".to_string())?;
    let held = broker.get(credential).ok_or_else(|| {
        format!("[search] credential {credential} is not in the credential store")
    })?;
    // Node-wide: a search is offered on every channel, so the credential
    // needs no channel binding, only to be usable on this node.
    if !held.allows_node(node_id) {
        return Err(format!(
            "[search] credential {credential} is not usable on this node"
        ));
    }
    held.env
        .get("TOKEN")
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .ok_or_else(|| format!("[search] credential {credential} has no TOKEN"))
}

/// What a search needs from the node beside its arguments.
pub struct Searcher<'a> {
    pub search: &'a Search,
    pub http: &'a reqwest::Client,
    pub broker: &'a crate::broker::SharedBroker,
    pub node_id: &'a str,
}

/// What a search came to: the caller's result, and the evidence to record.
pub struct Outcome {
    pub result: Result<Value, String>,
    pub evidence: Value,
}

/// Run one search: read the arguments, refuse it while the day's
/// infrastructure spend is at its limit, then ask the configured provider,
/// once. `spend` is today's spend as it stands.
pub async fn run(
    searcher: Searcher<'_>,
    args: &Value,
    spend: &crate::metrics::InfraSpend,
) -> Result<Outcome, String> {
    let search = searcher.search;
    let provider = configured(search).ok_or("web search is not set up on this node")?;
    let asked = asked(args, default_limit(search))?;
    if spend.at() {
        return Err(format!(
            "{}; no search is sent until the day turns",
            spend.reason()
        ));
    }
    let endpoint = search
        .endpoint
        .as_deref()
        .map(str::trim)
        .filter(|e| !e.is_empty())
        .unwrap_or(provider.default_endpoint());
    let within = timeout(search);
    let credential = search.credential.as_deref().map(str::trim);
    let found = match provider {
        Provider::Kagi => {
            let credential = credential.unwrap_or_default();
            let token = token(searcher.broker, credential, searcher.node_id)?;
            kagi(
                searcher.http,
                endpoint,
                &token,
                &asked,
                within,
                crate::store::now_ms(),
            )
            .await
        }
        Provider::DuckDuckGo => duckduckgo(searcher.http, endpoint, &asked, within).await,
    };
    // Kagi bills a search it answered; DuckDuckGo bills none.
    let usd = match (&found, provider) {
        (Ok(_), Provider::Kagi) => search.usd_per_search.unwrap_or(0.0),
        _ => 0.0,
    };
    let mut evidence = json!({
        "provider": provider.as_str(),
        "query": asked.query,
        "recency": asked.recency.map(Recency::as_str),
        "limit": asked.limit,
        "usd": usd,
    });
    let result = match found {
        Ok(found) => {
            evidence["status"] = json!("ok");
            evidence["results"] = json!(found.hits.len());
            evidence["urls"] = json!(found.hits.iter().map(|h| &h.url).collect::<Vec<_>>());
            if let Some(trace) = &found.trace {
                evidence["trace"] = json!(trace);
            }
            let text = render(provider, &asked, &found);
            Ok(json!({
                "content": [{ "type": "text", "text": text }],
                "structuredContent": {
                    "provider": provider.as_str(),
                    "query": asked.query,
                    "results": found.hits,
                    "related": found.related,
                },
            }))
        }
        Err(error) => {
            evidence["status"] = json!(error.kind());
            evidence["results"] = json!(0);
            let message = error.message(provider, credential);
            evidence["error"] = json!(message);
            Err(message)
        }
    };
    Ok(Outcome { result, evidence })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_are_read_and_bounded() {
        let a = asked(&json!({"query": "  rust serde  "}), 10).unwrap();
        assert_eq!(a.query, "rust serde");
        assert_eq!((a.recency, a.limit), (None, 10));
        let a = asked(&json!({"query": "x", "limit": 99, "recency": "week"}), 10).unwrap();
        assert_eq!((a.recency, a.limit), (Some(Recency::Week), 20));
        assert_eq!(
            asked(&json!({"query": "x", "limit": 0}), 10).unwrap().limit,
            1
        );
        assert!(asked(&json!({"query": "  "}), 10).is_err());
        assert!(asked(&json!({"query": "x".repeat(401)}), 10).is_err());
        assert!(asked(&json!({"query": "x", "recency": "hour"}), 10).is_err());
    }

    #[test]
    fn kagi_recency_is_a_utc_date_before_now() {
        // 2026-12-03T00:00:00Z.
        let now = 1_796_256_000_000;
        assert_eq!(Recency::Day.after(now), "2026-12-02");
        assert_eq!(Recency::Week.after(now), "2026-11-26");
        assert_eq!(Recency::Year.after(now), "2025-12-03");
    }

    #[test]
    fn kagi_results_and_related_searches_are_mapped() {
        let found = parse_kagi(&json!({
            "meta": {"trace": "abc"},
            "data": {
                "search": [
                    {"url": "https://serde.rs/", "title": "Serde", "snippet": "A framework", "time": "2026-01-02"},
                    {"title": "no url"},
                    {"url": "https://docs.rs/serde"},
                ],
                "related_search": [{"title": "serde json"}, "serde derive"],
                "adjacent_question": [{"props": {"question": "What is serde?"}}],
            }
        }))
        .unwrap();
        assert_eq!(found.hits.len(), 2);
        assert_eq!(found.hits[0].published.as_deref(), Some("2026-01-02"));
        assert_eq!(found.hits[1].title, "https://docs.rs/serde");
        assert_eq!(
            found.related,
            ["serde json", "serde derive", "What is serde?"]
        );
        assert_eq!(parse_kagi(&json!({"data": {}})).unwrap(), Found::default());
        assert!(parse_kagi(&json!({"data": []})).is_err());
    }

    #[test]
    fn duckduckgo_results_are_parsed_and_unwrapped() {
        let html = include_str!("../../tests/fixtures/search/duckduckgo.html");
        let hits = parse_duckduckgo(html).unwrap();
        assert_eq!(hits.len(), 3, "{hits:#?}");
        assert_eq!(hits[0].url, "https://serde.rs/");
        assert_eq!(hits[0].title, "Serde - Rust serialization framework");
        assert_eq!(
            hits[0].snippet,
            "Serde is a framework for serializing & deserializing Rust data structures."
        );
        assert_eq!(hits[1].url, "https://docs.rs/serde/latest/serde/?a=1&b=2");
        assert_eq!(hits[2].url, "https://github.com/serde-rs/serde");
        assert_eq!(hits[2].snippet, "");
        let challenge = include_str!("../../tests/fixtures/search/duckduckgo-challenge.html");
        assert_eq!(parse_duckduckgo(challenge), Err(SearchError::Limited));
    }

    #[test]
    fn rendering_numbers_results_and_cuts_snippets() {
        let asked = asked(&json!({"query": "serde"}), 10).unwrap();
        let found = Found {
            hits: vec![
                Hit {
                    title: "Serde".into(),
                    url: "https://serde.rs/".into(),
                    snippet: "s".repeat(300),
                    published: Some("2026-01-02".into()),
                },
                Hit {
                    title: "Docs".into(),
                    url: "https://docs.rs/serde".into(),
                    snippet: String::new(),
                    published: None,
                },
            ],
            related: vec!["serde json".into()],
            trace: None,
        };
        let text = render(Provider::Kagi, &asked, &found);
        assert!(
            text.starts_with("[1] Serde (2026-01-02)\nhttps://serde.rs/\n"),
            "{text}"
        );
        assert!(text.contains(&format!("{}…\n", "s".repeat(240))), "{text}");
        assert!(
            text.contains("\n[2] Docs\nhttps://docs.rs/serde\n"),
            "{text}"
        );
        assert!(text.ends_with("## Related\n- serde json\n"), "{text}");
        let none = render(Provider::DuckDuckGo, &asked, &Found::default());
        assert_eq!(none, "No results from DuckDuckGo for \"serde\".\n");
    }

    #[test]
    fn an_error_names_the_provider_and_never_the_token() {
        let refused = SearchError::Refused {
            status: 401,
            trace: Some("t1".into()),
        }
        .message(Provider::Kagi, Some("kagi"));
        assert_eq!(
            refused,
            "Kagi refused the node's credential kagi (HTTP 401) (trace t1); the operator should check it"
        );
        assert!(SearchError::Limited
            .message(Provider::DuckDuckGo, None)
            .contains("rate limiting or challenging"));
    }
}
