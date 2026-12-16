use std::io::Read as _;
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{bail, Context as _};
use clap::Parser;
use serde_json::json;

use tokio_util::sync::CancellationToken;
use tracon_agent::agent::{Agent, Outcome, Totals, Unattended};
use tracon_agent::conversation::{Block, Conversation, Role};
use tracon_agent::crew::Limits;
use tracon_agent::events::Events;
use tracon_agent::prompt::ORIENTATION;
use tracon_agent::providers;
use tracon_agent::server::{self, Settings};
use tracon_agent::subagent::Spawner;
use tracon_agent::tools::{Context, Registry};
use tracon_agent::wire::{openai_chat, openai_responses, Client, Sampling};

/// A standalone run has no node to stop it, so it stops itself.
const STANDALONE_MAX_TURNS: u32 = 20;

/// Tracon's harness for models that are not Claude. By default it serves the
/// node over stdin and stdout (JSON-RPC, the shared ACP vocabulary), asking
/// the node before every tool call. `--standalone` runs one task with no node
/// and no permission gate.
#[derive(Parser)]
#[command(name = "tracon-agent", version)]
struct Cli {
    /// Run one task without a node. There is no permission gate, so the
    /// caller vouches for the directory.
    #[arg(long)]
    standalone: bool,
    /// e.g. http://127.0.0.1:8080/v1. Not needed with `--providers`.
    #[arg(long, env = "TRACON_AGENT_BASE_URL")]
    base_url: Option<String>,
    /// With `--providers`, `provider/model`; otherwise the id the endpoint
    /// knows.
    #[arg(long, env = "TRACON_AGENT_MODEL")]
    model: String,
    /// The node's providers file for this session: the gateway URL, key
    /// variable and context window for `--model`.
    #[arg(long)]
    providers: Option<PathBuf>,
    /// A file holding the bearer token, if the endpoint needs one.
    #[arg(long, env = "TRACON_AGENT_API_KEY_FILE")]
    api_key_file: Option<PathBuf>,
    /// The name of an environment variable holding the bearer token: the
    /// node's per-session key, kept off the command line.
    #[arg(long)]
    api_key_env: Option<String>,
    /// The directory the tools work in; nothing outside it is reachable.
    /// Standalone only: under the node, `session/new` names it.
    #[arg(long, default_value = ".")]
    cwd: PathBuf,
    /// Under the node only: this process runs in a sandbox the node manages,
    /// so the file tools may open any path the sandbox can reach, as `shell`
    /// already can. Without it they stay under the working directory.
    #[arg(long)]
    sandbox_files: bool,
    /// Text appended to the orientation: the node's operator notes.
    #[arg(long)]
    system_prompt_file: Option<PathBuf>,
    /// The model's context window in tokens, reported with usage.
    #[arg(long)]
    context_window: Option<u64>,
    /// Model requests one prompt may make. A standalone run stops at 20
    /// unless told otherwise; under the node there is no limit unless one is
    /// given, since the node's budget, cancel and the operator bound a turn.
    #[arg(long)]
    max_turns: Option<u32>,
    /// Where each session's journal is kept, so `session/load` can carry it
    /// on in a new process. Defaults to `sessions/` beside `--events`; with
    /// neither, sessions live only as long as this process.
    #[arg(long)]
    journal_dir: Option<PathBuf>,
    /// The task. Read from stdin when absent.
    #[arg(long)]
    prompt: Option<String>,
    #[arg(long)]
    temperature: Option<f64>,
    #[arg(long)]
    min_p: Option<f64>,
    /// Ask the chat template not to think (Qwen3's `enable_thinking=false`).
    #[arg(long)]
    no_think: bool,
    /// A reasoning model's effort (`low`, `medium`, `high`, …), on the
    /// Responses wire. The upstream's default when absent.
    #[arg(long)]
    reasoning_effort: Option<String>,
    /// Which API the endpoint speaks: `chat` (Chat Completions) or
    /// `responses`. With `--providers`, the provider's shape decides.
    #[arg(long, value_enum, default_value_t = Wire::Chat)]
    wire: Wire,
    /// Whether several tool calls may come in one response (default: true).
    /// With `--providers`, the node's declaration of the model when absent.
    #[arg(long)]
    parallel_tools: Option<bool>,
    /// Write JSONL events here instead of stderr.
    #[arg(long)]
    events: Option<PathBuf>,
    /// How deep sub-agents may nest: 1 lets the session start them, and
    /// them none of their own.
    #[arg(long, default_value_t = 1)]
    subagent_depth: u32,
    /// Sub-agents working at once; the rest wait for a free place.
    #[arg(long, default_value_t = 4)]
    subagent_parallel: usize,
    /// Model requests a sub-agent's run may make before it is told to wrap
    /// up; at one and a half times this it is stopped.
    #[arg(long, default_value_t = 200)]
    subagent_requests: u32,
    /// Seconds a sub-agent may sit idle before it is parked.
    #[arg(long, default_value_t = 420)]
    subagent_park_secs: u64,
}

