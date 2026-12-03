//! Forge issues: read, list, create, edit, close, reopen and comment, on
//! GitHub or GitLab, through the channel's forge credential.
//!
//! Reads are decided like the other forge reads. Every write is put to the
//! operator by the shipped policy, as the `pr_*` and `mr_*` writes are, and
//! runs only once allowed. `issue_edit` carries the hash `issue_read` gave
//! of the title and body: it is applied only while the issue still has it,
//! so an edit written against one version never lands on another. What
//! reaches the forge is the text the call names, written for the
//! repository's readers: nothing here adds the node's name or its tools'.
//!
//! The tools name their forge as `submit_review` does, by `provider`
//! (`github` or `gitlab`) and `project` (`owner/name`, or GitLab's project
//! path), both defaulting to the calling session's repository. They reach
//! only what the channel's credential for that forge reaches: a project it
//! cannot read is refused before any card is raised ([`refusal`]).
//!
//! `report_issue` is a separate, narrower tool, for a report about tracon
//! itself, and keeps its own path.

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::CallContext;
use crate::broker::SharedBroker;

pub const ISSUE_READ: &str = "issue_read";
pub const ISSUE_LIST: &str = "issue_list";
pub const ISSUE_CREATE: &str = "issue_create";
pub const ISSUE_EDIT: &str = "issue_edit";
pub const ISSUE_CLOSE: &str = "issue_close";
pub const ISSUE_REOPEN: &str = "issue_reopen";
pub const ISSUE_COMMENT: &str = "issue_comment";

pub const TOOLS: &[&str] = &[
    ISSUE_READ,
    ISSUE_LIST,
    ISSUE_CREATE,
    ISSUE_EDIT,
    ISSUE_CLOSE,
    ISSUE_REOPEN,
    ISSUE_COMMENT,
];

/// The tools that change an issue, each put to the operator by the shipped
/// policy.
pub const WRITES: &[&str] = &[
    ISSUE_CREATE,
    ISSUE_EDIT,
    ISSUE_CLOSE,
    ISSUE_REOPEN,
    ISSUE_COMMENT,
];

/// The most comments `issue_read` returns, newest last.
const COMMENTS_MAX: usize = 100;

/// The most issues one `issue_list` page holds.
const PAGE_MAX: u64 = 50;

const PROVIDER: &str = "github or gitlab. Defaults to the calling session's repository's forge; \
                        required outside a session.";
const PROJECT: &str = "owner/name on GitHub, the project path on GitLab. Defaults to the calling \
                       session's repository; required outside a session.";
const ASKED: &str = "The operator is asked before it is sent. An asked call returns \
                     `awaiting_operator` with an `approval_id` at once, and approval_status \
                     reports the outcome.";

