//! The in-boundary tools, and nothing else: `read`, `edit`, `write`, `glob`,
//! `grep`, `shell`. Node tools arrive over MCP once there is a node.
//!
//! Where a path may lead depends on the [`Scope`] the run was started with.
//! Standalone, and in any ACP run the node did not say is sandboxed, every
//! path a tool touches is resolved inside the root: this keeps a run from
//! wandering out of its scratch directory, and gives the model a plain
//! refusal rather than a surprise. In a node-managed sandbox the sandbox is
//! the boundary, as it already is for `shell`: the file tools open any path
//! its process can, and mount flags and OS permissions decide.

use std::path::{Component, Path, PathBuf};

use async_trait::async_trait;
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Value};

mod edit;
mod glob;
mod grep;
pub mod mcp;
mod read;
mod shell;
mod write;

pub use edit::Edit;
pub use glob::Glob;
pub use grep::Grep;
pub use read::Read;
pub use shell::Shell;
pub use write::Write;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    pub content: String,
    pub is_error: bool,
}

impl Output {
    pub fn ok(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            is_error: false,
        }
    }

    pub fn error(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            is_error: true,
        }
    }
}

/// How far the file tools reach.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Scope {
    /// Only under the working directory. The default: a standalone run, or
    /// an ACP run nothing says is sandboxed.
    #[default]
    Workspace,
    /// Anywhere the process can reach. Only the node chooses this, when it
    /// launches the agent inside a sandbox it manages: the sandbox, the
    /// node's permission gate and its gateway are the boundary, as they are
    /// for `shell`.
    Sandbox,
}

pub struct Context {
    /// Canonical.
    pub root: PathBuf,
    pub scope: Scope,
}

impl Context {
    pub fn new(root: &Path) -> std::io::Result<Self> {
        Self::scoped(root, Scope::Workspace)
    }

    pub fn scoped(root: &Path, scope: Scope) -> std::io::Result<Self> {
        Ok(Self {
            root: root.canonicalize()?,
            scope,
        })
    }

    /// Resolves a path the model named. A relative path is read from the
    /// working directory. In [`Scope::Workspace`] the result must be inside
    /// the root, or this says why not; absolute paths are accepted when they
    /// are inside it, since models copy them out of shell output. In
    /// [`Scope::Sandbox`] the path is the OS's to judge, symlinks and `..`
    /// included.
    pub fn resolve(&self, path: &str) -> Result<PathBuf, String> {
        let path = path.trim();
        let joined = if Path::new(path).is_absolute() {
            PathBuf::from(path)
        } else {
            self.root.join(path)
        };
        if self.scope == Scope::Sandbox {
            return Ok(joined);
        }
        let mut normal = PathBuf::new();
        for part in joined.components() {
            match part {
                Component::ParentDir => {
                    normal.pop();
                }
                Component::CurDir => {}
                other => normal.push(other),
            }
        }
        // Symlinks are judged by where they lead: canonicalise the deepest
        // part that exists and put the rest back on. A dangling link counts as
        // existing, so it fails to canonicalise rather than being written through.
        let mut existing = normal.as_path();
        let mut rest = Vec::new();
        while existing.symlink_metadata().is_err() {
            match (existing.parent(), existing.file_name()) {
                (Some(parent), Some(name)) => {
                    rest.push(name.to_owned());
                    existing = parent;
                }
                _ => break,
            }
        }
        let mut resolved = existing
            .canonicalize()
            .map_err(|e| format!("{path}: {e}"))?;
        for name in rest.into_iter().rev() {
            resolved.push(name);
        }
        if resolved.starts_with(&self.root) {
            Ok(resolved)
        } else {
            Err(format!(
                "{path} is outside the working directory; paths must stay under it"
            ))
        }
    }

    /// The path as the model should see it: relative to the root.
    pub fn display(&self, path: &Path) -> String {
        let rel = path.strip_prefix(&self.root).unwrap_or(path);
        if rel.as_os_str().is_empty() {
            ".".into()
        } else {
            rel.display().to_string()
        }
    }
}