#[derive(Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
enum Wire {
    Chat,
    Responses,
}

/// Standalone exit codes: 0 finished, 1 failed, 3 turn limit, 4 context overflow.
#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .init();
    match run(Cli::parse()).await {
        Ok(code) => code,
        Err(e) => {
            eprintln!("tracon-agent: {e:#}");
            ExitCode::from(1)
        }
    }
}

async fn run(mut cli: Cli) -> anyhow::Result<ExitCode> {
    let mut siblings = Vec::new();
    // The node's file is authoritative: an endpoint or key file from the
    // environment (a repository image's) must not redirect the session.
    if let Some(path) = &cli.providers {
        let resolved = providers::resolve(&providers::load(path)?, &cli.model)?;
        cli.base_url = Some(resolved.base_url);
        cli.api_key_env = Some(resolved.key_env);
        cli.api_key_file = None;
        if cli.context_window.is_none() {
            cli.context_window = resolved.context_window;
        }
        // The node's declaration of the model, unless the command line says
        // otherwise.
        cli.parallel_tools = cli.parallel_tools.or(Some(resolved.parallel_tools));
        if cli.reasoning_effort.is_none() {
            cli.reasoning_effort = resolved.reasoning_effort;
        }
        cli.model = resolved.model;
        siblings = resolved.models;
        cli.wire = if resolved.shape == "openai-codex" {
            Wire::Responses
        } else {
            Wire::Chat
        };
    }
    let Some(base_url) = cli.base_url.clone() else {
        bail!("no endpoint: pass --base-url, or --providers with --model provider/model");
    };
    let api_key = match (&cli.api_key_file, &cli.api_key_env) {
        (Some(path), _) => Some(
            std::fs::read_to_string(path)
                .with_context(|| format!("reading {}", path.display()))?
                .trim()
                .to_string(),
        ),
        (None, Some(name)) => {
            Some(std::env::var(name).with_context(|| format!("--api-key-env {name} is not set"))?)
        }
        (None, None) => None,
    };
    let sampling = Sampling {
        temperature: cli.temperature,
        min_p: cli.min_p,
        no_think: cli.no_think,
        reasoning_effort: cli.reasoning_effort.clone(),
    };
    let spawner = Spawner {
        model: cli.model.clone(),
        window: cli.context_window,
        siblings,
        limits: Limits {
            depth: cli.subagent_depth,
            parallel: cli.subagent_parallel.max(1),
            requests: cli.subagent_requests.max(1),
            park_after: std::time::Duration::from_secs(cli.subagent_park_secs),
        },
    };
    let parallel_tools = cli.parallel_tools.unwrap_or(true);
    let client = match cli.wire {
        Wire::Chat => Client::Chat(openai_chat::Client::new(
            &base_url,
            api_key,
            &cli.model,
            sampling,
            parallel_tools,
        )?),
        Wire::Responses => Client::Responses(openai_responses::Client::new(
            &base_url,
            api_key,
            &cli.model,
            sampling,
            parallel_tools,
        )?),
    };
    if cli.standalone && cli.sandbox_files {
        bail!("--sandbox-files is the node's to set when it launches this in a sandbox; a standalone run stays in --cwd");
    }
    if !cli.standalone {
        if cli.prompt.is_some() {
            bail!(
                "--prompt is for --standalone; under the node the task arrives as session/prompt"
            );
        }
        let system_extra = match &cli.system_prompt_file {
            Some(path) => Some(
                std::fs::read_to_string(path)
                    .with_context(|| format!("reading {}", path.display()))?,
            ),
            None => None,
        };
        let journal_dir = cli.journal_dir.or_else(|| {
            cli.events
                .as_ref()
                .and_then(|e| e.parent())
                .map(|dir| dir.join("sessions"))
        });
        // stdout is the protocol: nothing else may write to it.
        server::serve(
            Settings {
                client,
                max_turns: cli.max_turns,
                system_extra,
                context_window: cli.context_window,
                events: cli.events,
                journal_dir,
                spawner: Some(spawner.clone()),
                file_scope: if cli.sandbox_files {
                    tracon_agent::tools::Scope::Sandbox
                } else {
                    tracon_agent::tools::Scope::Workspace
                },
            },
            Box::new(tokio::io::stdin()),
            Box::new(tokio::io::stdout()),
        )
        .await?;
        return Ok(ExitCode::SUCCESS);
    }
    let prompt = match cli.prompt {
        Some(p) => p,
        None => {
            let mut p = String::new();
            std::io::stdin().read_to_string(&mut p)?;
            p
        }
    };
    if prompt.trim().is_empty() {
        bail!("no task given: pass --prompt or write it to stdin");
    }
    let cx = Context::new(&cli.cwd).with_context(|| format!("--cwd {}", cli.cwd.display()))?;
    let events = match &cli.events {
        Some(path) => {
            Events::to_file(path).with_context(|| format!("--events {}", path.display()))?
        }
        None => Events::to_stderr(),
    };
    let tools = Registry::default();
    let max_turns = cli.max_turns.unwrap_or(STANDALONE_MAX_TURNS);
    events.emit(
        "start",
        json!({
            "version": env!("CARGO_PKG_VERSION"),
            "model": cli.model,
            "base_url": base_url,
            "cwd": cx.root,
            "max_turns": max_turns,
            "tools": tools.names(),
        }),
    );
    let mut conv = Conversation::new(ORIENTATION);
    conv.push(Role::User, vec![Block::Text(prompt)]);
    let mut totals = Totals::default();
    let cancel = CancellationToken::new();
    let agent = Agent {
        client: &client,
        tools: &tools,
        cx: &cx,
        events: &events,
        hooks: &Unattended,
        cancel: &cancel,
        journal: None,
        max_turns: Some(max_turns),
        context_window: cli.context_window,
        spawner: Some(&spawner),
        finish: None,
        subagent: None,
        crew: None,
        name: tracon_agent::crew::ROOT,
        depth: 0,
        budget: None,
    };
    let outcome = agent.run(&mut conv, &mut totals).await;
    let (code, end) = match &outcome {
        Ok(o @ Outcome::Returned { value }) => {
            println!("{value}");
            (0, json!(o))
        }
        Ok(o @ Outcome::Finished { text }) => {
            println!("{text}");
            (0, json!(o))
        }
        Ok(o @ Outcome::MaxTurns) => (3, json!(o)),
        Ok(o @ Outcome::ContextOverflow { .. }) => (4, json!(o)),
        Ok(o @ Outcome::Cancelled) => (1, json!(o)),
        Ok(o @ Outcome::Stopped { .. }) => (5, json!(o)),
        Err(e) => (1, json!({"outcome": "error", "message": e.to_string()})),
    };
    let mut end = end;
    end["totals"] = json!(totals);
    events.emit("end", end);
    if let Err(e) = outcome {
        eprintln!("tracon-agent: {e}");
    }
    Ok(ExitCode::from(code))
}
