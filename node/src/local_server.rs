//! A model server the operator runs themselves (llama.cpp's server, Ollama,
//! LM Studio): found on this node's own loopback address, or checked at a URL
//! the operator typed, before it is saved as a provider
//! (`POST /api/providers`). Behind the Labs flag `local-server`.
//!
//! The node installs, starts and stops nothing here, and asks nothing until
//! the operator opens the form: one `GET /v1/models` a port, which lists
//! models without loading one.

use std::time::Duration;

use futures_util::StreamExt;
use serde::Serialize;
use serde_json::Value;

use crate::catalogue;

/// The Labs flag the routes and the form ask for.
pub const FLAG: &str = "local-server";

/// The key stored for a server that has none. A provider always names a
/// credential, which is what keeps it to its channels; a server started
/// without a key ignores the one it is sent. The interface writes it and
/// says "no key" for a sign-in holding it
/// (`NO_KEY` in `spa/src/lib/local-server.ts`).
pub const NO_KEY: &str = "tracon-no-key";

/// Where the servers listen unless told otherwise, and the provider name
/// suggested for each. llama.cpp moved from 8080 to 9931; older builds and
/// its Docker examples are still on 8080.
const PORTS: &[(u16, &str)] = &[
    (9931, "llama-cpp"),
    (8080, "llama-cpp"),
    (11434, "ollama"),
    (1234, "lm-studio"),
];

/// How long a port on this machine has to answer.
const LOOK: Duration = Duration::from_secs(1);
/// How long a URL the operator typed has to.
const CHECK: Duration = Duration::from_secs(10);
/// How long a model has to embed one string: it may have to be loaded first.
const EMBED: Duration = Duration::from_secs(60);
/// The most of an answer that is read.
const MAX_BODY: usize = 4 * 1024 * 1024;

/// A model a server lists.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Model {
    pub id: String,
    /// The context it runs with, where the server says.
    pub context: Option<u64>,
}

/// What a server answered.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Server {
    /// The base URL as it is saved ([`normalize`]).
    pub upstream: String,
    /// A name for the provider.
    pub name: String,
    pub models: Vec<Model>,
    /// Embedding models it marks as such, which no session is offered.
    pub embeddings: Vec<String>,
    /// It refuses to list its models without a key, or with the one given.
    pub needs_key: bool,
    /// Why it cannot be saved yet, in the server's words where it had any.
    pub error: Option<String>,
}

/// A provider's base URL as the gateway wants it: the gateway adds `/v1/...`
/// to every path itself, so an address given with it (as Ollama's and
/// OpenRouter's docs do) would be called at `/v1/v1/...`.
pub fn normalize(upstream: &str) -> String {
    let base = upstream.trim().trim_end_matches('/');
    base.strip_suffix("/v1")
        .unwrap_or(base)
        .trim_end_matches('/')
        .to_string()
}

fn suggested(upstream: &str, list: &Value) -> &'static str {
    let from_llamacpp = list["data"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|m| m["owned_by"].as_str() == Some("llamacpp"));
    if from_llamacpp {
        return "llama-cpp";
    }
    let port = reqwest::Url::parse(upstream)
        .ok()
        .and_then(|url| url.port());
    PORTS
        .iter()
        // 8080 is anyone's; only what answers there says it is llama.cpp.
        .find(|(p, _)| Some(*p) == port && *p != 8080)
        .map_or("local", |(_, name)| name)
}

/// Look for servers at the default ports of this machine's loopback address,
/// but for the ports in `own`, which are this node's.
pub async fn look(own: &[u16]) -> Vec<Server> {
    let bases = PORTS
        .iter()
        .filter(|(port, _)| !own.contains(port))
        .map(|(port, _)| format!("http://127.0.0.1:{port}"))
        .collect();
    look_at(bases).await
}

/// What answers as a model server at `bases`, in their order.
async fn look_at(bases: Vec<String>) -> Vec<Server> {
    // This machine's own address, so never by way of a proxy.
    let client = client(LOOK, true);
    let answers = bases.iter().map(|base| ask(&client, base, None));
    futures_util::future::join_all(answers)
        .await
        .into_iter()
        .filter(|server| server.error.is_none() || server.needs_key)
        .collect()
}

/// List the models of the server at `upstream`, a URL the operator typed,
/// with `key` if it wants one. `Err` is a URL that cannot be one.
pub async fn check(upstream: &str, key: Option<&str>) -> Result<Server, String> {
    let base = typed(upstream)?;
    Ok(ask(&client(CHECK, false), &base, key).await)
}