pub fn definitions() -> Vec<Value> {
    let place = |extra: Value| {
        let mut properties = json!({
            "provider": { "type": "string", "enum": ["github", "gitlab"], "description": PROVIDER },
            "project": { "type": "string", "description": PROJECT },
        });
        properties
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().cloned().unwrap_or_default());
        properties
    };
    let number =
        json!({ "type": "integer", "description": "The issue's number (GitLab: its iid)." });
    vec![
        json!({
            "name": ISSUE_READ,
            "description": "Read one forge issue: title, body, state, labels, assignees and its comments, with `hash`, a hash of the title and body that issue_edit takes.",
            "inputSchema": { "type": "object", "properties": place(json!({ "number": number })), "required": ["number"] },
        }),
        json!({
            "name": ISSUE_LIST,
            "description": "List a repository's forge issues, newest first, a page at a time: by state, label and a text search. Pull and merge requests are not listed.",
            "inputSchema": {
                "type": "object",
                "properties": place(json!({
                    "state": { "type": "string", "enum": ["open", "closed", "all"], "description": "Default open." },
                    "labels": { "type": "array", "items": { "type": "string" }, "description": "Issues carrying every one of these." },
                    "search": { "type": "string", "description": "Text in the title or body." },
                    "page": { "type": "integer", "description": "From 1." },
                })),
            },
        }),
        json!({
            "name": ISSUE_CREATE,
            "description": format!("Open a forge issue with a title and body, and optionally labels and assignees. The card shows the text as it will be posted, and the operator may edit it before allowing. For a problem with tracon itself, use report_issue. {ASKED}"),
            "inputSchema": {
                "type": "object",
                "properties": place(json!({
                    "title": { "type": "string" },
                    "body": { "type": "string" },
                    "labels": { "type": "array", "items": { "type": "string" } },
                    "assignees": { "type": "array", "items": { "type": "string" }, "description": "Usernames." },
                })),
                "required": ["title", "body"],
            },
        }),
        json!({
            "name": ISSUE_EDIT,
            "description": format!("Change a forge issue's title, body, labels or assignees. Pass the `hash` issue_read returned: the edit is applied only while the issue still has it, otherwise nothing is sent and you are told to read it again. Labels and assignees given replace the issue's. {ASKED}"),
            "inputSchema": {
                "type": "object",
                "properties": place(json!({
                    "number": number,
                    "hash": { "type": "string", "description": "From issue_read." },
                    "title": { "type": "string" },
                    "body": { "type": "string" },
                    "labels": { "type": "array", "items": { "type": "string" } },
                    "assignees": { "type": "array", "items": { "type": "string" } },
                })),
                "required": ["number", "hash"],
            },
        }),
        json!({
            "name": ISSUE_CLOSE,
            "description": format!("Close a forge issue, with an optional comment posted first and, on GitHub, a reason (completed or not_planned). {ASKED}"),
            "inputSchema": {
                "type": "object",
                "properties": place(json!({
                    "number": number,
                    "comment": { "type": "string" },
                    "reason": { "type": "string", "enum": ["completed", "not_planned"] },
                })),
                "required": ["number"],
            },
        }),
        json!({
            "name": ISSUE_REOPEN,
            "description": format!("Reopen a closed forge issue, with an optional comment posted first. {ASKED}"),
            "inputSchema": {
                "type": "object",
                "properties": place(json!({ "number": number, "comment": { "type": "string" } })),
                "required": ["number"],
            },
        }),
        json!({
            "name": ISSUE_COMMENT,
            "description": format!("Post one comment on a forge issue. Not for pull or merge requests (pr_comment, mr_comment). {ASKED}"),
            "inputSchema": {
                "type": "object",
                "properties": place(json!({ "number": number, "body": { "type": "string" } })),
                "required": ["number", "body"],
            },
        }),
    ]
}

/// A hash of an issue's title and body, as `issue_read` gives it and
/// `issue_edit` takes it back.
pub fn hash(title: &str, body: &str) -> String {
    let mut h = Sha256::new();
    h.update(title.as_bytes());
    h.update([0]);
    h.update(body.as_bytes());
    hex::encode(h.finalize())[..16].to_string()
}

/// Which forge, and how to reach it with the channel's credential.
enum Forge {
    Github {
        api: String,
        token: String,
        repo: String,
    },
    Gitlab {
        project_url: String,
        token: String,
    },
}

fn text<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn number(args: &Value) -> Result<i64, String> {
    args.get("number")
        .and_then(Value::as_i64)
        .filter(|n| *n > 0)
        .ok_or_else(|| "number is required, a positive integer".to_string())
}

fn strings(args: &Value, key: &str) -> Option<Vec<String>> {
    args.get(key).and_then(Value::as_array).map(|items| {
        items
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect()
    })
}

fn forge(broker: &SharedBroker, ctx: &CallContext, args: &Value) -> Result<Forge, String> {
    let project = text(args, "project").ok_or("project is required")?;
    match text(args, "provider") {
        Some("github") => {
            let (token, api) = super::github::endpoint(broker, ctx)?;
            if project.split('/').count() != 2 || project.split('/').any(str::is_empty) {
                return Err("project is owner/name on GitHub".into());
            }
            Ok(Forge::Github {
                api,
                token,
                repo: project.to_string(),
            })
        }
        Some("gitlab") => {
            let (token, project_url) = super::gitlab::project_endpoint(broker, ctx, project)?;
            Ok(Forge::Gitlab { project_url, token })
        }
        Some(other) => Err(format!("provider is github or gitlab, not {other}")),
        None => Err("provider is required: github or gitlab".into()),
    }
}

