//! Each provider's model list, as the provider itself gives it (#1318).
//!
//! The node asks every provider with `discover` on for its models, through
//! its own model gateway with the probe token (the gateway lets that token
//! list models and nothing else), and keeps what came back as node data: in
//! the store per provider with its fetch time, never in `node.toml` and never
//! replicated. The picker and tracon-agent's providers document read the
//! merged list ([`merge`]): the discovered models, with each declared
//! `[[providers.X.models]]` entry overriding the fields it sets on the one
//! with its id, adding a model the provider does not list, or hiding one.
//!
//! A failed fetch keeps the provider's last good list and records the
//! failure for that provider alone. A provider never fetched successfully
//! contributes its declared models only.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::{ModelDecl, Provider, REASONING_EFFORTS};

/// The Codex client version the node presents when it lists Codex models.
/// The backend refuses a list asked without one (400) and withholds models
/// from a client it takes to be too old, by more than each model's
/// `minimal_client_version`: at 0.155.0 it kept back models whose minimum
/// was 0.153.0. No released version is safe to pin, so this is one above
/// any release, which the backend answers with everything it lists.
pub const CODEX_CLIENT_VERSION: &str = "99.0.0";

/// The `anthropic-version` an Anthropic-shaped provider's model list is
/// asked with. Anthropic refuses a request without the header (400
/// "anthropic-version: header is required"), and a harness's own calls
/// carry it, so only the node's listing has to add it.
pub const ANTHROPIC_VERSION: &str = "2023-06-01";

/// The headers a model list for `shape` is asked with, besides the
/// credential the gateway injects.
pub fn list_headers(shape: &str) -> &'static [(&'static str, &'static str)] {
    match shape {
        crate::config::SHAPE_ANTHROPIC => &[("anthropic-version", ANTHROPIC_VERSION)],
        _ => &[],
    }
}

/// How often every provider's list is fetched again, besides the node's
/// start and a provider's sign-in or save.
pub const REFRESH_EVERY: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

/// One model as its provider lists it, reduced to what the node uses.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Discovered {
    pub id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// The window it runs with, in tokens, when the provider says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<u64>,
    /// The reasoning efforts it supports, lowest first; empty when the
    /// provider does not say.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub efforts: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parallel_tools: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deprecated_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retires_at: Option<String>,
    /// It embeds text rather than answering a chat: offered for search, and
    /// in no picker or harness list ([`merge`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub embedding: bool,
}

/// A provider's list as last fetched, and its last failure.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Catalogue {
    pub models: Vec<Discovered>,
    /// When the list was last fetched successfully; None if it never was.
    pub fetched_ms: Option<i64>,
    /// Why the last fetch failed, when the last one did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_ms: Option<i64>,
}

impl Catalogue {
    /// Whether a fetch ever succeeded: only then is it the default list.
    pub fn known(&self) -> bool {
        self.fetched_ms.is_some()
    }
}

// ---- the process's copy ----

/// A sign-in's catalogue key: the provider entry, and the credential that
/// fetched it (`Broker::family`). One provider can hold sign-ins to
/// different accounts, each serving its own channels, and each lists its own
/// models (#1523).
pub type Key = (String, String);

fn cache() -> &'static RwLock<BTreeMap<Key, Catalogue>> {
    static CACHE: OnceLock<RwLock<BTreeMap<Key, Catalogue>>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// Sign-in `credential`'s catalogue of `provider`, as this process holds it.
pub fn get(provider: &str, credential: &str) -> Option<Catalogue> {
    cache()
        .read()
        .get(&(provider.to_string(), credential.to_string()))
        .cloned()
}

/// Every sign-in's catalogue of `provider` this process holds, by credential.
pub fn of_provider(provider: &str) -> BTreeMap<String, Catalogue> {
    cache()
        .read()
        .iter()
        .filter(|((p, _), _)| p == provider)
        .map(|((_, c), catalogue)| (c.clone(), catalogue.clone()))
        .collect()
}

/// Every sign-in's catalogue this process holds.
pub fn all() -> BTreeMap<Key, Catalogue> {
    cache().read().clone()
}

/// Hold `catalogue` as sign-in `credential`'s of `provider`.
pub fn set(provider: &str, credential: &str, catalogue: Catalogue) {
    cache()
        .write()
        .insert((provider.to_string(), credential.to_string()), catalogue);
}

/// Forget a sign-in's catalogue (it was removed).
pub fn forget(provider: &str, credential: &str) {
    cache()
        .write()
        .remove(&(provider.to_string(), credential.to_string()));
}

