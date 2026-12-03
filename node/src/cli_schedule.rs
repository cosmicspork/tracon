//! `tracon schedule`: one-off and repeating session starts, kept on the
//! node that runs them. A thin client over `/api/schedules`.

use anyhow::Result;
use clap::{Args, Subcommand};
use reqwest::Method;
use serde_json::{json, Value};

use super::{cwd_repo, node_call, node_label, resolve_node, start_repo};

#[derive(Subcommand)]
pub enum ScheduleCommand {
    /// Keep a session start to run later or on a repeat: the flags of
    /// `tracon session start`, plus `--once <TIME>` or `--every <UNIT> --at
    /// <TIME>`.
    Add {
        /// The first prompt; `-` reads it from stdin.
        prompt: String,
        /// Unset: the prompt's first line.
        #[arg(long)]
        name: Option<String>,
        #[arg(long, default_value = "personal")]
        channel: String,
        #[command(flatten)]
        start: StartFlags,
        #[command(flatten)]
        when: WhenFlags,
        #[command(flatten)]
        policy: PolicyFlags,
        /// The node to keep it on and run it (a name, a unique prefix of
        /// its id, or `self`). Unset: the node this command talks to.
        #[arg(long)]
        node: Option<String>,
        /// Print the schedule as the node returned it.
        #[arg(long)]
        json: bool,
    },
    /// Every schedule, with when each fires next and how its last run went.
    List {
        #[arg(long)]
        json: bool,
    },
    /// One schedule and its last runs.
    Show {
        /// Its id, a unique prefix of it, or its name.
        schedule: String,
        #[arg(long)]
        json: bool,
    },
    /// Change a schedule: only what is given changes.
    Edit {
        schedule: String,
        #[arg(long)]
        name: Option<String>,
        /// A new prompt; `-` reads it from stdin.
        #[arg(long)]
        prompt: Option<String>,
        #[arg(long)]
        channel: Option<String>,
        #[command(flatten)]
        start: StartFlags,
        #[command(flatten)]
        when: WhenFlags,
        #[command(flatten)]
        policy: PolicyFlags,
        #[arg(long)]
        json: bool,
    },
    /// Stop it firing until it is resumed.
    Pause { schedule: String },
    /// Fire again from now on; a time missed while paused is not made up.
    Resume { schedule: String },
    /// Start a run now, whatever the rule says.
    Run { schedule: String },
    /// Remove a schedule. The sessions it started are kept.
    Rm { schedule: String },
}

/// What a run starts, as `tracon session start` takes it.
#[derive(Args, Default)]
pub struct StartFlags {
    /// The forge repository (`github.com/owner/name` or a remote URL).
    /// Unset on add: the current directory's Git remote.
    #[arg(long, value_name = "REPO")]
    repo: Option<String>,
    /// Unset: each run gets a new `feat/tracon-…` branch.
    #[arg(long)]
    branch: Option<String>,
    #[arg(long)]
    base: Option<String>,
    /// `provider/model`. Unset: the channel's binding for the phase.
    #[arg(long)]
    model: Option<String>,
    #[arg(long)]
    harness: Option<String>,
    /// A plan run writes a task named after the schedule first.
    #[arg(long, value_parser = ["plan", "execute"])]
    phase: Option<String>,
    /// Each run's token budget.
    #[arg(long, value_name = "TOKENS")]
    budget: Option<i64>,
    #[arg(long, value_name = "RUNTIME", value_parser = ["podman", "apple", "kubernetes", "digitalocean"])]
    runs_on: Option<String>,
}

/// When it fires: once, or every unit at a time.
#[derive(Args, Default)]
pub struct WhenFlags {
    /// Once, at this time: RFC 3339, `YYYY-MM-DD HH:MM` or `HH:MM` (the
    /// next one) in `--tz`.
    #[arg(long, value_name = "TIME", conflicts_with = "every")]
    once: Option<String>,
    /// hour, day, weekday or week.
    #[arg(long, value_name = "UNIT", value_parser = ["hour", "day", "weekday", "week"])]
    every: Option<String>,
    /// `HH:MM`; for `--every hour`, the minute past it (`MM`).
    #[arg(long, value_name = "TIME")]
    at: Option<String>,
    /// The day of a weekly schedule (mon to sun).
    #[arg(long, value_name = "DAY")]
    on: Option<String>,
    /// The time zone its times are in. Unset: this machine's.
    #[arg(long, value_name = "ZONE")]
    tz: Option<String>,
}