#[async_trait]
pub trait Tool: Send + Sync {
    fn name(&self) -> &str;
    fn description(&self) -> &str;
    /// JSON Schema for the arguments.
    fn parameters(&self) -> Value;
    async fn run(&self, cx: &Context, input: Value) -> Output;
    /// Whether the schema is this agent's own, so a wire may send it in a
    /// strict form and the tool reads the `null`s that form sends. A node
    /// tool's schema is its server's, and is sent as it came.
    fn own_schema(&self) -> bool {
        true
    }
    /// As `run`, telling `progress` what the call has produced so far while
    /// it runs. Only a tool whose calls take a while says anything.
    async fn run_live(&self, cx: &Context, input: Value, _progress: Progress<'_>) -> Output {
        self.run(cx, input).await
    }
}

/// Where a running call's output so far goes: its recent tail, whole each
/// time.
pub type Progress<'a> = &'a (dyn Fn(&str) + Send + Sync);

/// A field the model may send as `null`, as a strict schema has it send an
/// optional field it leaves out: read as the field's default.
pub(crate) fn null_as_default<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Default + serde::Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

/// Arguments the schema promised but the model did not keep to come back as a
/// tool error naming the problem, so the model can correct the call.
pub fn args<T: DeserializeOwned>(input: Value) -> Result<T, Output> {
    serde_json::from_value(input).map_err(|e| Output::error(format!("invalid arguments: {e}")))
}

pub struct Registry {
    tools: Vec<Box<dyn Tool>>,
}

impl Default for Registry {
    fn default() -> Self {
        Self {
            tools: vec![
                Box::new(Read),
                Box::new(Edit),
                Box::new(Write),
                Box::new(Glob),
                Box::new(Grep),
                Box::new(Shell),
            ],
        }
    }
}

impl Registry {
    pub fn get(&self, name: &str) -> Option<&dyn Tool> {
        self.tools
            .iter()
            .find(|t| t.name() == name)
            .map(|t| t.as_ref())
    }

    /// Adds a tool after the built-in ones: node tools over MCP.
    pub fn add(&mut self, tool: Box<dyn Tool>) {
        self.tools.push(tool);
    }

    pub fn names(&self) -> Vec<&str> {
        self.tools.iter().map(|t| t.name()).collect()
    }

    /// Tool specs in a neutral shape; each encoder wraps them for its wire.
    pub fn specs(&self) -> Vec<Value> {
        self.tools
            .iter()
            .map(|t| {
                json!({
                    "name": t.name(),
                    "description": t.description(),
                    "parameters": t.parameters(),
                    "own_schema": t.own_schema(),
                })
            })
            .collect()
    }

    pub async fn run(&self, cx: &Context, name: &str, input: Value) -> Output {
        self.run_live(cx, name, input, &|_| {}).await
    }

    pub async fn run_live(
        &self,
        cx: &Context,
        name: &str,
        input: Value,
        progress: Progress<'_>,
    ) -> Output {
        let Some(tool) = self.get(name) else {
            return Output::error(format!(
                "unknown tool `{name}`; the tools are: {}",
                self.names().join(", ")
            ));
        };
        if let Value::String(raw) = &input {
            return Output::error(format!(
                "the arguments were not valid JSON: {raw}\nCall {name} again with a JSON object."
            ));
        }
        tool.run_live(cx, input, progress).await
    }
}

