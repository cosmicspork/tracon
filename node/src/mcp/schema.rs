//! What an operator reviewing a held call is shown and what their edit is
//! checked against before it runs: the tool's own `inputSchema`, known
//! whether or not this node holds the credential the tool needs; how its
//! prose is written; and the arguments that say what the call acts on, which
//! an edit may not change.
//!
//! The validator covers the part of JSON Schema the tool definitions use:
//! `type`, `properties`, `required`, `items`, `enum`, `minimum` and `maximum`.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::OnceLock;

use serde::Serialize;
use serde_json::Value;

use super::{docs, github, gitlab, issues, memory, review, work};

/// Arguments that name the issue, project, repository or change a call acts
/// on, for every tool. Changing one is a different call, which the agent
/// should make.
pub const IDENTIFYING: &[&str] = &["key", "project", "repo", "number", "iid"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FieldError {
    /// Where in the arguments, as `labels[1]` or `parent`; empty for the
    /// arguments as a whole.
    pub field: String,
    pub message: String,
}

impl std::fmt::Display for FieldError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.field.is_empty() {
            f.write_str(&self.message)
        } else {
            write!(f, "{}: {}", self.field, self.message)
        }
    }
}

/// How a held call is laid out for the operator, per tool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Presentation {
    /// `markdown` or `source`: how the page shows the prose fields. `source`
    /// is shown as text and never rendered — what an HTML `doc_write`
    /// carries, which runs only in the preview origin's sandbox.
    pub format: &'static str,
    /// The format the prose fields are written in when it is one a plugin
    /// owns, not the node (`jira_wiki`): the page renders them through the
    /// owner's `tracon/format/convert`, and the source stays one click away.
    pub plugin_format: Option<String>,
    /// The arguments that carry long prose, to render as a document.
    pub prose_fields: Vec<Cow<'static, str>>,
    /// The arguments an edit may not change: [`IDENTIFYING`] and the tool's
    /// own.
    pub locked_fields: Vec<Cow<'static, str>>,
    /// The argument that, when the call carries it, is a list of items each
    /// laid out as its own section, with the prose fields read inside each
    /// item. An edit keeps its items, and what each one acts on.
    pub item_list: Option<Cow<'static, str>>,
}

/// The JSON Schema keyword that names the format a tool's string argument
/// is written in: `markdown`, or a format a plugin owns.
pub const FORMAT_KEYWORD: &str = "x-tracon-format";