/// What to do when a run is still going, and when to give up.
#[derive(Args, Default)]
pub struct PolicyFlags {
    /// When the last run is still going: skip this one (the default), or
    /// start anyway.
    #[arg(long, value_parser = ["skip", "start"])]
    overlap: Option<String>,
    /// Pause after this many failed runs in a row; 0 never pauses.
    #[arg(long, value_name = "N")]
    pause_after: Option<i64>,
    /// Runs keep their sandbox while they wait on you, rather than giving it
    /// back after `[session] unattended_idle_secs`. `--keep-sandbox false`
    /// turns it off again.
    #[arg(long, value_name = "BOOL", num_args = 0..=1, default_missing_value = "true")]
    keep_sandbox: Option<bool>,
}

fn system_zone() -> String {
    jiff::tz::TimeZone::system()
        .iana_name()
        .unwrap_or("UTC")
        .to_string()
}

/// A one-off's time as an instant.
fn once_ms(text: &str, tz: &str) -> Result<i64> {
    let text = text.trim();
    if let Ok(ts) = text.parse::<jiff::Timestamp>() {
        return Ok(ts.as_millisecond());
    }
    let zone =
        jiff::tz::TimeZone::get(tz).map_err(|_| anyhow::anyhow!("`{tz}` is not a time zone"))?;
    if let Ok(dt) = text.replacen(' ', "T", 1).parse::<jiff::civil::DateTime>() {
        return Ok(dt.to_zoned(zone)?.timestamp().as_millisecond());
    }
    if let Ok(t) = text.parse::<jiff::civil::Time>() {
        let now = jiff::Timestamp::now().to_zoned(zone.clone());
        let mut at = now.date().to_datetime(t).to_zoned(zone.clone())?;
        if at.timestamp() <= now.timestamp() {
            at = now.date().tomorrow()?.to_datetime(t).to_zoned(zone)?;
        }
        return Ok(at.timestamp().as_millisecond());
    }
    anyhow::bail!("`{text}` is not a time: give RFC 3339, `YYYY-MM-DD HH:MM` or `HH:MM`")
}

impl WhenFlags {
    /// The rule these flags give; `None` when none of them was given.
    fn rule(&self) -> Result<Option<Value>> {
        let tz = self.tz.clone().unwrap_or_else(system_zone);
        if let Some(once) = &self.once {
            return Ok(Some(
                json!({ "kind": "once", "at_ms": once_ms(once, &tz)? }),
            ));
        }
        let Some(unit) = &self.every else {
            if self.at.is_some() || self.on.is_some() || self.tz.is_some() {
                anyhow::bail!("--at, --on and --tz go with --every <unit>");
            }
            return Ok(None);
        };
        let at = match (&self.at, unit.as_str()) {
            (Some(at), _) => at.clone(),
            (None, "hour") => "00".into(),
            (None, _) => anyhow::bail!("--every {unit} needs --at HH:MM"),
        };
        let mut rule = json!({ "kind": "every", "unit": unit, "at": at, "tz": tz });
        if let Some(on) = &self.on {
            rule["on"] = json!(on.trim().to_ascii_lowercase().get(..3).unwrap_or(on));
        }
        Ok(Some(rule))
    }
}

impl StartFlags {
    fn fields(&self) -> serde_json::Map<String, Value> {
        let mut out = serde_json::Map::new();
        let text = [
            ("repo_path", self.repo.as_deref().map(start_repo)),
            ("branch", self.branch.clone()),
            ("base", self.base.clone()),
            ("model", self.model.clone()),
            ("harness", self.harness.clone()),
            ("phase", self.phase.clone()),
            ("execute_on", self.runs_on.clone()),
        ];
        for (key, value) in text {
            if let Some(v) = value.filter(|v| !v.trim().is_empty()) {
                out.insert(key.into(), json!(v));
            }
        }
        if let Some(b) = self.budget {
            out.insert("budget_tokens".into(), json!(b));
        }
        out
    }
}

impl PolicyFlags {
    fn apply(&self, body: &mut Value) {
        if let Some(o) = &self.overlap {
            body["overlap"] = json!(o);
        }
        if let Some(n) = self.pause_after {
            body["pause_after"] = json!(n);
        }
        if let Some(keep) = self.keep_sandbox {
            body["keep_sandbox"] = json!(keep);
        }
    }
}