/// A request to the forge, and what it answered; an error says too whether
/// the request may have reached it (sent, and no answer heard), which a
/// forge's own refusal or a connection never made says it did not.
async fn send_reached(
    http: &reqwest::Client,
    forge: &Forge,
    method: reqwest::Method,
    url: &str,
    body: Option<&Value>,
) -> Result<Value, (String, bool)> {
    let mut request = http.request(method, url);
    request = match forge {
        Forge::Github { token, .. } => request
            .bearer_auth(token)
            .header("accept", "application/vnd.github+json")
            .header("x-github-api-version", "2022-11-28")
            .header("user-agent", crate::forge::USER_AGENT),
        Forge::Gitlab { token, .. } => request.header("PRIVATE-TOKEN", token),
    };
    if let Some(body) = body {
        request = request.json(body);
    }
    let res = request.send().await.map_err(|e| {
        // Refused before it was sent: nothing reached the forge.
        let unsent = e.is_connect() || e.is_builder();
        (format!("forge: {e}"), !unsent)
    })?;
    let status = res.status();
    let v: Value = res.json().await.unwrap_or(Value::Null);
    if !status.is_success() {
        let name = match forge {
            Forge::Github { .. } => "github",
            Forge::Gitlab { .. } => "gitlab",
        };
        let said = v["message"]
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| v["message"].to_string());
        return Err((format!("{name} answered {status}: {said}"), false));
    }
    Ok(v)
}

/// A request to the forge, and what it answered.
async fn send(
    http: &reqwest::Client,
    forge: &Forge,
    method: reqwest::Method,
    url: &str,
    body: Option<&Value>,
) -> Result<Value, String> {
    send_reached(http, forge, method, url, body)
        .await
        .map_err(|(error, _)| error)
}

/// Why a call is refused before its card is raised, if it is: the project
/// is one the channel's credential cannot reach, or (for `issue_edit`) the
/// issue no longer has the hash the call was written against.
pub async fn refusal(
    broker: &SharedBroker,
    http: &reqwest::Client,
    ctx: &CallContext,
    name: &str,
    args: &Value,
) -> Option<String> {
    let forge = match forge(broker, ctx, args) {
        Ok(forge) => forge,
        Err(error) => return Some(error),
    };
    let project = text(args, "project").unwrap_or_default();
    let reach = match &forge {
        Forge::Github { api, repo, .. } => format!("{api}/repos/{repo}"),
        Forge::Gitlab { project_url, .. } => project_url.clone(),
    };
    if let Err(error) = send(http, &forge, reqwest::Method::GET, &reach, None).await {
        return Some(format!(
            "{project} is not a repository the channel's forge credential reaches ({error}); \
             nothing was asked or sent"
        ));
    }
    if name == ISSUE_EDIT {
        return stale(http, &forge, args).await.err();
    }
    None
}

/// `Ok` while the issue still has the hash the edit names.
async fn stale(http: &reqwest::Client, forge: &Forge, args: &Value) -> Result<(), String> {
    let asked = text(args, "hash").ok_or("hash is required: read the issue with issue_read")?;
    let n = number(args)?;
    let issue = read_issue(http, forge, n).await?;
    let now = hash(
        issue["title"].as_str().unwrap_or_default(),
        issue["body"].as_str().unwrap_or_default(),
    );
    if now == asked {
        Ok(())
    } else {
        Err(format!(
            "issue {n} changed since it was read (its hash is now {now}): nothing was sent; \
             read it again with issue_read and write the edit against what it says now"
        ))
    }
}