/// `(tool, format, prose fields, locked fields beyond IDENTIFYING)`. A
/// format other than `markdown` or `source` is a plugin's
/// ([`Presentation::plugin_format`]), shown as Markdown once converted.
const PRESENTATIONS: &[(&str, &str, &[&str], &[&str])] = &[
    // The node's own Jira tools, gone to the jira-review plugin: their past
    // calls are shown, their wiki markup as the source it is. `issue_create`
    // and `issue_comment` are the forge issue tools' names now (#1307), so a
    // past Jira call of either shows its prose as Markdown.
    ("issue_update", "source", &["description"], &[]),
    // Which forge is the call as much as which project and issue; the
    // operator rewrites what is said.
    (issues::ISSUE_CREATE, "markdown", &["body"], &["provider"]),
    // The hash is the version the edit was written against.
    (
        issues::ISSUE_EDIT,
        "markdown",
        &["body"],
        &["provider", "hash"],
    ),
    (issues::ISSUE_COMMENT, "markdown", &["body"], &["provider"]),
    (issues::ISSUE_CLOSE, "markdown", &["comment"], &["provider"]),
    (
        issues::ISSUE_REOPEN,
        "markdown",
        &["comment"],
        &["provider"],
    ),
    (github::PR_COMMENT, "markdown", &["body"], &[]),
    (github::ISSUE_COMMENT, "markdown", &["body"], &[]),
    (github::PR_REPLY, "markdown", &["body"], &["thread_id"]),
    (gitlab::MR_COMMENT, "markdown", &["body"], &[]),
    (gitlab::MR_REPLY, "markdown", &["body"], &["discussion_id"]),
    // The format is what the body is: Markdown edited into HTML, or back, is
    // a different call.
    (
        docs::DOC_WRITE,
        "markdown",
        &["body"],
        &["slug", "if_hash", "format"],
    ),
    // The page shows the diff the edits make; which document, and which
    // version of it they apply to, is the call. The diff is the node's, made
    // from the edits as asked, so the edits are locked too: an operator's
    // change to them would run edits the page never showed.
    (
        docs::DOC_EDIT,
        "markdown",
        &[],
        &["slug", "if_hash", "edits"],
    ),
    (docs::DOC_DELETE, "markdown", &[], &["slug", "if_hash"]),
    // Which document, which version of it, and which way: archive or
    // restore is the call, not a detail the operator edits.
    (
        docs::DOC_ARCHIVE,
        "markdown",
        &[],
        &["slug", "if_hash", "archived"],
    ),
    (memory::RETAIN, "markdown", &["body"], &["kind"]),
    // Which memory is the call; the operator rewrites its body, not its target.
    (memory::AMEND, "markdown", &["body"], &["id"]),
    // Which item is the call; an edit to it would be a different call.
    (
        work::WORK_UPDATE,
        "markdown",
        &["body"],
        &["id", "worktree"],
    ),
    (work::WORK_DELETE, "markdown", &[], &["id"]),
    (review::SUBMIT_REPORT, "markdown", &["body"], &["report_id"]),
    (super::egress::REQUEST, "markdown", &[], &["host"]),
    // Which URL is the call; the operator may narrow or widen the pattern
    // saving it adds, which must still cover the URL.
    (super::fetch::WEB_FETCH, "markdown", &[], &["url"]),
    (
        super::setup::PROPOSE,
        "markdown",
        &["why", "run_notes"],
        // The session's own account of what blocks it, not the operator's
        // to rewrite; and the repository a harness the operator runs named,
        // which is the call.
        &["blocked", "blocked_on", "repository"],
    ),
    (super::services::START, "markdown", &[], &["name"]),
    // A plugin is installed as published or not: the card's summary is the
    // node's account of the build, shown, and nothing of it is edited.
    (
        crate::store::approvals::PLUGIN_INSTALL_TOOL,
        "markdown",
        &["summary"],
        &[
            "name",
            "repo",
            "version",
            "digest",
            "from_version",
            "summary",
        ],
    ),
    // A plugin's card is its own account of what it will do, decided as it
    // stands: allowing it runs nothing here, so there is nothing to edit.
    (
        crate::store::approvals::PLUGIN_CARD_TOOL,
        "markdown",
        &["summary"],
        &[
            "plugin",
            "version",
            "title",
            "summary",
            "content",
            "requested_for",
        ],
    ),
    // A trial held to build its Dockerfile or build steps builds what the
    // card shows: the steps' recipe is keyed on their egress too.
    (
        super::setup::TRY,
        "markdown",
        &[],
        &[
            "dockerfile",
            "context",
            "image",
            "build",
            "egress",
            "build_source",
            "build_recipe",
            "repository",
        ],
    ),
    // The title says which way the call turns it, ready or back to draft.
    (github::PR_READY, "markdown", &[], &["ready"]),
    (gitlab::MR_READY, "markdown", &[], &["ready"]),
];

/// `(tool, argument)`: the tools that take a list of items in one call.
const ITEM_LISTS: &[(&str, &str)] = &[("issue_create", "issues")];

pub fn presentation(tool: &str) -> Presentation {
    let entry = PRESENTATIONS.iter().find(|(name, ..)| *name == tool);
    let (format, prose, locked) = entry
        .map(|(_, format, prose, locked)| (*format, *prose, *locked))
        .unwrap_or(("markdown", &[], &[]));
    let (format, plugin_format) = match format {
        "markdown" | "source" => (format, None),
        owned => ("markdown", Some(owned.to_string())),
    };
    Presentation {
        format,
        plugin_format,
        prose_fields: prose.iter().copied().map(Cow::Borrowed).collect(),
        locked_fields: IDENTIFYING
            .iter()
            .chain(locked)
            .copied()
            .map(Cow::Borrowed)
            .collect(),
        item_list: ITEM_LISTS
            .iter()
            .find(|(name, _)| *name == tool)
            .map(|(_, list)| Cow::Borrowed(*list)),
    }
}