/// Load what the store kept into this process, at start. A list kept by an
/// older build, per provider only, is attributed to `attribute(provider)`:
/// the sign-in that would have fetched it (`Broker::probe_sign_in`), so a
/// provider with one sign-in keeps its list across the upgrade with no gap.
/// It is kept under that sign-in from then on, and the old row dropped.
pub fn load(store: &crate::store::Store, attribute: impl Fn(&str) -> Option<String>) {
    match store.sign_in_catalogues() {
        Ok(kept) => cache().write().extend(kept),
        Err(error) => tracing::warn!(%error, "could not read the kept model catalogues"),
    }
    let legacy = match store.provider_catalogues() {
        Ok(legacy) => legacy,
        Err(error) => {
            tracing::warn!(%error, "could not read the model catalogues an older build kept");
            return;
        }
    };
    for (provider, catalogue) in legacy {
        if !of_provider(&provider).is_empty() {
            let _ = store.delete_provider_catalogue(&provider);
            continue;
        }
        let Some(credential) = attribute(&provider) else {
            // No sign-in to attribute it to yet: kept for a later start.
            continue;
        };
        if let Err(error) = store.put_sign_in_catalogue(&provider, &credential, &catalogue) {
            tracing::warn!(%provider, %error, "could not keep the model list under its sign-in");
            continue;
        }
        let _ = store.delete_provider_catalogue(&provider);
        set(&provider, &credential, catalogue);
    }
}

/// Sign-in `credential`'s merged list of `provider` (`merge`); with no
/// sign-in, or one never fetched, the declared models.
pub fn merged(name: &str, provider: &Provider, credential: Option<&str>) -> Vec<ModelDecl> {
    let catalogue = credential.and_then(|c| get(name, c));
    merge(provider, catalogue.as_ref(), crate::store::now_ms())
}

/// Every sign-in's models of `provider` at once, each id once (the first
/// sign-in by name that lists it), as one catalogue: what the node-wide
/// probe offers, before each model is annotated with the channels whose
/// sign-in lists it. Known when any sign-in's is.
pub fn union(name: &str) -> Option<Catalogue> {
    let held = of_provider(name);
    let mut out: Option<Catalogue> = None;
    for catalogue in held.values().filter(|c| c.known()) {
        let joined = out.get_or_insert_with(|| Catalogue {
            fetched_ms: catalogue.fetched_ms,
            ..Default::default()
        });
        joined.fetched_ms = joined.fetched_ms.max(catalogue.fetched_ms);
        for model in &catalogue.models {
            if !joined.models.iter().any(|m| m.id == model.id) {
                joined.models.push(model.clone());
            }
        }
    }
    out
}

/// [`union`], merged with the declared models (`merge`).
pub fn merged_union(name: &str, provider: &Provider) -> Vec<ModelDecl> {
    merge(provider, union(name).as_ref(), crate::store::now_ms())
}

/// The sign-in of `provider` that serves `channel` on `node_id`, by name.
pub fn serving(
    broker: &crate::broker::Broker,
    name: &str,
    provider: &Provider,
    channel: &str,
    node_id: &str,
) -> Option<String> {
    broker
        .model_credential(name, &provider.credential, channel, node_id)
        .map(|(credential, _)| credential.to_string())
}

/// The merged list of the sign-in that serves `channel`: what a session on
/// it may run. The declared models when that sign-in was never fetched.
pub fn merged_for_channel(
    broker: &crate::broker::Broker,
    name: &str,
    provider: &Provider,
    channel: &str,
    node_id: &str,
) -> Vec<ModelDecl> {
    let credential = serving(broker, name, provider, channel, node_id);
    merged(name, provider, credential.as_deref())
}

/// The model ids `channel`'s sign-in of `provider` offers, when that is
/// known: discovery on and that sign-in's list fetched. `None` otherwise,
/// which checks nothing (fail open), as before lists were per sign-in.
pub fn offered_on_channel(
    broker: &crate::broker::Broker,
    name: &str,
    provider: &Provider,
    channel: &str,
    node_id: &str,
) -> Option<Vec<String>> {
    if !provider.discover {
        return None;
    }
    let credential = serving(broker, name, provider, channel, node_id)?;
    get(name, &credential).filter(Catalogue::known)?;
    Some(
        merged(name, provider, Some(&credential))
            .into_iter()
            .map(|m| m.id)
            .collect(),
    )
}

// ---- merging ----

/// What the picker and the harness are given for `provider`: its discovered
/// models (when discovery is on and a fetch ever succeeded), each declared
/// entry overriding the fields it sets on the one with its id or adding a
/// model the provider does not list, less every entry marked `hidden`. A
/// deprecated model stays until its `retires_at` (`now_ms`) has passed.
/// Declarations filled in from `default_models` are a fallback for a
/// provider never discovered, not overrides, and are dropped once one is.
/// Embedding models are left out: nothing can hold a session on one.
pub fn merge(provider: &Provider, catalogue: Option<&Catalogue>, now_ms: i64) -> Vec<ModelDecl> {
    let discovered = catalogue.filter(|c| provider.discover && c.known());
    let Some(catalogue) = discovered else {
        return provider
            .models
            .iter()
            .filter(|m| !m.hidden && !m.embeds())
            .cloned()
            .collect();
    };
    let declared: &[ModelDecl] = match provider.models_defaulted {
        true => &[],
        false => &provider.models,
    };
    let mut out: Vec<ModelDecl> = catalogue
        .models
        .iter()
        .filter(|d| !retired(d, now_ms))
        .map(|d| {
            let mut m = ModelDecl {
                id: d.id.clone(),
                name: d.name.clone(),
                context: d.context.unwrap_or(0),
                parallel_tools: d.parallel_tools.unwrap_or(true),
                efforts: d.efforts.clone(),
                default_effort: d.default_effort.clone(),
                retires_at: d.retires_at.clone(),
                ..Default::default()
            };
            if let Some(over) = declared.iter().find(|o| o.id == d.id) {
                if !over.name.is_empty() {
                    m.name = over.name.clone();
                }
                if over.context != 0 {
                    m.context = over.context;
                }
                if !over.parallel_tools {
                    m.parallel_tools = false;
                }
                if over.reasoning_effort.is_some() {
                    m.reasoning_effort = over.reasoning_effort.clone();
                }
                m.hidden = over.hidden;
            }
            m
        })
        .collect();
    for extra in declared {
        if !out.iter().any(|m| m.id == extra.id) {
            out.push(extra.clone());
        }
    }
    let embeds = |m: &ModelDecl| {
        catalogue.models.iter().any(|d| d.id == m.id && d.embedding)
            || declared.iter().any(|d| d.id == m.id && d.embeds())
    };
    out.retain(|m| !m.hidden && !embeds(m));
    out
}