/// What the approval page compares a held `issue_edit` against: the issue
/// as the forge has it now (`null` when it cannot be read, with `error`
/// saying why), and whether it no longer has the hash the edit was written
/// against, which Allow would meet as a refusal.
pub async fn edit_approval_context(
    broker: &SharedBroker,
    http: &reqwest::Client,
    ctx: &CallContext,
    args: &Value,
) -> Value {
    let read = async {
        let forge = forge(broker, ctx, args)?;
        read_issue(http, &forge, number(args)?).await
    };
    match read.await {
        Ok(issue) => {
            let stale = text(args, "hash").is_some_and(|asked| issue["hash"] != asked);
            json!({
                "issue": {
                    "number": issue["number"],
                    "title": issue["title"],
                    "body": issue["body"],
                    "state": issue["state"],
                    "labels": issue["labels"],
                    "assignees": issue["assignees"],
                    "url": issue["url"],
                    "hash": issue["hash"],
                },
                "stale": stale,
            })
        }
        Err(error) => json!({ "issue": null, "issue_error": error }),
    }
}

pub async fn call(
    broker: &SharedBroker,
    http: &reqwest::Client,
    ctx: &CallContext,
    name: &str,
    args: &Value,
) -> Result<Value, String> {
    let forge = forge(broker, ctx, args)?;
    match name {
        ISSUE_READ => {
            let n = number(args)?;
            let mut issue = read_issue(http, &forge, n).await?;
            issue["comments"] = comments(http, &forge, n).await?;
            Ok(issue)
        }
        ISSUE_LIST => list(http, &forge, args).await,
        ISSUE_CREATE => create(http, &forge, args).await,
        ISSUE_EDIT => {
            // Checked again as it runs: the issue may have moved while the
            // card waited.
            stale(http, &forge, args).await?;
            edit(http, &forge, args).await
        }
        ISSUE_CLOSE | ISSUE_REOPEN => {
            let n = number(args)?;
            // Checked before the comment goes, which could not be taken back.
            if let Some(reason) = text(args, "reason") {
                if !matches!(reason, "completed" | "not_planned") {
                    return Err("reason is completed or not_planned".into());
                }
            }
            let commented = match text(args, "comment") {
                Some(body) => Some(comment(http, &forge, n, body).await?),
                None => None,
            };
            let close = name == ISSUE_CLOSE;
            let changed = set_state(http, &forge, n, close, text(args, "reason")).await;
            match (changed, commented) {
                (Ok(issue), commented) => Ok(json!({
                    "number": n,
                    "state": issue["state"],
                    "url": issue["url"],
                    "comment": commented,
                })),
                // The comment landed and the state change did not: say both,
                // so a retry does not comment twice.
                (Err(error), Some(commented)) => Ok(json!({
                    "number": n,
                    "partial": true,
                    "comment": commented,
                    "error": format!(
                        "the comment was posted, but the issue was not {}: {error}",
                        if close { "closed" } else { "reopened" }
                    ),
                })),
                (Err(error), None) => Err(error),
            }
        }
        ISSUE_COMMENT => {
            let n = number(args)?;
            let body = text(args, "body").ok_or("body is required")?;
            comment(http, &forge, n, body).await
        }
        other => Err(format!("no issue tool {other}")),
    }
}

/// One issue in the shape every tool here answers with.
fn shaped_github(v: &Value) -> Value {
    let names = |list: &Value, key: &str| {
        list.as_array()
            .map(|items| items.iter().map(|i| i[key].clone()).collect::<Vec<_>>())
            .unwrap_or_default()
    };
    let title = v["title"].as_str().unwrap_or_default();
    let body = v["body"].as_str().unwrap_or_default();
    json!({
        "number": v["number"],
        "title": title,
        "body": body,
        "state": v["state"],
        "state_reason": v["state_reason"],
        "labels": names(&v["labels"], "name"),
        "assignees": names(&v["assignees"], "login"),
        "author": v["user"]["login"],
        "created_at": v["created_at"],
        "updated_at": v["updated_at"],
        "url": v["html_url"],
        "hash": hash(title, body),
    })
}