/// How a plugin's tool is laid out, from the `inputSchema` it listed: its
/// string properties marked [`FORMAT_KEYWORD`] are the prose fields, and an
/// array whose items carry them is the item list. `None` for a tool with no
/// marked property, which gets the generic card. A tool's marked fields name
/// one format; were they to name several, the first is taken.
pub fn plugin_presentation(tool: &str, schema: &Value) -> Option<Presentation> {
    let marked = |properties: &Value| -> Vec<(String, String)> {
        properties
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(name, p)| {
                let format = p.get(FORMAT_KEYWORD)?.as_str()?;
                Some((name.clone(), format.to_string()))
            })
            .collect()
    };
    let properties = &schema["properties"];
    let mut fields = marked(properties);
    let mut item_list = None;
    for (name, p) in properties.as_object().into_iter().flatten() {
        if p["type"] != "array" {
            continue;
        }
        let inner = marked(&p["items"]["properties"]);
        if inner.is_empty() || item_list.is_some() {
            continue;
        }
        item_list = Some(Cow::Owned(name.clone()));
        fields.extend(inner);
    }
    let format = fields.first()?.1.clone();
    if fields.iter().any(|(_, f)| *f != format) {
        tracing::warn!(%tool, %format, "a plugin tool marks its fields in more than one format; the first is taken");
    }
    let mut prose: Vec<Cow<'static, str>> = Vec::new();
    for (name, _) in fields {
        if !prose.iter().any(|p| *p == name) {
            prose.push(Cow::Owned(name));
        }
    }
    // `source` is text shown as written and never rendered: a page's HTML,
    // a file's content. No plugin owns it, so nothing is asked to convert it.
    let (format, plugin_format) = match format.as_str() {
        "markdown" => ("markdown", None),
        "source" => ("source", None),
        _ => ("markdown", Some(format)),
    };
    Some(Presentation {
        format,
        plugin_format,
        prose_fields: prose,
        locked_fields: IDENTIFYING.iter().copied().map(Cow::Borrowed).collect(),
        item_list,
    })
}

/// [`presentation`] for one held call: an HTML `doc_write` body is shown as
/// source. It is a page meant only for the preview origin's sandbox, so the
/// operator's origin never renders it, as Markdown or otherwise.
pub fn presentation_for(tool: &str, args: &Value) -> Presentation {
    let mut shown = presentation(tool);
    if tool == docs::DOC_WRITE && docs::Format::of_args(args).is_ok_and(|f| f == docs::Format::Html)
    {
        shown.format = "source";
    }
    shown
}

/// The input schema of a tool by name.
pub fn input_schema(tool: &str) -> Option<&'static Value> {
    registry().get(tool)
}

/// Every tool the registry knows by name: each one an operator could be
/// asked to decide.
pub fn tool_names() -> impl Iterator<Item = &'static str> {
    registry().keys().map(String::as_str)
}

fn registry() -> &'static HashMap<String, Value> {
    static REGISTRY: OnceLock<HashMap<String, Value>> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        [
            github::definitions(),
            gitlab::definitions(),
            issues::definitions(),
            // Edits are checked against the default kinds: no asked
            // document call takes a kind.
            docs::definitions(&crate::config::default_doc_kinds()),
            memory::definitions(),
            super::operator::definitions(),
            super::egress::definitions(),
            super::fetch::definitions(),
            super::setup::definitions(),
            super::services::definitions_for(&[], "", None),
            super::provider_cli::definitions_for(&[], ""),
            work::definitions(),
            review::definitions(),
            super::check_run::definitions(),
        ]
        .into_iter()
        .flatten()
        .filter_map(|mut d| {
            let name = d.get("name")?.as_str()?.to_string();
            Some((name, d.get_mut("inputSchema")?.take()))
        })
        .collect()
    })
}