/// Embed one short string with `model` on the server at `upstream`, to say
/// whether it embeds: only llama.cpp marks the models that do. A provider
/// just saved is not in use until the node restarts, so this asks the server
/// itself. `Err` is why not, in the server's words where it had any.
pub async fn embeds(upstream: &str, key: Option<&str>, model: &str) -> Result<(), String> {
    let base = typed(upstream)?;
    let mut request = client(EMBED, false)
        .post(format!("{base}/v1/embeddings"))
        .json(&serde_json::json!({ "model": model, "input": ["tracon"] }));
    if let Some(key) = key {
        request = request.bearer_auth(key);
    }
    let (status, body) = read(request).await?;
    if !(200..300).contains(&status) {
        return Err(said(status, &body));
    }
    let answer: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    match answer["data"][0]["embedding"].as_array() {
        Some(vector) if !vector.is_empty() => Ok(()),
        _ => Err("the server answered, but with no embedding".into()),
    }
}

/// The base of a URL the operator typed, or why it cannot be a server's.
fn typed(upstream: &str) -> Result<String, String> {
    let base = normalize(upstream);
    let url = reqwest::Url::parse(&base).map_err(|e| format!("not a valid URL: {e}"))?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return Err("a server's URL starts with http:// or https://".into());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("put the key in the API key field, not in the URL".into());
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err("a server's URL has no ? or # part".into());
    }
    Ok(base)
}

/// What a server that refused said.
fn said(status: u16, body: &[u8]) -> String {
    let text = String::from_utf8_lossy(body);
    let text: String = text.trim().chars().take(300).collect();
    match text.is_empty() {
        true => format!("the server answered {status}"),
        false => format!("the server answered {status}: {text}"),
    }
}

fn client(timeout: Duration, direct: bool) -> reqwest::Client {
    let builder = reqwest::Client::builder()
        .timeout(timeout)
        .redirect(reqwest::redirect::Policy::none());
    match direct {
        true => builder.no_proxy(),
        false => builder,
    }
    .build()
    .expect("a client with no unusual options")
}

async fn ask(client: &reqwest::Client, base: &str, key: Option<&str>) -> Server {
    let mut server = Server {
        upstream: base.to_string(),
        ..Default::default()
    };
    let (status, body) = match get(client, base, key).await {
        Ok(answer) => answer,
        Err(error) => {
            server.error = Some(error);
            return server;
        }
    };
    let list: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    server.name = suggested(base, &list).into();
    if !(200..300).contains(&status) {
        server.needs_key = matches!(status, 401 | 403);
        server.error = Some(said(status, &body));
        return server;
    }
    // Something else may be on the port, and answer everything with a page
    // or with JSON of its own.
    let listed = list["data"]
        .as_array()
        .filter(|entries| entries.iter().all(|m| m["id"].is_string()));
    if listed.is_none() {
        server.error = Some("what answered there is not a list of models".into());
        return server;
    }
    let (embeddings, models): (Vec<_>, Vec<_>) = catalogue::parse_openai(&list)
        .into_iter()
        .partition(|m| m.embedding);
    server.models = models
        .into_iter()
        .map(|m| Model {
            id: m.id,
            context: m.context,
        })
        .collect();
    server.embeddings = embeddings.into_iter().map(|m| m.id).collect();
    server
}

async fn get(
    client: &reqwest::Client,
    base: &str,
    key: Option<&str>,
) -> Result<(u16, Vec<u8>), String> {
    let mut request = client.get(format!("{base}/v1/models"));
    if let Some(key) = key {
        request = request.bearer_auth(key);
    }
    read(request).await
}

async fn read(request: reqwest::RequestBuilder) -> Result<(u16, Vec<u8>), String> {
    let response = request.send().await.map_err(unreached)?;
    let status = response.status().as_u16();
    let mut body = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        body.extend_from_slice(&chunk.map_err(unreached)?);
        if body.len() > MAX_BODY {
            return Err("what answered there is far larger than it should be".into());
        }
    }
    Ok((status, body))
}