fn read_prompt(given: String) -> Result<String> {
    let text = if given == "-" {
        let mut text = String::new();
        std::io::Read::read_to_string(&mut std::io::stdin(), &mut text)?;
        text
    } else {
        given
    };
    if text.trim().is_empty() {
        anyhow::bail!("the prompt is empty");
    }
    Ok(text)
}

/// A schedule by id, a unique prefix of it, or its exact name.
async fn find(text: &str) -> Result<Value> {
    let all = node_call(Method::GET, "/api/schedules", None, None).await?;
    let rows = all["schedules"].as_array().cloned().unwrap_or_default();
    let by_id: Vec<&Value> = rows
        .iter()
        .filter(|s| s["id"].as_str().is_some_and(|id| id.starts_with(text)))
        .collect();
    if let [one] = by_id.as_slice() {
        return Ok((*one).clone());
    }
    let by_name: Vec<&Value> = rows.iter().filter(|s| s["name"] == text).collect();
    match (by_id.len(), by_name.as_slice()) {
        (_, [one]) => Ok((*one).clone()),
        (0, []) => anyhow::bail!("no schedule {text}: `tracon schedule list` names them"),
        _ => anyhow::bail!("{text} names more than one schedule: give more of its id"),
    }
}

fn local(ms: i64) -> String {
    jiff::Timestamp::from_millisecond(ms)
        .map(|t| {
            t.to_zoned(jiff::tz::TimeZone::system())
                .strftime("%Y-%m-%d %H:%M %Z")
                .to_string()
        })
        .unwrap_or_default()
}

fn short(id: &str) -> &str {
    id.get(id.len().saturating_sub(8)..).unwrap_or(id)
}

fn when(s: &Value) -> String {
    if let Some(reason) = s["paused"]["reason"].as_str() {
        return format!("paused: {reason}");
    }
    match s["next_due_ms"].as_i64() {
        Some(ms) => format!("next {}", local(ms)),
        None => "not due again".into(),
    }
}

fn print(s: &Value) {
    println!(
        "{} {}",
        s["name"].as_str().unwrap_or(""),
        short(s["id"].as_str().unwrap_or(""))
    );
    println!("  when         {}", s["describe"].as_str().unwrap_or(""));
    println!("  status       {}", when(s));
    println!("  channel      {}", s["channel"].as_str().unwrap_or(""));
    println!(
        "  repository   {}",
        s["start"]["repo_path"].as_str().unwrap_or("")
    );
    println!(
        "  phase        {}",
        s["start"]["phase"].as_str().unwrap_or("execute")
    );
    if let Some(m) = s["start"]["model"].as_str() {
        println!("  model        {m}");
    }
    println!(
        "  if running   {}",
        if s["overlap"] == "start" {
            "start anyway"
        } else {
            "skip"
        }
    );
    if let Some(n) = s["pause_after"].as_i64() {
        println!("  pause after  {n} failed runs in a row");
    }
    if s["keep_sandbox"] == true {
        println!("  waiting      keeps its sandbox");
    }
    let runs = s["runs"].as_array().cloned().unwrap_or_default();
    if !runs.is_empty() {
        println!("  last runs");
        for r in runs {
            let session = r["session_id"]
                .as_str()
                .map(tracon::names::session)
                .unwrap_or_default();
            let detail = r["detail"].as_str().unwrap_or("");
            println!(
                "    {}  {:<9} {}{}{}",
                local(r["fired_ms"].as_i64().unwrap_or(0)),
                r["outcome"].as_str().unwrap_or(""),
                session,
                if detail.is_empty() { "" } else { "  " },
                detail
            );
        }
    }
}