/// Why the operator's `edited` arguments cannot replace `original` for
/// `tool`. Only what the operator changed is held against them: a field the
/// agent sent and the operator left alone is the call as it was asked.
pub fn check_edit(tool: &str, original: &Value, edited: &Value) -> Vec<FieldError> {
    let Some(edited_map) = edited.as_object() else {
        return vec![FieldError {
            field: String::new(),
            message: "the arguments must be an object".into(),
        }];
    };
    let shown = presentation(tool);
    let locked = shown.locked_fields;
    let fixed = |field: String| FieldError {
        field,
        message: "names what this call acts on and cannot be edited; reject the call and ask \
                  for a new one instead"
            .into(),
    };
    let locked: Vec<&str> = locked.iter().map(|f| f.as_ref()).collect();
    let mut errors: Vec<FieldError> = locked
        .iter()
        .filter(|name| original.get(**name) != edited_map.get(**name))
        .map(|name| fixed((*name).to_string()))
        .collect();
    if let Some(list) = shown.item_list.as_deref() {
        errors.extend(item_list_edit(list, original, edited, &locked, fixed));
    }
    if let Some(schema) = input_schema(tool) {
        let touched = |field: &str| {
            let top = field.split(['.', '[']).next().unwrap_or(field);
            top.is_empty() || original.get(top) != edited_map.get(top)
        };
        errors.extend(
            validate(schema, edited)
                .into_iter()
                .filter(|e| touched(&e.field) && !locked.contains(&e.field.as_str())),
        );
    }
    errors
}

/// Why an edit of the item list `list` is not the same set: an item added
/// or dropped shifts every `#N` after it, and an item's own target is
/// locked as a single call's is. Changing the rest of an item is an edit.
fn item_list_edit(
    list: &str,
    original: &Value,
    edited: &Value,
    locked: &[&str],
    fixed: impl Fn(String) -> FieldError,
) -> Vec<FieldError> {
    let (Some(before), Some(after)) = (
        original.get(list).and_then(Value::as_array),
        edited.get(list).and_then(Value::as_array),
    ) else {
        return Vec::new();
    };
    if before.len() != after.len() {
        return vec![FieldError {
            field: list.to_string(),
            message: format!(
                "has {} items where the call asked for {}; an item cannot be added or dropped \
                 here, so reject the call and ask for a new one instead",
                after.len(),
                before.len()
            ),
        }];
    }
    before
        .iter()
        .zip(after)
        .enumerate()
        .flat_map(|(i, (was, now))| {
            locked
                .iter()
                .filter(move |name| was.get(**name) != now.get(**name))
                .map(move |name| format!("{list}[{i}].{name}"))
        })
        .map(fixed)
        .collect()
}

/// Every way `value` falls outside `schema`.
pub fn validate(schema: &Value, value: &Value) -> Vec<FieldError> {
    let mut errors = Vec::new();
    check(schema, value, "", &mut errors);
    errors
}