/// The embedding models `channel` could be searched with through `provider`:
/// the ones its sign-in there lists, and the declared ones, less any hidden.
pub fn embedding_models(
    broker: &crate::broker::Broker,
    name: &str,
    provider: &Provider,
    channel: &str,
    node_id: &str,
) -> Vec<String> {
    let listed = serving(broker, name, provider, channel, node_id)
        .filter(|_| provider.discover)
        .and_then(|credential| get(name, &credential))
        .unwrap_or_default();
    let hidden = |id: &str| provider.models.iter().any(|m| m.id == id && m.hidden);
    let mut out: Vec<String> = Vec::new();
    let discovered = listed.models.iter().filter(|m| m.embedding).map(|m| &m.id);
    let declared = provider.models.iter().filter(|m| m.embeds()).map(|m| &m.id);
    for id in discovered.chain(declared) {
        if !hidden(id) && !out.contains(id) {
            out.push(id.clone());
        }
    }
    out
}

/// A model whose retirement date has passed.
fn retired(d: &Discovered, now_ms: i64) -> bool {
    d.retires_at
        .as_deref()
        .and_then(crate::session::exhaustion::rfc3339_ms)
        .is_some_and(|at| at <= now_ms)
}

// ---- reasoning effort ----

/// Where an effort stands among the ones any provider names; unknown last.
fn rank(effort: &str) -> usize {
    REASONING_EFFORTS
        .iter()
        .position(|e| *e == effort)
        .unwrap_or(REASONING_EFFORTS.len())
}

/// Why `effort` cannot be saved for model `m`, when the provider listed
/// what it supports and `effort` is not one of them.
pub fn unsupported_effort(m: &ModelDecl, effort: &str) -> Option<String> {
    if m.efforts.is_empty() || m.efforts.iter().any(|e| e == effort) {
        return None;
    }
    Some(format!(
        "model `{}` does not support reasoning_effort `{effort}`; it supports {}",
        m.id,
        m.efforts.join(", ")
    ))
}

/// Each newly saved `reasoning_effort` in `after` (one that differs from
/// `before`'s for that model) that its provider's list says the model does
/// not support: `(key, why)`. A value saved before and since unsupported is
/// not refused again here; it is substituted at launch.
pub fn refused_efforts(
    before: &crate::config::Config,
    after: &crate::config::Config,
) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (name, provider) in &after.providers {
        let listed = merged_union(
            name,
            &Provider {
                models: Vec::new(),
                models_defaulted: false,
                ..provider.clone()
            },
        );
        for (i, m) in provider.models.iter().enumerate() {
            let Some(effort) = m.reasoning_effort.as_deref() else {
                continue;
            };
            let was = before
                .providers
                .get(name)
                .and_then(|p| p.models.iter().find(|b| b.id == m.id))
                .and_then(|b| b.reasoning_effort.as_deref());
            if was == Some(effort) {
                continue;
            }
            if let Some(why) = listed
                .iter()
                .find(|l| l.id == m.id)
                .and_then(|known| unsupported_effort(known, effort))
            {
                out.push((
                    format!("providers.{name}.models[{i}].reasoning_effort"),
                    why,
                ));
            }
        }
    }
    out
}

/// The effort a harness is launched with for `m`: the one set, else the
/// provider's default. A set one the provider no longer supports becomes the
/// highest supported at or below it, else the lowest supported; the second
/// value says what was substituted, for the node to log.
pub fn launch_effort(m: &ModelDecl) -> (Option<String>, Option<String>) {
    let Some(set) = m.reasoning_effort.as_deref() else {
        return (m.default_effort.clone(), None);
    };
    if m.efforts.is_empty() || m.efforts.iter().any(|e| e == set) {
        return (Some(set.to_string()), None);
    }
    let mut supported: Vec<&String> = m.efforts.iter().collect();
    supported.sort_by_key(|e| rank(e));
    let chosen = supported
        .iter()
        .rev()
        .find(|e| rank(e) <= rank(set))
        .or_else(|| supported.first())
        .map(|e| e.to_string());
    let note = chosen.as_ref().map(|c| {
        format!(
            "model `{}`: reasoning_effort `{set}` is no longer supported; launched with `{c}`",
            m.id
        )
    });
    (chosen, note)
}