pub async fn command(cmd: ScheduleCommand) -> Result<()> {
    match cmd {
        ScheduleCommand::Add {
            prompt,
            name,
            channel,
            start,
            when,
            policy,
            node,
            json,
        } => {
            let prompt = read_prompt(prompt)?;
            let rule = when.rule()?.ok_or_else(|| {
                anyhow::anyhow!("say when: --once <TIME>, or --every <UNIT> --at <TIME>")
            })?;
            let mut fields = start.fields();
            if !fields.contains_key("repo_path") {
                let repo = cwd_repo().map_err(|why| {
                    anyhow::anyhow!("{why}: give the repository with --repo <forge url>")
                })?;
                fields.insert("repo_path".into(), json!(repo));
            }
            fields.insert("prompt".into(), json!(prompt));
            let mut body = json!({ "channel": channel, "start": fields, "rule": rule });
            if let Some(n) = name {
                body["name"] = json!(n);
            }
            policy.apply(&mut body);
            if let Some(text) = node {
                let nodes = node_call(Method::GET, "/api/nodes", None, None).await?;
                let nodes = nodes.as_array().cloned().unwrap_or_default();
                let n = resolve_node(&nodes, &text)?;
                if n["is_self"] != true {
                    eprintln!("keeping it on {}", node_label(n));
                }
                body["node_id"] = n["id"].clone();
            }
            let s = node_call(Method::POST, "/api/schedules", Some(body), None).await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&s)?);
            } else {
                print(&s);
            }
        }
        ScheduleCommand::List { json } => {
            let all = node_call(Method::GET, "/api/schedules", None, None).await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&all)?);
                return Ok(());
            }
            let rows = all["schedules"].as_array().cloned().unwrap_or_default();
            if rows.is_empty() {
                println!("no schedules: `tracon schedule add` keeps one");
            }
            for s in rows {
                let last = s["runs"][0]["outcome"].as_str().unwrap_or("never run");
                println!(
                    "{}  {}  {}  {}  last: {}",
                    short(s["id"].as_str().unwrap_or("")),
                    s["name"].as_str().unwrap_or(""),
                    s["describe"].as_str().unwrap_or(""),
                    when(&s),
                    last
                );
            }
        }
        ScheduleCommand::Show { schedule, json } => {
            let s = find(&schedule).await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&s)?);
            } else {
                print(&s);
            }
        }
        ScheduleCommand::Edit {
            schedule,
            name,
            prompt,
            channel,
            start,
            when,
            policy,
            json,
        } => {
            let id = find(&schedule).await?["id"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            let mut body = json!({});
            let mut fields = start.fields();
            if let Some(p) = prompt {
                fields.insert("prompt".into(), json!(read_prompt(p)?));
            }
            if !fields.is_empty() {
                body["start"] = Value::Object(fields);
            }
            if let Some(rule) = when.rule()? {
                body["rule"] = rule;
            }
            if let Some(n) = name {
                body["name"] = json!(n);
            }
            if let Some(c) = channel {
                body["channel"] = json!(c);
            }
            policy.apply(&mut body);
            if body.as_object().is_some_and(|o| o.is_empty()) {
                anyhow::bail!("nothing to change: give what to change, such as --at or --prompt");
            }
            let s = node_call(
                Method::PATCH,
                &format!("/api/schedules/{id}"),
                Some(body),
                None,
            )
            .await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&s)?);
            } else {
                print(&s);
            }
        }
        ScheduleCommand::Pause { schedule } => {
            let id = find(&schedule).await?["id"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            let s = node_call(
                Method::POST,
                &format!("/api/schedules/{id}/pause"),
                None,
                None,
            )
            .await?;
            println!("paused {}", s["name"].as_str().unwrap_or(&id));
        }
        ScheduleCommand::Resume { schedule } => {
            let id = find(&schedule).await?["id"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            let s = node_call(
                Method::POST,
                &format!("/api/schedules/{id}/resume"),
                None,
                None,
            )
            .await?;
            println!(
                "resumed {}: {}",
                s["name"].as_str().unwrap_or(&id),
                when(&s)
            );
        }
        ScheduleCommand::Run { schedule } => {
            let s = find(&schedule).await?;
            let id = s["id"].as_str().unwrap_or_default();
            node_call(
                Method::POST,
                &format!("/api/schedules/{id}/run"),
                None,
                None,
            )
            .await?;
            println!(
                "starting a run of {}; `tracon schedule show {}` names its session",
                s["name"].as_str().unwrap_or(id),
                short(id)
            );
        }
        ScheduleCommand::Rm { schedule } => {
            let s = find(&schedule).await?;
            let id = s["id"].as_str().unwrap_or_default();
            node_call(Method::DELETE, &format!("/api/schedules/{id}"), None, None).await?;
            println!("removed {}", s["name"].as_str().unwrap_or(id));
        }
    }
    Ok(())
}