fn shaped_gitlab(v: &Value) -> Value {
    let title = v["title"].as_str().unwrap_or_default();
    let body = v["description"].as_str().unwrap_or_default();
    json!({
        "number": v["iid"],
        "title": title,
        "body": body,
        "state": match v["state"].as_str() {
            Some("opened") => "open",
            Some(other) => other,
            None => "",
        },
        "labels": v["labels"],
        "assignees": v["assignees"]
            .as_array()
            .map(|a| a.iter().map(|x| x["username"].clone()).collect::<Vec<_>>())
            .unwrap_or_default(),
        "author": v["author"]["username"],
        "created_at": v["created_at"],
        "updated_at": v["updated_at"],
        "url": v["web_url"],
        "hash": hash(title, body),
    })
}

async fn read_issue(http: &reqwest::Client, forge: &Forge, n: i64) -> Result<Value, String> {
    match forge {
        Forge::Github { api, repo, .. } => {
            let v = send(
                http,
                forge,
                reqwest::Method::GET,
                &format!("{api}/repos/{repo}/issues/{n}"),
                None,
            )
            .await?;
            if v.get("pull_request").is_some() {
                return Err(format!(
                    "{repo}#{n} is a pull request, not an issue: use pr_status"
                ));
            }
            Ok(shaped_github(&v))
        }
        Forge::Gitlab { project_url, .. } => send(
            http,
            forge,
            reqwest::Method::GET,
            &format!("{project_url}/issues/{n}"),
            None,
        )
        .await
        .map(|v| shaped_gitlab(&v)),
    }
}

async fn comments(http: &reqwest::Client, forge: &Forge, n: i64) -> Result<Value, String> {
    let listed = match forge {
        Forge::Github { api, repo, .. } => send(
            http,
            forge,
            reqwest::Method::GET,
            &format!("{api}/repos/{repo}/issues/{n}/comments?per_page={COMMENTS_MAX}"),
            None,
        )
        .await?
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .map(|c| {
            json!({ "author": c["user"]["login"], "body": c["body"], "created_at": c["created_at"], "url": c["html_url"] })
        })
        .collect::<Vec<_>>(),
        Forge::Gitlab { project_url, .. } => send(
            http,
            forge,
            reqwest::Method::GET,
            &format!(
                "{project_url}/issues/{n}/notes?sort=asc&order_by=created_at&per_page={COMMENTS_MAX}"
            ),
            None,
        )
        .await?
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|note| note["system"] != true)
        .map(|c| json!({ "author": c["author"]["username"], "body": c["body"], "created_at": c["created_at"] }))
        .collect(),
    };
    Ok(Value::from(listed))
}