// ---- parsing ----

/// One page of an Anthropic-shaped `GET /v1/models`: the active models,
/// and deprecated ones (marked with their retirement), and the id to ask
/// after when there is more.
pub fn parse_anthropic(page: &Value) -> (Vec<Discovered>, Option<String>) {
    let models = page["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| {
            matches!(
                m["lifecycle"].as_str(),
                None | Some("active") | Some("deprecated")
            )
        })
        .filter_map(|m| {
            let id = m["id"].as_str()?.to_string();
            let effort = &m["capabilities"]["effort"];
            let efforts = REASONING_EFFORTS
                .iter()
                .filter(|level| effort[**level]["supported"].as_bool() == Some(true))
                .map(|level| level.to_string())
                .collect();
            Some(Discovered {
                id,
                name: m["display_name"].as_str().unwrap_or_default().to_string(),
                context: m["max_input_tokens"].as_u64(),
                efforts,
                default_effort: None,
                parallel_tools: Some(true),
                deprecated_at: m["deprecated_at"].as_str().map(str::to_string),
                embedding: false,
                retires_at: m["retires_at"].as_str().map(str::to_string),
            })
        })
        .collect();
    let next = (page["has_more"].as_bool() == Some(true))
        .then(|| page["last_id"].as_str().map(str::to_string))
        .flatten();
    (models, next)
}

/// Codex's `GET models`: the listed models the API serves. Everything else
/// each entry carries (`base_instructions`, some 18K characters a model) is
/// dropped here and never stored.
///
/// A reasoning level outside [`REASONING_EFFORTS`] is left out: the entries
/// also list modes the Codex client builds itself (`ultra`, `persistent`),
/// which the API refuses as a `reasoning.effort` (400 "Invalid value").
pub fn parse_codex(body: &Value) -> Vec<Discovered> {
    body["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| {
            m["visibility"].as_str() == Some("list")
                && m["supported_in_api"].as_bool() == Some(true)
        })
        .filter_map(|m| {
            Some(Discovered {
                id: m["slug"].as_str()?.to_string(),
                name: m["display_name"].as_str().unwrap_or_default().to_string(),
                context: m["context_window"].as_u64(),
                efforts: m["supported_reasoning_levels"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|l| l["effort"].as_str())
                    .filter(|effort| REASONING_EFFORTS.contains(effort))
                    .map(str::to_string)
                    .collect(),
                default_effort: m["default_reasoning_level"]
                    .as_str()
                    .filter(|effort| REASONING_EFFORTS.contains(effort))
                    .map(str::to_string),
                parallel_tools: m["supports_parallel_tool_calls"].as_bool(),
                deprecated_at: None,
                retires_at: None,
                embedding: false,
            })
        })
        .collect()
}

/// An OpenAI-shaped `GET /v1/models`, read by what each entry carries:
/// llama.cpp's router entries for the window it runs with (never the
/// trained maximum alone), vLLM's `max_model_len`, a generic
/// `context_length`, else the id only. Embedding models are marked. The node never asks llama.cpp's per-model `/props`, which would load
/// the model and evict the resident one.
pub fn parse_openai(body: &Value) -> Vec<Discovered> {
    body["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| {
            Some(Discovered {
                id: m["id"].as_str()?.to_string(),
                context: openai_context(m),
                embedding: embedding(m),
                ..Default::default()
            })
        })
        .collect()
}

fn llamacpp(m: &Value) -> bool {
    m["owned_by"].as_str() == Some("llamacpp") || m["status"].is_object()
}