/// Files that are binary to the model: a NUL in the first 8 KiB, as git judges.
pub(crate) fn is_binary(bytes: &[u8]) -> bool {
    bytes.iter().take(8192).any(|b| *b == 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_stays_inside_the_root() {
        let dir = tempfile::tempdir().unwrap();
        let cx = Context::new(dir.path()).unwrap();
        std::fs::create_dir(dir.path().join("src")).unwrap();
        assert_eq!(cx.resolve("src/a.rs").unwrap(), cx.root.join("src/a.rs"));
        assert_eq!(cx.resolve("./src/../b").unwrap(), cx.root.join("b"));
        assert_eq!(
            cx.resolve(cx.root.join("new/dir/c").to_str().unwrap())
                .unwrap(),
            cx.root.join("new/dir/c")
        );
        assert!(cx.resolve("../escape").is_err());
        assert!(cx.resolve("src/../../escape").is_err());
        assert!(cx.resolve("/etc/passwd").is_err());
    }

    #[test]
    fn resolve_judges_a_symlink_by_its_target() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let cx = Context::new(dir.path()).unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.path().join("out")).unwrap();
        assert!(cx.resolve("out").is_err());
        assert!(cx.resolve("out/new-file").is_err());
    }

    /// In a node-managed sandbox the file tools reach what the sandbox does
    /// (a delivered handoff, the scratchpad); relative paths still start at
    /// the working directory (#1569).
    #[tokio::test]
    async fn in_a_sandbox_every_file_tool_reaches_outside_the_workspace() {
        let work = tempfile::tempdir().unwrap();
        let handoff = tempfile::tempdir().unwrap();
        let scratch = tempfile::tempdir().unwrap();
        std::fs::write(work.path().join("here.txt"), "here\n").unwrap();
        std::fs::write(handoff.path().join("brief.md"), "# Brief\nthe plan\n").unwrap();
        let cx = Context::scoped(work.path(), Scope::Sandbox).unwrap();
        let brief = handoff.path().join("brief.md");
        let brief = brief.to_str().unwrap();

        let read = Read
            .run(&cx, json!({"path": brief, "offset": 2, "limit": 1}))
            .await;
        assert!(
            !read.is_error && read.content.contains("the plan"),
            "{read:?}"
        );
        assert!(
            !read.content.contains("# Brief"),
            "offset and limit apply: {read:?}"
        );
        let here = Read.run(&cx, json!({"path": "here.txt"})).await;
        assert!(!here.is_error && here.content.contains("here"), "{here:?}");

        let base = handoff.path().to_str().unwrap();
        let globbed = Glob
            .run(&cx, json!({"pattern": "*.md", "path": base}))
            .await;
        assert!(
            !globbed.is_error && globbed.content.contains("brief.md"),
            "{globbed:?}"
        );
        let grepped = Grep
            .run(&cx, json!({"pattern": "the plan", "path": base}))
            .await;
        assert!(
            !grepped.is_error && grepped.content.contains("brief.md"),
            "{grepped:?}"
        );

        let note = scratch.path().join("note.txt");
        let note_s = note.to_str().unwrap();
        let wrote = Write
            .run(&cx, json!({"path": note_s, "content": "one\n"}))
            .await;
        assert!(!wrote.is_error, "{wrote:?}");
        let edited = Edit
            .run(
                &cx,
                json!({"path": note_s, "edits": [
                    {"op": "replace", "start": crate::hashline::anchor(1, "one"), "text": "two"}
                ]}),
            )
            .await;
        assert!(!edited.is_error, "{edited:?}");
        assert_eq!(std::fs::read_to_string(&note).unwrap(), "two\n");

        // The same calls in the default scope stay refused.
        let fenced = Context::new(work.path()).unwrap();
        let refused = Read.run(&fenced, json!({"path": brief})).await;
        assert!(refused.is_error && refused.content.contains("outside the working directory"));
        assert!(
            Write
                .run(&fenced, json!({"path": note_s, "content": ""}))
                .await
                .is_error
        );
    }

    /// What the sandbox mounts read-only stays so: the OS refuses the write
    /// and the file is untouched. (Root ignores file modes, so this is only
    /// checked as another user.)
    #[tokio::test]
    async fn in_a_sandbox_a_read_only_file_is_refused_by_the_os() {
        use std::os::unix::fs::PermissionsExt;
        let work = tempfile::tempdir().unwrap();
        let bundle = tempfile::tempdir().unwrap();
        let brief = bundle.path().join("brief.md");
        std::fs::write(&brief, "kept\n").unwrap();
        std::fs::set_permissions(&brief, std::fs::Permissions::from_mode(0o444)).unwrap();
        std::fs::set_permissions(bundle.path(), std::fs::Permissions::from_mode(0o555)).unwrap();
        let probe = std::fs::OpenOptions::new().write(true).open(&brief);
        if probe.is_ok() {
            std::fs::set_permissions(bundle.path(), std::fs::Permissions::from_mode(0o755))
                .unwrap();
            return;
        }
        let cx = Context::scoped(work.path(), Scope::Sandbox).unwrap();
        let path = brief.to_str().unwrap();
        assert!(
            Write
                .run(&cx, json!({"path": path, "content": "gone\n"}))
                .await
                .is_error
        );
        let edit = json!({"path": path, "edits": [
            {"op": "replace", "start": crate::hashline::anchor(1, "kept"), "text": "gone"}
        ]});
        assert!(Edit.run(&cx, edit).await.is_error);
        assert_eq!(std::fs::read_to_string(&brief).unwrap(), "kept\n");
        std::fs::set_permissions(bundle.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}