/// Why a request got no answer, down to its cause: `reqwest` alone says only
/// that sending failed.
fn unreached(e: reqwest::Error) -> String {
    if e.is_timeout() {
        return "nothing answered in time".into();
    }
    let mut cause: &dyn std::error::Error = &e;
    while let Some(next) = cause.source() {
        cause = next;
    }
    format!("no answer: {cause}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::{HeaderMap, StatusCode};
    use axum::routing::get as route;
    use axum::{Json, Router};
    use serde_json::json;

    async fn serve(app: Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("http://{addr}")
    }

    fn llamacpp() -> Router {
        Router::new().route(
            "/v1/models",
            route(|| async {
                Json(json!({ "object": "list", "data": [
                    { "id": "qwen", "owned_by": "llamacpp",
                      "status": { "args": ["--ctx-size", "32768"] } },
                    { "id": "nomic", "owned_by": "llamacpp",
                      "status": { "args": ["--embeddings"] } },
                ]}))
            }),
        )
    }

    /// A server started with `--api-key right`.
    fn keyed() -> Router {
        Router::new().route(
            "/v1/models",
            route(|headers: HeaderMap| async move {
                match headers.get("authorization").and_then(|v| v.to_str().ok()) {
                    Some("Bearer right") => (StatusCode::OK, r#"{"data":[{"id":"m"}]}"#),
                    _ => (StatusCode::UNAUTHORIZED, "Invalid API Key"),
                }
            }),
        )
    }

    #[test]
    fn every_way_of_writing_the_address_is_the_same_upstream() {
        for given in [
            "http://host:9931",
            "http://host:9931/",
            "http://host:9931/v1",
            " http://host:9931/v1/ ",
        ] {
            assert_eq!(normalize(given), "http://host:9931", "{given:?}");
        }
        assert_eq!(
            normalize("https://openrouter.ai/api/v1"),
            "https://openrouter.ai/api"
        );
        assert_eq!(normalize("https://host/xv1"), "https://host/xv1");
    }

    #[test]
    fn a_name_is_suggested_from_the_port_or_what_answers() {
        assert_eq!(suggested("http://h:11434", &Value::Null), "ollama");
        assert_eq!(suggested("http://h:1234", &Value::Null), "lm-studio");
        assert_eq!(suggested("http://h:8080", &Value::Null), "local");
        assert_eq!(
            suggested("http://h", &json!({"data": [{"owned_by": "llamacpp"}]})),
            "llama-cpp"
        );
    }

    #[tokio::test]
    async fn only_what_answers_as_a_model_server_is_found() {
        let models = serve(llamacpp()).await;
        let locked = serve(keyed()).await;
        let page = serve(Router::new().fallback(|| async { "<html>hello</html>" })).await;
        let json = serve(Router::new().fallback(|| async { Json(json!({"data": "x"})) })).await;
        let elsewhere = models.clone();
        let redirect = serve(Router::new().fallback(move || async move {
            axum::response::Redirect::temporary(&format!("{elsewhere}/v1/models"))
        }))
        .await;
        let found = look_at(vec![
            page,
            models.clone(),
            json,
            redirect,
            "http://127.0.0.1:1".into(),
            locked.clone(),
        ])
        .await;
        assert_eq!(found.len(), 2, "{found:?}");
        assert_eq!(found[0].upstream, models);
        assert_eq!(found[0].name, "llama-cpp");
        assert_eq!(
            found[0].models,
            [Model {
                id: "qwen".into(),
                context: Some(32768)
            }]
        );
        assert_eq!(found[0].embeddings, ["nomic"]);
        assert_eq!(found[1].upstream, locked);
        assert!(found[1].needs_key);
    }

    #[tokio::test]
    async fn the_nodes_own_ports_are_never_asked() {
        let own: Vec<u16> = PORTS.iter().map(|(port, _)| *port).collect();
        assert_eq!(look(&own).await, []);
    }

    #[tokio::test]
    async fn a_key_is_asked_for_and_a_wrong_one_is_refused_in_the_servers_words() {
        let base = serve(keyed()).await;
        let v1 = format!("{base}/v1");
        let refused = check(&v1, Some("wrong")).await.unwrap();
        assert!(refused.needs_key);
        assert_eq!(
            refused.error.as_deref(),
            Some("the server answered 401: Invalid API Key")
        );
        let ok = check(&v1, Some("right")).await.unwrap();
        assert_eq!(ok.error, None);
        assert_eq!(ok.upstream, base);
        assert_eq!(ok.models.len(), 1);
    }

    #[tokio::test]
    async fn an_address_that_cannot_be_a_server_is_refused_and_a_silent_one_says_why() {
        for bad in [
            "",
            "localhost:9931",
            "ftp://h",
            "http://user:key@h",
            "http://h/?a=b",
        ] {
            assert!(check(bad, None).await.is_err(), "{bad:?}");
        }
        let silent = check("http://127.0.0.1:1", None).await.unwrap();
        assert!(silent.error.unwrap().starts_with("no answer: "));
    }

    #[tokio::test]
    async fn a_model_embeds_or_the_server_says_why_not() {
        let app = Router::new().route(
            "/v1/embeddings",
            axum::routing::post(|headers: HeaderMap, Json(v): Json<Value>| async move {
                if headers.get("authorization").is_none() {
                    return (StatusCode::UNAUTHORIZED, Json(json!("no key")));
                }
                match v["model"].as_str() {
                    Some("embeds") => (
                        StatusCode::OK,
                        Json(json!({ "data": [{ "index": 0, "embedding": [0.1, 0.2] }] })),
                    ),
                    Some("odd") => (StatusCode::OK, Json(json!({ "data": [] }))),
                    _ => (
                        StatusCode::BAD_REQUEST,
                        Json(json!("this model cannot embed")),
                    ),
                }
            }),
        );
        let base = format!("{}/v1", serve(app).await);
        assert_eq!(embeds(&base, Some("k"), "embeds").await, Ok(()));
        for (key, model, why) in [
            (Some("k"), "chat", "cannot embed"),
            (Some("k"), "odd", "no embedding"),
            (None, "embeds", "401"),
        ] {
            let refused = embeds(&base, key, model).await.unwrap_err();
            assert!(refused.contains(why), "{model}: {refused}");
        }
        assert!(embeds("ftp://x", None, "embeds").await.is_err());
    }
}