async fn list(http: &reqwest::Client, forge: &Forge, args: &Value) -> Result<Value, String> {
    let state = text(args, "state").unwrap_or("open");
    if !matches!(state, "open" | "closed" | "all") {
        return Err("state is open, closed or all".into());
    }
    let page = args
        .get("page")
        .and_then(Value::as_u64)
        .filter(|p| *p > 0)
        .unwrap_or(1);
    let labels = strings(args, "labels").unwrap_or_default().join(",");
    let search = text(args, "search");
    let encode = |s: &str| url::form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>();
    let issues: Vec<Value> = match forge {
        Forge::Github { api, repo, .. } => match search {
            // The search API is the only one that searches text.
            Some(words) => {
                let mut q = format!("repo:{repo} is:issue {words}");
                if state != "all" {
                    q.push_str(&format!(" state:{state}"));
                }
                for label in labels.split(',').filter(|l| !l.is_empty()) {
                    q.push_str(&format!(" label:\"{label}\""));
                }
                send(
                    http,
                    forge,
                    reqwest::Method::GET,
                    &format!(
                        "{api}/search/issues?q={}&sort=created&order=desc&per_page={PAGE_MAX}&page={page}",
                        encode(&q)
                    ),
                    None,
                )
                .await?["items"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
                    .iter()
                    .map(shaped_github)
                    .collect()
            }
            None => send(
                http,
                forge,
                reqwest::Method::GET,
                &format!(
                    "{api}/repos/{repo}/issues?state={state}&labels={}&per_page={PAGE_MAX}&page={page}",
                    encode(&labels)
                ),
                None,
            )
            .await?
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .filter(|i| i.get("pull_request").is_none())
            .map(shaped_github)
            .collect(),
        },
        Forge::Gitlab { project_url, .. } => {
            let state = match state {
                "open" => "opened",
                other => other,
            };
            let mut url = format!(
                "{project_url}/issues?state={state}&order_by=created_at&sort=desc&per_page={PAGE_MAX}&page={page}"
            );
            if !labels.is_empty() {
                url.push_str(&format!("&labels={}", encode(&labels)));
            }
            if let Some(words) = search {
                url.push_str(&format!("&search={}", encode(words)));
            }
            send(http, forge, reqwest::Method::GET, &url, None)
                .await?
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .map(shaped_gitlab)
                .collect()
        }
    };
    // A listing carries no comments: issue_read is for one issue whole.
    let full = issues.len() as u64 == PAGE_MAX;
    Ok(json!({
        "issues": issues,
        "page": page,
        "next_page": full.then_some(page + 1),
    }))
}

async fn create(http: &reqwest::Client, forge: &Forge, args: &Value) -> Result<Value, String> {
    create_reached(http, forge, args)
        .await
        .map_err(|(error, _)| error)
}

/// What publishing a `report_issue` draft came to.
#[derive(Debug)]
pub enum Publication {
    /// The issue, as [`ISSUE_CREATE`] answers.
    Created(Value),
    /// Nothing reached the forge: the draft can be published again.
    Refused(String),
    /// The request was sent and no answer heard: the issue may exist.
    Uncertain(String),
}

/// Publish a `report_issue` draft to `project` on GitHub with the
/// channel's credential, through the same code [`ISSUE_CREATE`] runs, so
/// there is one path that writes an issue (#1307).
pub async fn publish_report(
    broker: &SharedBroker,
    http: &reqwest::Client,
    ctx: &CallContext,
    project: &str,
    title: &str,
    body: &str,
) -> Publication {
    let args = json!({ "provider": "github", "project": project, "title": title, "body": body });
    let forge = match forge(broker, ctx, &args) {
        Ok(forge) => forge,
        Err(error) => return Publication::Refused(error),
    };
    match create_reached(http, &forge, &args).await {
        Ok(issue) => Publication::Created(issue),
        Err((error, true)) => Publication::Uncertain(error),
        Err((error, false)) => Publication::Refused(error),
    }
}

async fn create_reached(
    http: &reqwest::Client,
    forge: &Forge,
    args: &Value,
) -> Result<Value, (String, bool)> {
    let title = text(args, "title").ok_or(("title is required".to_string(), false))?;
    let body = args.get("body").and_then(Value::as_str).unwrap_or_default();
    let labels = strings(args, "labels").unwrap_or_default();
    let assignees = strings(args, "assignees").unwrap_or_default();
    match forge {
        Forge::Github { api, repo, .. } => {
            let made = send_reached(
                http,
                forge,
                reqwest::Method::POST,
                &format!("{api}/repos/{repo}/issues"),
                Some(&json!({ "title": title, "body": body })),
            )
            .await?;
            let n = made["number"].as_i64().unwrap_or_default();
            let mut issue = shaped_github(&made);
            // Labels and assignees go on after, each its own request: a
            // failure there is reported with the issue that was made, so a
            // retry does not open a second one.
            let mut failed = Vec::new();
            if !labels.is_empty() {
                if let Err(error) = send(
                    http,
                    forge,
                    reqwest::Method::POST,
                    &format!("{api}/repos/{repo}/issues/{n}/labels"),
                    Some(&json!({ "labels": labels })),
                )
                .await
                {
                    failed.push(format!("labels: {error}"));
                } else {
                    issue["labels"] = json!(labels);
                }
            }
            if !assignees.is_empty() {
                if let Err(error) = send(
                    http,
                    forge,
                    reqwest::Method::POST,
                    &format!("{api}/repos/{repo}/issues/{n}/assignees"),
                    Some(&json!({ "assignees": assignees })),
                )
                .await
                {
                    failed.push(format!("assignees: {error}"));
                } else {
                    issue["assignees"] = json!(assignees);
                }
            }
            if !failed.is_empty() {
                issue["partial"] = json!(true);
                issue["error"] = json!(format!(
                    "the issue was created at {}, but {}; do not create it again",
                    issue["url"].as_str().unwrap_or_default(),
                    failed.join("; ")
                ));
            }
            Ok(issue)
        }
        Forge::Gitlab { project_url, .. } => {
            let mut body_json = json!({ "title": title, "description": body });
            if !labels.is_empty() {
                body_json["labels"] = json!(labels.join(","));
            }
            let made = send_reached(
                http,
                forge,
                reqwest::Method::POST,
                &format!("{project_url}/issues"),
                Some(&body_json),
            )
            .await?;
            let mut issue = shaped_gitlab(&made);
            if !assignees.is_empty() {
                let n = made["iid"].as_i64().unwrap_or_default();
                if let Err(error) = gitlab_assign(http, forge, project_url, n, &assignees).await {
                    issue["partial"] = json!(true);
                    issue["error"] = json!(format!(
                        "the issue was created at {}, but assignees: {error}; do not create it again",
                        issue["url"].as_str().unwrap_or_default()
                    ));
                }
            }
            Ok(issue)
        }
    }
}

/// GitLab assigns by user id, so each username is looked up first.
async fn gitlab_assign(
    http: &reqwest::Client,
    forge: &Forge,
    project_url: &str,
    n: i64,
    usernames: &[String],
) -> Result<(), String> {
    let api = project_url
        .split("/projects/")
        .next()
        .unwrap_or(project_url)
        .to_string();
    let mut ids = Vec::new();
    for name in usernames {
        let found = send(
            http,
            forge,
            reqwest::Method::GET,
            &format!(
                "{api}/users?username={}",
                url::form_urlencoded::byte_serialize(name.as_bytes()).collect::<String>()
            ),
            None,
        )
        .await?;
        let id = found[0]["id"]
            .as_i64()
            .ok_or_else(|| format!("no GitLab user {name}"))?;
        ids.push(id);
    }
    send(
        http,
        forge,
        reqwest::Method::PUT,
        &format!("{project_url}/issues/{n}"),
        Some(&json!({ "assignee_ids": ids })),
    )
    .await
    .map(|_| ())
}

async fn edit(http: &reqwest::Client, forge: &Forge, args: &Value) -> Result<Value, String> {
    let n = number(args)?;
    let title = args.get("title").and_then(Value::as_str);
    let body = args.get("body").and_then(Value::as_str);
    let labels = strings(args, "labels");
    let assignees = strings(args, "assignees");
    if title.is_none() && body.is_none() && labels.is_none() && assignees.is_none() {
        return Err("nothing to change: give a title, body, labels or assignees".into());
    }
    match forge {
        Forge::Github { api, repo, .. } => {
            let mut patch = serde_json::Map::new();
            if let Some(title) = title {
                patch.insert("title".into(), json!(title));
            }
            if let Some(body) = body {
                patch.insert("body".into(), json!(body));
            }
            if let Some(labels) = labels {
                patch.insert("labels".into(), json!(labels));
            }
            if let Some(assignees) = assignees {
                patch.insert("assignees".into(), json!(assignees));
            }
            send(
                http,
                forge,
                reqwest::Method::PATCH,
                &format!("{api}/repos/{repo}/issues/{n}"),
                Some(&Value::Object(patch)),
            )
            .await
            .map(|v| shaped_github(&v))
        }
        Forge::Gitlab { project_url, .. } => {
            let mut patch = serde_json::Map::new();
            if let Some(title) = title {
                patch.insert("title".into(), json!(title));
            }
            if let Some(body) = body {
                patch.insert("description".into(), json!(body));
            }
            if let Some(labels) = &labels {
                patch.insert("labels".into(), json!(labels.join(",")));
            }
            let mut issue = shaped_gitlab(
                &send(
                    http,
                    forge,
                    reqwest::Method::PUT,
                    &format!("{project_url}/issues/{n}"),
                    Some(&Value::Object(patch)),
                )
                .await?,
            );
            if let Some(assignees) = assignees {
                if let Err(error) = gitlab_assign(http, forge, project_url, n, &assignees).await {
                    issue["partial"] = json!(true);
                    issue["error"] = json!(format!("the edit was applied, but assignees: {error}"));
                }
            }
            Ok(issue)
        }
    }
}

async fn comment(
    http: &reqwest::Client,
    forge: &Forge,
    n: i64,
    body: &str,
) -> Result<Value, String> {
    match forge {
        Forge::Github { api, repo, .. } => send(
            http,
            forge,
            reqwest::Method::POST,
            &format!("{api}/repos/{repo}/issues/{n}/comments"),
            Some(&json!({ "body": body })),
        )
        .await
        .map(|v| json!({ "id": v["id"], "url": v["html_url"], "created_at": v["created_at"] })),
        Forge::Gitlab { project_url, .. } => send(
            http,
            forge,
            reqwest::Method::POST,
            &format!("{project_url}/issues/{n}/notes"),
            Some(&json!({ "body": body })),
        )
        .await
        .map(|v| json!({ "id": v["id"], "created_at": v["created_at"] })),
    }
}

async fn set_state(
    http: &reqwest::Client,
    forge: &Forge,
    n: i64,
    close: bool,
    reason: Option<&str>,
) -> Result<Value, String> {
    match forge {
        Forge::Github { api, repo, .. } => {
            let mut patch = json!({ "state": if close { "closed" } else { "open" } });
            if let (true, Some(reason)) = (close, reason) {
                if !matches!(reason, "completed" | "not_planned") {
                    return Err("reason is completed or not_planned".into());
                }
                patch["state_reason"] = json!(reason);
            }
            send(
                http,
                forge,
                reqwest::Method::PATCH,
                &format!("{api}/repos/{repo}/issues/{n}"),
                Some(&patch),
            )
            .await
            .map(|v| shaped_github(&v))
        }
        Forge::Gitlab { project_url, .. } => send(
            http,
            forge,
            reqwest::Method::PUT,
            &format!("{project_url}/issues/{n}"),
            Some(&json!({ "state_event": if close { "close" } else { "reopen" } })),
        )
        .await
        .map(|v| shaped_gitlab(&v)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hash_covers_title_and_body_apart() {
        assert_eq!(hash("a", "b"), hash("a", "b"));
        assert_ne!(hash("a", "b"), hash("a", "c"));
        assert_ne!(hash("ab", ""), hash("a", "b"), "the boundary counts");
        assert_eq!(hash("a", "b").len(), 16);
    }

    #[test]
    fn every_write_is_a_tool_and_reads_are_not_writes() {
        for write in WRITES {
            assert!(TOOLS.contains(write));
        }
        assert!(!WRITES.contains(&ISSUE_READ) && !WRITES.contains(&ISSUE_LIST));
        let named: Vec<_> = definitions()
            .iter()
            .map(|d| d["name"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(named, TOOLS);
        for d in definitions() {
            let props = &d["inputSchema"]["properties"];
            assert!(
                props["provider"].is_object() && props["project"].is_object(),
                "{d}"
            );
        }
    }

    #[test]
    fn an_issue_reads_the_same_from_either_forge() {
        let gh = shaped_github(&json!({
            "number": 4, "title": "t", "body": "b", "state": "open",
            "labels": [{ "name": "bug" }], "assignees": [{ "login": "ann" }],
            "user": { "login": "bo" }, "html_url": "u",
        }));
        let gl = shaped_gitlab(&json!({
            "iid": 4, "title": "t", "description": "b", "state": "opened",
            "labels": ["bug"], "assignees": [{ "username": "ann" }],
            "author": { "username": "bo" }, "web_url": "u",
        }));
        for key in [
            "number",
            "title",
            "body",
            "state",
            "labels",
            "assignees",
            "author",
            "url",
            "hash",
        ] {
            assert_eq!(gh[key], gl[key], "{key}");
        }
        assert_eq!(gh["hash"], hash("t", "b"));
    }
}