fn args(m: &Value) -> Vec<&str> {
    m["status"]["args"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

/// Whether the entry is an embedding model: llama.cpp's by the flag it runs
/// with, or its alias, and OpenAI's own by name, since its list says nothing
/// else of them.
fn embedding(m: &Value) -> bool {
    let flagged = args(m)
        .iter()
        .any(|a| matches!(*a, "--embeddings" | "--embedding"));
    let named = m["id"]
        .as_str()
        .is_some_and(|id| id.starts_with("text-embedding-"));
    (llamacpp(m) && flagged) || named
}

fn openai_context(m: &Value) -> Option<u64> {
    if llamacpp(m) {
        let args = args(m);
        let flag = args
            .iter()
            .position(|a| *a == "--ctx-size" || *a == "-c")
            .and_then(|i| args.get(i + 1))
            .and_then(|v| v.parse().ok());
        let preset = m["status"]["preset"].as_str().and_then(|preset| {
            preset.lines().find_map(|line| {
                let (key, value) = line.split_once('=')?;
                (key.trim() == "ctx-size")
                    .then(|| value.trim().parse().ok())
                    .flatten()
            })
        });
        return flag
            .or(preset)
            .or_else(|| m["meta"]["n_ctx"].as_u64())
            .or_else(|| m["context_length"].as_u64());
    }
    m["max_model_len"]
        .as_u64()
        .or_else(|| m["context_length"].as_u64())
}

// ---- fetching ----

/// The calls that list `shape`'s models, as `(path under the provider,
/// query)`; the Anthropic one is paged.
fn list_path(shape: &str) -> Option<&'static str> {
    match shape {
        crate::config::SHAPE_ANTHROPIC => Some("v1/models"),
        crate::config::SHAPE_OPENAI_CODEX => Some("models"),
        crate::config::SHAPE_OPENAI => Some("v1/models"),
        _ => None,
    }
}

/// Fetch `name`'s list through `get`, which sends one `GET` to the node's
/// own gateway (path under the provider, with its query) and answers the
/// status and body.
pub async fn fetch<F, Fut>(shape: &str, get: F) -> Result<Vec<Discovered>, String>
where
    F: Fn(String) -> Fut,
    Fut: std::future::Future<Output = Result<(u16, Vec<u8>), String>>,
{
    let path = list_path(shape).ok_or_else(|| format!("no model list for shape `{shape}`"))?;
    let json = |status: u16, body: Vec<u8>| -> Result<Value, String> {
        if !(200..300).contains(&status) {
            let text = String::from_utf8_lossy(&body);
            let text: String = text.chars().take(300).collect();
            return Err(format!("the provider answered {status}: {}", text.trim()));
        }
        serde_json::from_slice(&body).map_err(|e| format!("the model list is not JSON: {e}"))
    };
    match shape {
        crate::config::SHAPE_ANTHROPIC => {
            let mut all = Vec::new();
            let mut after: Option<String> = None;
            // Bounded, so a provider that always says there is more cannot
            // hold the refresh forever.
            for _ in 0..50 {
                let query = match &after {
                    Some(id) => format!("{path}?limit=1000&after_id={}", urlencoding(id)),
                    None => format!("{path}?limit=1000"),
                };
                let (status, body) = get(query).await?;
                let (models, next) = parse_anthropic(&json(status, body)?);
                all.extend(models);
                match next {
                    Some(id) => after = Some(id),
                    None => return Ok(all),
                }
            }
            Ok(all)
        }
        crate::config::SHAPE_OPENAI_CODEX => {
            let (status, body) =
                get(format!("{path}?client_version={CODEX_CLIENT_VERSION}")).await?;
            Ok(parse_codex(&json(status, body)?))
        }
        _ => {
            let (status, body) = get(path.to_string()).await?;
            Ok(parse_openai(&json(status, body)?))
        }
    }
}

fn urlencoding(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes()).collect()
}

/// What one fetch makes of a provider's kept catalogue: the new list on
/// success, else the last good one with the failure beside it.
pub fn settle(
    previous: Option<Catalogue>,
    fetched: Result<Vec<Discovered>, String>,
    now_ms: i64,
) -> Catalogue {
    match fetched {
        Ok(models) => Catalogue {
            models,
            fetched_ms: Some(now_ms),
            error: None,
            error_ms: None,
        },
        Err(error) => {
            let mut kept = previous.unwrap_or_default();
            kept.error = Some(error);
            kept.error_ms = Some(now_ms);
            kept
        }
    }
}

// ---- removed keys ----

/// The model keys #1318 removed: read by nothing.
pub const REMOVED_MODEL_KEYS: &[&str] = &["output", "reasoning", "attachment"];

/// `text` with `output`, `reasoning` and `attachment` taken off every
/// `[[providers.*.models]]` entry, comments and layout kept, and the keys
/// removed (`providers.X.models[i].output`); None when it names none, or
/// does not parse.
pub fn strip_removed_keys(text: &str) -> Option<(String, Vec<String>)> {
    let mut doc: toml_edit::DocumentMut = text.parse().ok()?;
    let mut removed = Vec::new();
    let providers = doc.get_mut("providers")?.as_table_like_mut()?;
    for (name, provider) in providers.iter_mut() {
        let Some(models) = provider
            .as_table_like_mut()
            .and_then(|p| p.get_mut("models"))
        else {
            continue;
        };
        let mut strip = |i: usize, table: &mut dyn toml_edit::TableLike| {
            for key in REMOVED_MODEL_KEYS {
                if table.remove(key).is_some() {
                    removed.push(format!("providers.{name}.models[{i}].{key}"));
                }
            }
        };
        if let Some(array) = models.as_array_of_tables_mut() {
            for (i, table) in array.iter_mut().enumerate() {
                strip(i, table);
            }
        } else if let Some(array) = models.as_array_mut() {
            for (i, value) in array.iter_mut().enumerate() {
                if let Some(table) = value.as_inline_table_mut() {
                    strip(i, table);
                }
            }
        }
    }
    (!removed.is_empty()).then(|| (doc.to_string(), removed))
}