fn check(schema: &Value, value: &Value, path: &str, errors: &mut Vec<FieldError>) {
    let mut fail = |message: String| {
        errors.push(FieldError {
            field: path.to_string(),
            message,
        })
    };
    if let Some(kind) = schema.get("type").and_then(Value::as_str) {
        if !is_type(kind, value) {
            fail(format!("must be {}", describe(kind)));
            return;
        }
    }
    if let Some(n) = value.as_f64() {
        if let Some(min) = schema.get("minimum").and_then(Value::as_f64) {
            if n < min {
                fail(format!("must be at least {min}"));
                return;
            }
        }
        if let Some(max) = schema.get("maximum").and_then(Value::as_f64) {
            if n > max {
                fail(format!("must be at most {max}"));
                return;
            }
        }
    }
    if let Some(options) = schema.get("enum").and_then(Value::as_array) {
        if !options.contains(value) {
            let names: Vec<String> = options.iter().map(Value::to_string).collect();
            fail(format!("must be one of {}", names.join(", ")));
            return;
        }
    }
    match value {
        Value::Object(map) => {
            let required: Vec<&str> = schema
                .get("required")
                .and_then(Value::as_array)
                .map(|r| r.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            for name in &required {
                if map.get(*name).is_none_or(Value::is_null) {
                    errors.push(FieldError {
                        field: join(path, name),
                        message: "is required".into(),
                    });
                }
            }
            if let Some(properties) = schema.get("properties").and_then(Value::as_object) {
                for (name, item) in map {
                    let Some(property) = properties.get(name) else {
                        continue;
                    };
                    // An optional field sent as null is a field left out.
                    if item.is_null() && !required.contains(&name.as_str()) {
                        continue;
                    }
                    check(property, item, &join(path, name), errors);
                }
            }
        }
        Value::Array(items) => {
            if let Some(item_schema) = schema.get("items") {
                for (i, item) in items.iter().enumerate() {
                    check(item_schema, item, &format!("{path}[{i}]"), errors);
                }
            }
        }
        _ => {}
    }
}

fn join(path: &str, name: &str) -> String {
    if path.is_empty() {
        name.to_string()
    } else {
        format!("{path}.{name}")
    }
}

fn is_type(kind: &str, value: &Value) -> bool {
    match kind {
        "string" => value.is_string(),
        "integer" => {
            value.is_i64() || value.is_u64() || value.as_f64().is_some_and(|f| f.fract() == 0.0)
        }
        "number" => value.is_number(),
        "boolean" => value.is_boolean(),
        "array" => value.is_array(),
        "object" => value.is_object(),
        "null" => value.is_null(),
        _ => true,
    }
}

fn describe(kind: &str) -> &str {
    match kind {
        "string" => "text",
        "integer" => "a whole number",
        "number" => "a number",
        "boolean" => "true or false",
        "array" => "a list",
        "object" => "an object",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn every_prose_tool_has_a_schema_without_its_credential() {
        for tool in [
            "pr_comment",
            "github_issue_comment",
            "mr_comment",
            "doc_write",
        ] {
            assert!(input_schema(tool).is_some(), "{tool}");
        }
        for tool in ["retain", "submit_report"] {
            assert!(input_schema(tool).is_some(), "{tool}");
        }
        // A past call of the node's own Jira tools shows its wiki markup as
        // source: no plugin renders a tool the node no longer has.
        let update = presentation("issue_update");
        assert_eq!(update.format, "source");
        assert_eq!(update.plugin_format, None);
        assert_eq!(update.prose_fields, ["description"]);
        assert!(input_schema("issue_update").is_none());
        // The forge issue tools took `issue_create` and `issue_comment`: their
        // prose is Markdown, and which forge is locked with which issue.
        let create = presentation("issue_create");
        assert_eq!(create.format, "markdown");
        assert_eq!(create.prose_fields, ["body"]);
        assert!(create.locked_fields.contains(&"provider".into()));
        assert_eq!(create.item_list.as_deref(), Some("issues"));
        assert!(input_schema("issue_create").is_some());
        assert!(presentation("issue_edit")
            .locked_fields
            .contains(&"hash".into()));
        assert_eq!(presentation("issue_comment").format, "markdown");
        assert_eq!(presentation("mr_comment").plugin_format, None);
        assert_eq!(presentation("mr_comment").format, "markdown");
        let doc = presentation("doc_write");
        assert_eq!(doc.prose_fields, ["body"]);
        assert!(doc.locked_fields.contains(&"slug".into()));
        assert!(doc.locked_fields.contains(&"key".into()));
        assert!(doc.locked_fields.contains(&"format".into()));
        assert!(presentation("doc_delete")
            .locked_fields
            .contains(&"slug".into()));
        assert!(presentation("doc_archive")
            .locked_fields
            .contains(&"archived".into()));
        assert!(presentation("doc_edit")
            .locked_fields
            .contains(&"edits".into()));
        // A held service start has its schema with no catalogue to hand,
        // and the service it starts is what the call acts on.
        let service = input_schema("service_start").unwrap();
        assert_eq!(service["required"], serde_json::json!(["name"]));
        assert!(service["properties"]["name"].get("enum").is_none());
        assert!(presentation("service_start")
            .locked_fields
            .contains(&"name".into()));
        let unknown = presentation("pipeline_run");
        assert_eq!(unknown.format, "markdown");
        assert!(unknown.prose_fields.is_empty());
        assert_eq!(
            unknown.locked_fields,
            IDENTIFYING
                .iter()
                .copied()
                .map(Cow::Borrowed)
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn a_plugin_tool_is_laid_out_from_its_marked_arguments() {
        let schema = serde_json::json!({
            "type": "object",
            "properties": {
                "key": { "type": "string" },
                "summary": { "type": "string" },
                "description": { "type": "string", "x-tracon-format": "jira_wiki" },
                "issues": { "type": "array", "items": { "type": "object", "properties": {
                    "description": { "type": "string", "x-tracon-format": "jira_wiki" },
                }}},
            },
        });
        let shown = plugin_presentation("jira__create", &schema).unwrap();
        assert_eq!(shown.format, "markdown");
        assert_eq!(shown.plugin_format.as_deref(), Some("jira_wiki"));
        assert_eq!(shown.prose_fields, ["description"]);
        assert_eq!(shown.item_list.as_deref(), Some("issues"));
        assert!(shown.locked_fields.contains(&"key".into()));
        // Marked Markdown is rendered by the node itself.
        let markdown = serde_json::json!({ "properties": {
            "body": { "type": "string", "x-tracon-format": "markdown" },
        }});
        let shown = plugin_presentation("x__comment", &markdown).unwrap();
        assert_eq!(shown.plugin_format, None);
        assert_eq!(shown.prose_fields, ["body"]);
        // Marked source is shown as written, never rendered or converted:
        // a page's files (#1416).
        let source = serde_json::json!({ "properties": {
            "files": { "type": "array", "items": { "type": "object", "properties": {
                "path": { "type": "string" },
                "content": { "type": "string", "x-tracon-format": "source" },
            }}},
        }});
        let shown = plugin_presentation("share__publish_bundle", &source).unwrap();
        assert_eq!(
            (shown.format, shown.plugin_format.as_deref()),
            ("source", None)
        );
        assert_eq!(shown.prose_fields, ["content"]);
        assert_eq!(shown.item_list.as_deref(), Some("files"));
        // Nothing marked: the generic card.
        let plain = serde_json::json!({ "properties": { "sql": { "type": "string" } } });
        assert!(plugin_presentation("x__query", &plain).is_none());
    }

    #[test]
    fn an_html_doc_write_body_is_shown_as_source_and_its_format_is_locked() {
        let html = json!({ "slug": "ref-page", "body": "<script>x</script>", "format": "html" });
        assert_eq!(presentation_for("doc_write", &html).format, "source");
        let markdown = json!({ "slug": "ref-page", "body": "# Page" });
        assert_eq!(presentation_for("doc_write", &markdown).format, "markdown");
        assert_eq!(
            presentation_for(
                "doc_write",
                &json!({ "slug": "ref-page", "format": "markdown" })
            )
            .format,
            "markdown"
        );
        let to_html = json!({ "slug": "ref-page", "body": "# Page", "format": "html" });
        assert_eq!(
            check_edit("doc_write", &markdown, &to_html)[0].field,
            "format"
        );
    }

    #[test]
    fn the_subset_in_use_is_checked_with_a_path_to_each_fault() {
        let schema = json!({ "type": "object", "properties": {
            "issues": { "type": "array", "items": { "type": "object", "properties": {
                "summary": { "type": "string" },
                "priority": { "type": "string" },
                "labels": { "type": "array", "items": { "type": "string" } },
            }, "required": ["project", "summary"] } },
        } });
        let schema = &schema;
        let ok = json!({ "issues": [{ "project": "WRK", "summary": "s", "labels": ["a"] }] });
        assert!(validate(schema, &ok).is_empty());
        let bad = json!({ "issues": [
            { "project": "WRK", "labels": ["a", 2], "priority": 3 },
        ] });
        let fields: Vec<String> = validate(schema, &bad)
            .into_iter()
            .map(|e| e.field)
            .collect();
        assert_eq!(
            fields,
            [
                "issues[0].summary",
                "issues[0].labels[1]",
                "issues[0].priority"
            ]
        );
        let schema = input_schema("doc_search").unwrap();
        let errors = validate(schema, &json!({ "query": "q", "kind": "nope" }));
        assert_eq!(errors[0].field, "kind");
        assert!(
            errors[0].message.contains("one of"),
            "{}",
            errors[0].message
        );
        assert!(validate(schema, &json!({ "query": "q", "limit": 3.0 })).is_empty());
        let schema = input_schema("retain").unwrap();
        let errors = validate(
            schema,
            &json!({ "kind": "fact", "body": "b", "confidence": 2 }),
        );
        assert_eq!(errors[0].field, "confidence");
    }

    #[test]
    fn an_edit_is_held_only_to_what_the_operator_changed() {
        let asked = json!({ "kind": "fact", "body": 7 });
        let fixed = json!({ "kind": "fact", "body": 7, "confidence": 0.5 });
        assert!(check_edit("retain", &asked, &fixed).is_empty());
        let broke = json!({ "kind": "fact", "body": 7, "confidence": 2 });
        assert_eq!(check_edit("retain", &asked, &broke)[0].field, "confidence");
    }

    #[test]
    fn an_edit_may_not_change_what_the_call_acts_on() {
        let asked = json!({ "repo": "o/n", "number": 1, "body": "b" });
        let moved = json!({ "repo": "o/n", "number": 2, "body": "b" });
        let errors = check_edit("github_issue_comment", &asked, &moved);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(errors[0].field, "number");
        let dropped = json!({ "body": "b" });
        assert_eq!(
            check_edit("github_issue_comment", &asked, &dropped)[0].field,
            "repo"
        );
        assert_eq!(
            check_edit("github_issue_comment", &asked, &json!("b"))[0].field,
            ""
        );
        let fact = json!({ "kind": "fact", "body": "b" });
        let lesson = json!({ "kind": "lesson", "body": "b" });
        assert_eq!(check_edit("retain", &fact, &lesson)[0].field, "kind");
    }

    #[test]
    fn an_edit_may_not_turn_a_ready_call_into_a_draft_one() {
        let asked = json!({ "repo": "o/n", "number": 8 });
        let back = json!({ "repo": "o/n", "number": 8, "ready": false });
        assert_eq!(check_edit("pr_ready", &asked, &back)[0].field, "ready");
        let asked = json!({ "project": "g/p", "iid": 8, "ready": false });
        let ready = json!({ "project": "g/p", "iid": 8, "ready": true });
        assert_eq!(check_edit("mr_ready", &asked, &ready)[0].field, "ready");
    }

    fn issue_set() -> Value {
        json!({ "issues": [
            { "project": "WRK", "type": "Epic", "summary": "Port the feed" },
            { "project": "WRK", "type": "Story", "summary": "Read it", "parent": "#0" },
        ] })
    }

    #[test]
    fn an_edit_keeps_the_items_of_a_set_and_what_each_acts_on() {
        let asked = issue_set();
        let mut moved = issue_set();
        moved["issues"][1]["project"] = json!("OPS");
        let errors = check_edit("issue_create", &asked, &moved);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(errors[0].field, "issues[1].project");
        let mut dropped = issue_set();
        dropped["issues"].as_array_mut().unwrap().pop();
        let errors = check_edit("issue_create", &asked, &dropped);
        assert_eq!(errors[0].field, "issues");
        assert!(errors[0].message.contains("added or dropped"), "{errors:?}");
    }
}