/// [`strip_removed_keys`] on the file at `path`, written back with the
/// original kept as `node.toml.pre-models` and each removed key logged.
/// Returns the text the node loads either way.
pub fn strip_removed_keys_file(path: &std::path::Path, text: String) -> String {
    let Some((stripped, removed)) = strip_removed_keys(&text) else {
        return text;
    };
    let backup = crate::config::config_backup_path(path, "models");
    let written = (|| {
        if !backup.exists() {
            std::fs::copy(path, &backup)?;
        }
        std::fs::write(path, &stripped)
    })();
    for key in &removed {
        tracing::warn!(key, "node.toml: removed a model key nothing reads (#1318)");
    }
    if let Err(error) = written {
        tracing::warn!(
            path = %path.display(),
            %error,
            "node.toml names model keys nothing reads; they are ignored, but the file could not be rewritten"
        );
    }
    stripped
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture(name: &str) -> Value {
        let path = format!(
            "{}/tests/fixtures/catalogue/{name}",
            env!("CARGO_MANIFEST_DIR")
        );
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    #[test]
    fn anthropic_lists_active_and_deprecated_models_with_their_efforts() {
        let (models, next) = parse_anthropic(&fixture("anthropic.json"));
        assert_eq!(next, None);
        let ids: Vec<_> = models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["claude-fable-5-2", "claude-old-4"]);
        let fable = &models[0];
        assert_eq!(fable.name, "Claude Fable 5.2");
        assert_eq!(fable.context, Some(1_000_000));
        assert_eq!(fable.efforts, ["low", "medium", "high", "xhigh", "max"]);
        assert_eq!(fable.parallel_tools, Some(true));
        assert_eq!(
            models[1].retires_at.as_deref(),
            Some("2027-01-22T20:00:00Z")
        );
    }

    #[test]
    fn codex_lists_what_it_shows_with_the_window_it_runs() {
        let models = parse_codex(&fixture("codex.json"));
        assert_eq!(models.len(), 1, "hidden and API-less models are left out");
        let luna = &models[0];
        assert_eq!(luna.id, "gpt-6-luna");
        assert_eq!(
            luna.context,
            Some(272_000),
            "context_window, not max_context_window"
        );
        assert_eq!(luna.default_effort.as_deref(), Some("medium"));
        assert_eq!(
            luna.efforts,
            ["low", "medium", "high", "xhigh", "max"],
            "ultra and persistent are Codex client modes the API refuses as an effort"
        );
        assert_eq!(luna.parallel_tools, Some(true));
        let stored = serde_json::to_string(&models).unwrap();
        assert!(!stored.contains("base_instructions") && !stored.contains("You are"));
    }

    #[test]
    fn llamacpp_reads_the_window_it_runs_and_marks_embeddings() {
        let models = parse_openai(&fixture("llamacpp.json"));
        let (embeds, chats): (Vec<_>, Vec<_>) = models.iter().partition(|m| m.embedding);
        let ids: Vec<_> = embeds.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["Qwen/Qwen3-Embedding-0.6B-GGUF:F16"]);
        let got: Vec<_> = chats.iter().map(|m| (m.id.as_str(), m.context)).collect();
        assert_eq!(
            got,
            [
                ("meta-models/Muse-Glimmer-30B-GGUF:Q4_K_XL", Some(131_072)),
                ("unsloth/Qwen3-Coder-Next-GGUF:Q4_K_XL", Some(65_536)),
                ("preset-only", Some(16_384)),
            ]
        );
    }

    #[test]
    fn vllm_and_ids_only_lists_read_what_they_carry() {
        let vllm = parse_openai(&fixture("vllm.json"));
        assert_eq!(vllm[0].context, Some(32_768));
        let bare = parse_openai(&fixture("ids-only.json"));
        assert_eq!(
            bare.iter()
                .map(|m| (m.id.as_str(), m.context))
                .collect::<Vec<_>>(),
            [("a", None), ("b", None)]
        );
    }

    #[tokio::test]
    async fn anthropic_pages_until_there_is_no_more() {
        let asked = std::sync::Mutex::new(Vec::new());
        let got = fetch(crate::config::SHAPE_ANTHROPIC, |path| {
            asked.lock().unwrap().push(path.clone());
            async move {
                let page = match path.contains("after_id") {
                    false => json!({"data": [{"id": "a", "lifecycle": "active"}], "has_more": true, "last_id": "a"}),
                    true => json!({"data": [{"id": "b", "lifecycle": "active"}], "has_more": false, "last_id": "b"}),
                };
                Ok((200, serde_json::to_vec(&page).unwrap()))
            }
        })
        .await
        .unwrap();
        assert_eq!(
            got.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            ["a", "b"]
        );
        assert_eq!(
            *asked.lock().unwrap(),
            ["v1/models?limit=1000", "v1/models?limit=1000&after_id=a"]
        );
    }

    #[tokio::test]
    async fn codex_is_asked_with_a_client_version_above_any_release() {
        let got = fetch(crate::config::SHAPE_OPENAI_CODEX, |path| async move {
            assert_eq!(path, "models?client_version=99.0.0");
            Ok((401, b"no".to_vec()))
        })
        .await;
        assert_eq!(got.unwrap_err(), "the provider answered 401: no");
    }

    fn discovered(id: &str) -> Discovered {
        Discovered {
            id: id.into(),
            name: id.to_uppercase(),
            context: Some(100),
            efforts: vec!["low".into(), "medium".into(), "high".into()],
            default_effort: Some("medium".into()),
            parallel_tools: Some(true),
            ..Default::default()
        }
    }

    fn catalogue(models: Vec<Discovered>) -> Catalogue {
        Catalogue {
            models,
            fetched_ms: Some(1),
            ..Default::default()
        }
    }

    fn provider(models: Vec<ModelDecl>) -> Provider {
        Provider {
            models,
            ..Default::default()
        }
    }

    /// A sign-in of `provider` serving `channels` on node-a.
    fn sign_in(provider: &str, channels: &[&str]) -> crate::broker::Credential {
        let mut cred = crate::broker::Credential {
            kind: crate::broker::KIND_API_KEY.into(),
            provider: Some(provider.into()),
            channels: channels.iter().map(|c| c.to_string()).collect(),
            nodes: vec!["node-a".into()],
            grant_origin: Some("node-a".into()),
            ..Default::default()
        };
        cred.env.insert("API_KEY".into(), "k".into());
        cred
    }

    /// Each sign-in keeps its own list; a channel is offered the list of
    /// the sign-in serving it, with the declared overrides over each (#1523).
    #[test]
    fn each_sign_in_lists_its_own_models_for_its_channels() {
        let name = "per-sign-in-test";
        let mut broker = crate::broker::Broker::default();
        broker.put(name, sign_in(name, &["personal"]));
        broker.put(&format!("{name}@work"), sign_in(name, &["work"]));
        let mut p = provider(vec![ModelDecl {
            id: "luna".into(),
            name: "Luna (mine)".into(),
            ..Default::default()
        }]);
        p.credential = name.into();
        p.discover = true;

        // Never fetched: the declared models, and nothing is checked.
        assert_eq!(
            merged_for_channel(&broker, name, &p, "work", "node-a")[0].id,
            "luna"
        );
        assert_eq!(
            offered_on_channel(&broker, name, &p, "work", "node-a"),
            None
        );

        set(name, name, catalogue(vec![discovered("luna")]));
        set(
            name,
            &format!("{name}@work"),
            catalogue(vec![discovered("sol"), discovered("luna")]),
        );
        let ids = |channel: &str| {
            merged_for_channel(&broker, name, &p, channel, "node-a")
                .into_iter()
                .map(|m| (m.id, m.name))
                .collect::<Vec<_>>()
        };
        assert_eq!(ids("personal"), [("luna".into(), "Luna (mine)".into())]);
        assert_eq!(
            ids("work"),
            [
                ("sol".into(), "SOL".into()),
                ("luna".into(), "Luna (mine)".into())
            ]
        );
        assert_eq!(
            offered_on_channel(&broker, name, &p, "personal", "node-a"),
            Some(vec!["luna".to_string()])
        );
        // The node-wide list is every sign-in's, each id once.
        let union: Vec<_> = merged_union(name, &p).into_iter().map(|m| m.id).collect();
        assert_eq!(union, ["luna", "sol"]);
        // Discovery off: nothing listed is checked.
        p.discover = false;
        assert_eq!(
            offered_on_channel(&broker, name, &p, "personal", "node-a"),
            None
        );
        forget(name, name);
        forget(name, &format!("{name}@work"));
    }

    /// A list an older build kept per provider is attributed to the sign-in
    /// that would have fetched it, kept under it, and the old row dropped;
    /// one with no sign-in to give it to waits for a later start.
    #[test]
    fn a_list_kept_per_provider_moves_under_its_sign_in_at_load() {
        let store = crate::store::Store::open_in_memory().unwrap();
        let listed = catalogue(vec![discovered("kept")]);
        store.put_provider_catalogue("legacy-a", &listed).unwrap();
        store.put_provider_catalogue("legacy-b", &listed).unwrap();
        load(&store, |provider| {
            (provider == "legacy-a").then(|| "legacy-a@work".to_string())
        });
        assert_eq!(get("legacy-a", "legacy-a@work"), Some(listed.clone()));
        assert_eq!(
            store.sign_in_catalogues().unwrap()[&("legacy-a".into(), "legacy-a@work".into())],
            listed
        );
        let left = store.provider_catalogues().unwrap();
        assert!(!left.contains_key("legacy-a"), "{left:?}");
        assert!(left.contains_key("legacy-b"), "no sign-in yet: kept");
        assert!(of_provider("legacy-b").is_empty());
        forget("legacy-a", "legacy-a@work");
    }

    #[test]
    fn declared_entries_override_add_and_hide() {
        let cat = catalogue(vec![discovered("a"), discovered("b"), discovered("c")]);
        let p = provider(vec![
            ModelDecl {
                id: "a".into(),
                context: 50,
                ..Default::default()
            },
            ModelDecl {
                id: "b".into(),
                hidden: true,
                ..Default::default()
            },
            ModelDecl {
                id: "extra".into(),
                name: "Extra".into(),
                ..Default::default()
            },
        ]);
        let merged = merge(&p, Some(&cat), 0);
        let got: Vec<_> = merged
            .iter()
            .map(|m| (m.id.as_str(), m.name.as_str(), m.context))
            .collect();
        assert_eq!(
            got,
            [("a", "A", 50), ("c", "C", 100), ("extra", "Extra", 0)]
        );
        assert_eq!(
            merged[0].efforts.len(),
            3,
            "an override keeps what it does not set"
        );
    }

    #[test]
    fn without_discovery_or_a_fetch_the_declared_models_stand() {
        let cat = catalogue(vec![discovered("a")]);
        let mut p = provider(vec![ModelDecl {
            id: "mine".into(),
            ..Default::default()
        }]);
        p.discover = false;
        assert_eq!(merge(&p, Some(&cat), 0)[0].id, "mine");
        p.discover = true;
        assert_eq!(merge(&p, Some(&Catalogue::default()), 0)[0].id, "mine");
        assert_eq!(merge(&p, None, 0)[0].id, "mine");
        // Built-in defaults are a fallback, not additions to a fetched list.
        p.models_defaulted = true;
        let ids: Vec<_> = merge(&p, Some(&cat), 0).into_iter().map(|m| m.id).collect();
        assert_eq!(ids, ["a"]);
    }

    #[test]
    fn a_retired_model_leaves_the_list() {
        let mut old = discovered("old");
        old.retires_at = Some("2027-01-22T20:00:00Z".into());
        let cat = catalogue(vec![old, discovered("new")]);
        let at = |s: &str| crate::session::exhaustion::rfc3339_ms(s).unwrap();
        let before = at("2027-01-01T00:00:00Z");
        let after = at("2027-02-01T00:00:00Z");
        assert_eq!(merge(&provider(vec![]), Some(&cat), before).len(), 2);
        assert_eq!(merge(&provider(vec![]), Some(&cat), after).len(), 1);
    }

    #[test]
    fn an_effort_is_checked_at_save_and_substituted_at_launch() {
        let mut m = ModelDecl {
            id: "a".into(),
            efforts: vec!["low".into(), "medium".into(), "high".into()],
            default_effort: Some("medium".into()),
            ..Default::default()
        };
        assert!(unsupported_effort(&m, "high").is_none());
        assert_eq!(
            unsupported_effort(&m, "max").unwrap(),
            "model `a` does not support reasoning_effort `max`; it supports low, medium, high"
        );
        assert_eq!(launch_effort(&m), (Some("medium".into()), None));
        m.reasoning_effort = Some("max".into());
        let (effort, note) = launch_effort(&m);
        assert_eq!(effort.as_deref(), Some("high"));
        assert!(note.unwrap().contains("launched with `high`"));
        m.reasoning_effort = Some("minimal".into());
        assert_eq!(launch_effort(&m).0.as_deref(), Some("low"));
    }

    #[test]
    fn a_failed_fetch_keeps_the_last_good_list() {
        let good = settle(None, Ok(vec![discovered("a")]), 10);
        let failed = settle(Some(good.clone()), Err("timed out".into()), 20);
        assert_eq!(failed.models, good.models);
        assert_eq!(failed.fetched_ms, Some(10));
        assert_eq!(failed.error.as_deref(), Some("timed out"));
        let never = settle(None, Err("refused".into()), 20);
        assert!(!never.known());
    }

    #[test]
    fn removed_model_keys_are_stripped_keeping_comments() {
        let text = "# mine\n[providers.x]\nupstream = \"u\"\n\n[[providers.x.models]]\nid = \"m\" # the model\noutput = 10\nreasoning = true\nattachment = true\ncontext = 5\n";
        let (stripped, removed) = strip_removed_keys(text).unwrap();
        assert_eq!(
            removed,
            [
                "providers.x.models[0].output",
                "providers.x.models[0].reasoning",
                "providers.x.models[0].attachment"
            ]
        );
        assert!(stripped.contains("# mine") && stripped.contains("# the model"));
        assert!(stripped.contains("context = 5") && !stripped.contains("output"));
        assert!(strip_removed_keys(&stripped).is_none());
    }

    /// An embedding model is kept, marked, and offered to no session: by what
    /// its provider lists or by what the operator declared (#1670).
    #[test]
    fn embedding_models_are_kept_out_of_the_merged_list() {
        let entry = |id: &str, args: &[&str]| {
            serde_json::json!({
                "id": id, "owned_by": "llamacpp", "status": { "args": args },
            })
        };
        let models = parse_openai(&serde_json::json!({ "data": [
            entry("chat", &["--ctx-size", "4096"]),
            entry("bge", &["--embeddings"]),
            entry("qwen-embed", &["--embedding"]),
            { "id": "text-embedding-3-small" },
            { "id": "declared" },
        ]}));
        let marked = |m: &Discovered| m.embedding.then(|| m.id.clone());
        assert_eq!(
            models.iter().filter_map(marked).collect::<Vec<_>>(),
            ["bge", "qwen-embed", "text-embedding-3-small"]
        );
        let declares = |id: &str| ModelDecl {
            id: id.into(),
            min_similarity: Some(0.3),
            ..Default::default()
        };
        let mut provider = Provider {
            discover: true,
            models: vec![
                declares("declared"),
                declares("unlisted"),
                ModelDecl {
                    id: "bge".into(),
                    name: "BGE".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let catalogue = settle(None, Ok(models), 1);
        let ids = |p: &Provider, c: Option<&Catalogue>| -> Vec<String> {
            merge(p, c, 2).into_iter().map(|m| m.id).collect()
        };
        assert_eq!(ids(&provider, Some(&catalogue)), ["chat"]);
        provider.discover = false;
        assert_eq!(ids(&provider, None), ["bge"], "only what says it embeds");
    }
}
