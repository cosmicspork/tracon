//! Installing the node under the platform's supervisor.
//!
//! The node deliberately does not daemonize, restart itself, or keep itself
//! alive: it logs to stdout, shuts down cleanly on SIGTERM, and is idempotent
//! on restart. Something else is supposed to run it. On Linux that is a
//! systemd user unit, on macOS a LaunchAgent — a *user* service in both cases,
//! because the node's state, credentials, and harness socket belong to the
//! logged-in operator, and rootless podman needs their session.
//!
//! This is primarily a host-side recipe: the CLI and desktop app are the
//! preferred way to install and diagnose it. The operator API exposes only
//! separately authenticated, loopback-only scheduling of these same fixed
//! install and remove operations; it never accepts a command, path, or
//! service name from a caller. A harness inside the boundary still cannot
//! drive them. Restarting goes through `restart`, which drains work first
//! and then uses the service's own restart. The one restart the node starts
//! itself is in a container its deployment restarts on exit (`restart::EXIT_ENV`, set by the Kubernetes
//! manifests): there it shuts down and exits, and the kubelet is what starts
//! it again.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use rust_embed::Embed;
use serde::Serialize;

#[derive(Embed)]
#[folder = "$TRACON_ASSETS/deploy"]
#[include = "systemd/*"]
#[include = "launchd/*"]
struct Units;

const LINUX_UNIT: &str = "tracon.service";
const MAC_LABEL: &str = "com.tracon.node";

/// What the node can truthfully learn about the user service without exposing
/// credentials, environment values, or supervisor output.
#[derive(Debug, Clone, Serialize)]
pub struct Diagnostics {
    pub platform: &'static str,
    pub supervisor: &'static str,
    pub container: Option<&'static str>,
    pub unit_path: Option<String>,
    pub unit_installed: bool,
    pub state: ServiceState,
    pub install: LifecycleCapability,
    pub uninstall: LifecycleCapability,
}

#[derive(Debug, Clone, Serialize)]
pub struct ServiceState {
    /// `running`, `stopped`, or `unknown` when the supervisor cannot answer.
    pub state: &'static str,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct LifecycleCapability {
    pub available: bool,
    pub reason: String,
    pub recovery: String,
}

/// The only service lifecycle actions the HTTP surface may schedule. No route
/// accepts an executable, argument, unit name, or path from its caller.
#[derive(Debug, Clone, Copy)]
pub enum LifecycleAction {
    Install,
    Uninstall,
    Restart,
}

impl LifecycleAction {
    fn label(self) -> &'static str {
        match self {
            Self::Install => "install",
            Self::Uninstall => "uninstall",
            Self::Restart => "restart",
        }
    }
}

fn home() -> Result<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .context("HOME is not set")
}

/// Where the unit file belongs on this platform.
fn unit_path() -> Result<PathBuf> {
    let home = home()?;
    if cfg!(target_os = "macos") {
        Ok(home
            .join("Library/LaunchAgents")
            .join(format!("{MAC_LABEL}.plist")))
    } else {
        Ok(home.join(".config/systemd/user").join(LINUX_UNIT))
    }
}

pub fn container_kind() -> Option<&'static str> {
    if std::path::Path::new("/run/.containerenv").exists() {
        Some("podman container")
    } else if std::path::Path::new("/.dockerenv").exists() {
        Some("Docker container")
    } else if std::env::var_os("container").is_some() {
        Some("container")
    } else {
        None
    }
}

fn host_preflight() -> Result<()> {
    if let Some(kind) = container_kind() {
        bail!("this node runs in a {kind}, so it cannot control the host user service");
    }
    Ok(())
}

/// The fixed unit is intentionally self-contained and does not copy process
/// environment overrides. Managing it from an isolated/manual node would
/// therefore operate a different state or configuration root.
fn environment_overrides_preflight() -> Result<()> {
    for name in ["TRACON_STATE_DIR", "TRACON_CONFIG_DIR"] {
        if std::env::var_os(name).is_some_and(|value| !value.is_empty()) {
            bail!(
                "{name} is overridden for this serving process, but the fixed user-service unit does not preserve that override"
            );
        }
    }
    Ok(())
}

fn supervisor_preflight() -> Result<()> {
    let result = if cfg!(target_os = "macos") {
        Command::new("launchctl")
            .arg("version")
            .output()
            .map(|output| output.status)
            .context("running launchctl version")
    } else {
        Command::new("systemctl")
            .arg("--version")
            .output()
            .map(|output| output.status)
            .context("running systemctl --version")
    };
    match result {
        Ok(status) if status.success() => Ok(()),
        Ok(_) => bail!("the fixed user-service supervisor is not available to this node"),
        Err(error) => {
            bail!("the fixed user-service supervisor is not available to this node: {error}")
        }
    }
}

fn environment_preflight() -> Result<()> {
    host_preflight()?;
    environment_overrides_preflight()?;
    supervisor_preflight()
}

fn action_specific_preflight(action: LifecycleAction) -> Result<()> {
    match action {
        LifecycleAction::Install => {
            let binary = std::env::current_exe().context("finding this node binary")?;
            stable_binary(&binary)
        }
        LifecycleAction::Uninstall => home().map(|_| ()),
        LifecycleAction::Restart => {
            let path = unit_path()?;
            if !path.exists() {
                bail!(
                    "not installed (no unit at {}); install the fixed user service first",
                    path.display()
                );
            }
            Ok(())
        }
    }
}

fn action_preflight(action: LifecycleAction) -> Result<()> {
    environment_preflight()?;
    action_specific_preflight(action)?;
    service_target_preflight(supervisor_main_pid()?)
}

fn parse_systemd_main_pid(text: &str) -> Result<Option<u32>> {
    let raw = text.trim();
    if raw.is_empty() || raw == "0" {
        return Ok(None);
    }
    let pid = raw
        .parse::<u32>()
        .context("systemd reported a malformed service MainPID")?;
    Ok((pid != 0).then_some(pid))
}

fn parse_launchd_main_pid(text: &str) -> Result<Option<u32>> {
    let running = text
        .lines()
        .map(str::trim)
        .any(|line| line == "state = running");
    if !running {
        return Ok(None);
    }
    for line in text.lines().map(str::trim) {
        if let Some(raw) = line.strip_prefix("pid = ") {
            let pid = raw
                .parse::<u32>()
                .context("launchd reported a malformed service pid")?;
            if pid != 0 {
                return Ok(Some(pid));
            }
        }
    }
    bail!("launchd reports the fixed user service running but did not provide its pid");
}

/// The only fixed supervisor query that identifies a running service. A
/// failure to identify an active launchd job is deliberately not guessed.
fn supervisor_main_pid() -> Result<Option<u32>> {
    let output = if cfg!(target_os = "macos") {
        let target = format!("gui/{}/{MAC_LABEL}", uid()?);
        Command::new("launchctl")
            .args(["print", &target])
            .output()
            .context("running launchctl print")
    } else {
        Command::new("systemctl")
            .args([
                "--user",
                "show",
                LINUX_UNIT,
                "--property=MainPID",
                "--value",
            ])
            .output()
            .context("reading systemd MainPID")
    }?;
    if !output.status.success() {
        // A fixed unit that is absent or inactive has no process to protect.
        return Ok(None);
    }
    let text = String::from_utf8_lossy(&output.stdout);
    if cfg!(target_os = "macos") {
        parse_launchd_main_pid(&text)
    } else {
        parse_systemd_main_pid(&text)
    }
}

fn service_target_preflight(main_pid: Option<u32>) -> Result<()> {
    let current = std::process::id();
    if let Some(main_pid) = main_pid.filter(|pid| *pid != current) {
        bail!(
            "the fixed user service is active as PID {main_pid}, not this serving process (PID {current}); refusing to change another node's service"
        );
    }
    Ok(())
}

fn supervisor_state(
    unit_installed: bool,
    container: Option<&'static str>,
    main_pid: &Result<Option<u32>>,
) -> ServiceState {
    if let Some(kind) = container {
        return ServiceState {
            state: "unknown",
            detail: format!("{kind}; the node cannot inspect the host user service"),
        };
    }
    match main_pid {
        Ok(Some(pid)) if *pid == std::process::id() => ServiceState {
            state: "running",
            detail: format!("running as this process (PID {pid})"),
        },
        Ok(Some(pid)) => ServiceState {
            state: "running",
            detail: format!(
                "the service runs PID {pid}, another process than this one (PID {}); changes refused",
                std::process::id()
            ),
        },
        Ok(None) => ServiceState {
            state: "stopped",
            detail: if unit_installed {
                "installed, inactive".into()
            } else {
                "not installed".into()
            },
        },
        Err(error) => ServiceState {
            state: "unknown",
            detail: format!("couldn't verify the supervisor: {error}"),
        },
    }
}

fn lifecycle_capability(
    action: LifecycleAction,
    environment: &Result<(), String>,
    target: &Result<(), String>,
) -> LifecycleCapability {
    let (reason, recovery) = match action {
        LifecycleAction::Install => (
            "installs and starts the user service",
            "This page disconnects until the node is back.",
        ),
        LifecycleAction::Uninstall => (
            "disables and removes the user service",
            "This page disconnects. State and credentials stay.",
        ),
        LifecycleAction::Restart => (
            "restarts the node",
            "This page disconnects until the node is back.",
        ),
    };
    let check = match environment {
        Ok(()) => match target {
            Ok(()) => action_specific_preflight(action).map_err(|error| error.to_string()),
            Err(error) => Err(error.clone()),
        },
        Err(error) => Err(error.clone()),
    };
    match check {
        Ok(()) => LifecycleCapability {
            available: true,
            reason: reason.into(),
            recovery: recovery.into(),
        },
        Err(error) => LifecycleCapability {
            available: false,
            reason: error,
            recovery: "Not available from here.".into(),
        },
    }
}

/// Safe diagnostics for the settings surface. Every supervisor invocation has
/// fixed program and arguments; command output is intentionally not returned.
pub fn diagnostics() -> Diagnostics {
    let container = container_kind();
    let unit_path = unit_path().ok();
    let unit_installed = unit_path.as_ref().is_some_and(|path| path.exists());
    // Read the fixed service target once for all capability rows. A unit that
    // names another running process is visible but never changeable here.
    let main_pid = if container.is_none() {
        supervisor_main_pid()
    } else {
        Ok(None)
    };
    let target = match &main_pid {
        Ok(pid) => service_target_preflight(*pid).map_err(|error| error.to_string()),
        Err(error) => Err(error.to_string()),
    };
    let environment = environment_preflight().map_err(|error| error.to_string());
    Diagnostics {
        platform: if cfg!(target_os = "macos") {
            "macos"
        } else {
            "linux"
        },
        supervisor: if cfg!(target_os = "macos") {
            "launchd"
        } else {
            "systemd user service"
        },
        container,
        unit_path: unit_path.map(|path| path.display().to_string()),
        unit_installed,
        state: supervisor_state(unit_installed, container, &main_pid),
        install: lifecycle_capability(LifecycleAction::Install, &environment, &target),
        uninstall: lifecycle_capability(LifecycleAction::Uninstall, &environment, &target),
    }
}

/// Whether this node runs as the fixed user service, so that restarting the
/// service restarts this very process: `Ok` names the supervisor, `Err` says
/// why not.
pub fn service_restart_available() -> Result<&'static str, String> {
    action_preflight(LifecycleAction::Restart).map_err(|e| e.to_string())?;
    Ok(if cfg!(target_os = "macos") {
        "launchd"
    } else {
        "systemd user service"
    })
}

/// Schedule one fixed service lifecycle operation after the HTTP response has
/// had time to leave this process. Scheduling is the only success this caller
/// can truthfully receive; a later diagnostic is the evidence of recovery.
pub fn schedule(action: LifecycleAction) -> Result<()> {
    action_preflight(action)?;
    std::thread::Builder::new()
        .name(format!("tracon-service-{}", action.label()))
        .spawn(move || {
            std::thread::sleep(Duration::from_millis(350));
            if let Err(error) = action_preflight(action) {
                tracing::warn!(action = action.label(), %error, "scheduled user-service action refused after target changed");
                return;
            }
            let result = match helper_args(action, cfg!(target_os = "macos")) {
                Some(args) => run_detached(&args),
                None => match action {
                    LifecycleAction::Install => install(),
                    LifecycleAction::Uninstall => uninstall(),
                    LifecycleAction::Restart => restart(),
                },
            };
            if let Err(error) = result {
                tracing::error!(action = action.label(), %error, "scheduled user-service action failed");
            }
        })
        .context("scheduling fixed user-service action")?;
    Ok(())
}

/// The `tracon` arguments a scheduled action is handed to, when this process
/// cannot run it itself. Every action on macOS boots the LaunchAgent out
/// first, and launchd then kills the job's whole process group, this thread
/// included, before the bootstrap that would bring it back. systemd instead
/// queues `restart` and `enable --now` as jobs of its own that finish
/// whatever happens to the caller.
fn helper_args(action: LifecycleAction, macos: bool) -> Option<[&'static str; 2]> {
    macos.then_some(["service", action.label()])
}

/// Run this binary with `args` in a process group of its own, which launchd
/// leaves alone when it stops the node, and wait for it while the node lasts.
fn run_detached(args: &[&str]) -> Result<()> {
    use std::os::unix::process::CommandExt;
    let exe = std::env::current_exe().context("finding this node binary")?;
    let status = Command::new(exe)
        .args(args)
        .stdin(std::process::Stdio::null())
        .process_group(0)
        .status()
        .with_context(|| format!("running tracon {}", args.join(" ")))?;
    if !status.success() {
        bail!("tracon {} exited with {status}", args.join(" "));
    }
    Ok(())
}

/// The unit text, naming the binary that runs this command rather than a fixed
/// install location, so `install.sh`'s `TRACON_BIN_DIR` and the copy the
/// desktop app places are both what the service runs.
fn unit_text() -> Result<String> {
    let name = if cfg!(target_os = "macos") {
        "launchd/com.tracon.node.plist"
    } else {
        "systemd/tracon.service"
    };
    let file = Units::get(name).with_context(|| format!("{name} is not embedded"))?;
    let text = String::from_utf8(file.data.to_vec()).context("unit file is not text")?;
    let bin = std::env::current_exe().context("finding this binary")?;
    stable_binary(&bin)?;
    let logs = home()?.join("Library/Logs");
    let path = service_path(home().ok());
    let path = if cfg!(target_os = "macos") {
        std::fs::create_dir_all(&logs).ok();
        path.replace('&', "&amp;").replace('<', "&lt;")
    } else {
        path.replace('%', "%%")
    };
    Ok(text
        .replace("__BIN__", &bin.to_string_lossy())
        .replace("__LOGS__", &logs.to_string_lossy())
        .replace("__PATH__", &path))
}

/// The PATH the node runs with. A service manager hands its services a
/// minimal one without podman, gh, glab or uv, so the unit carries the PATH
/// of whoever installed it, then the usual install locations.
fn service_path(home: Option<PathBuf>) -> String {
    compose_service_path(
        std::env::var_os("PATH"),
        std::env::var_os("APPDIR").map(PathBuf::from),
        home,
    )
}

/// A directory that exists only while an AppImage runs: its FUSE mount
/// (`/tmp/.mount_*`), the directory `--appimage-extract-and-run` unpacks to
/// (`/tmp/appimage_extracted_*`), or anything under the `APPDIR` it exported.
/// The desktop app installs the service from inside one, so its PATH carries
/// these; in a unit they name directories that are gone by the next boot, and
/// until then shadow the host's own binaries with the bundle's.
fn transient_bundle_dir(dir: &Path, appdir: Option<&Path>) -> bool {
    if appdir.is_some_and(|app| app.is_absolute() && dir.starts_with(app)) {
        return true;
    }
    dir.components().any(|c| {
        let name = c.as_os_str().to_string_lossy();
        name.starts_with(".mount_") || name.starts_with("appimage_extracted_")
    })
}

fn compose_service_path(
    current: Option<std::ffi::OsString>,
    appdir: Option<PathBuf>,
    home: Option<PathBuf>,
) -> String {
    let mut dirs: Vec<PathBuf> = current
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    dirs.retain(|d| !transient_bundle_dir(d, appdir.as_deref()));
    let usual = [
        home.map(|h| h.join(".local/bin")),
        Some("/opt/homebrew/bin".into()),
        Some("/usr/local/bin".into()),
        Some("/usr/bin".into()),
        Some("/bin".into()),
        Some("/usr/sbin".into()),
        Some("/sbin".into()),
    ];
    dirs.extend(usual.into_iter().flatten());
    let mut seen = std::collections::HashSet::new();
    dirs.retain(|d| {
        d.is_absolute() && !d.to_string_lossy().contains(':') && seen.insert(d.clone())
    });
    std::env::join_paths(dirs)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// A unit may only name a binary that outlives this process. An AppImage runs
/// from a mount that disappears when it exits, and a translocated app from a
/// copy macOS throws away.
fn stable_binary(path: &Path) -> Result<()> {
    let s = path.to_string_lossy();
    if s.contains("/.mount_") || s.contains("/AppTranslocation/") {
        bail!(
            "{} is a temporary copy; install the CLI (the desktop app does this) and run `tracon service install` from it",
            path.display()
        );
    }
    Ok(())
}

/// The current user id, for launchd's `gui/<uid>` domain. Shelling out beats
/// a libc dependency and an unsafe block for one number.
fn uid() -> Result<String> {
    let out = Command::new("id")
        .arg("-u")
        .output()
        .context("running id -u")?;
    let uid = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if uid.is_empty() {
        bail!("could not read the current user id");
    }
    Ok(uid)
}

fn run(program: &str, args: &[&str]) -> Result<()> {
    let out = Command::new(program)
        .args(args)
        .output()
        .with_context(|| format!("running {program}"))?;
    if !out.status.success() {
        bail!(
            "{program} {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(())
}

/// Write the unit and start it. Safe to run again: an existing unit is
/// replaced and the service restarted, which is what an upgrade wants.
pub fn install() -> Result<()> {
    let path = unit_path()?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    let existing = std::fs::read_to_string(&path).ok();
    let text = unit_text()?;
    std::fs::write(&path, &text).with_context(|| format!("writing {}", path.display()))?;
    match existing {
        Some(prev) if prev != text => {
            println!("replaced the unit at {}", path.display())
        }
        Some(_) => println!("unit at {} is unchanged", path.display()),
        None => println!("wrote {}", path.display()),
    }

    if cfg!(target_os = "macos") {
        let target = format!("gui/{}", uid()?);
        reload_agent(&target, &path)?;
        println!(
            "tracon is running under launchd; `launchctl print {target}/{MAC_LABEL}` for detail"
        );
    } else {
        run("systemctl", &["--user", "daemon-reload"])?;
        run("systemctl", &["--user", "enable", "--now", LINUX_UNIT])?;
        // Already-running nodes need the new unit applied, and an upgraded
        // binary needs the restart regardless.
        run("systemctl", &["--user", "restart", LINUX_UNIT])?;
        println!("tracon is running under systemd; `systemctl --user status tracon` for detail");
        // Without lingering the node stops at logout, which is exactly what a
        // node that is supposed to be reachable must not do.
        if !lingering() {
            println!();
            println!("note: this user does not linger, so the node stops when you log out.");
            println!("  sudo loginctl enable-linger $USER");
        }
    }
    Ok(())
}

/// Unload and load the LaunchAgent, which starts it on the binary at its path.
///
/// `kickstart -k` alone is not enough after the binary is replaced: launchd's
/// background task management pins the code identity it saw at load, and the
/// ad-hoc signature changes with every build, so it refuses to spawn the new
/// binary ("Unable to get updated LWCR", exit 78) until the job is loaded
/// again. Booting out first also makes this idempotent, since launchd refuses
/// to load a label that is already loaded.
fn reload_agent(target: &str, path: &Path) -> Result<()> {
    let path = path.to_string_lossy();
    let _ = run("launchctl", &["bootout", target, &path]);
    // The old job can take a moment to leave the domain after bootout
    // returns, and bootstrap fails with an I/O error until it has.
    let mut attempt = 0;
    loop {
        match run("launchctl", &["bootstrap", target, &path]) {
            Ok(()) => break,
            Err(_) if attempt < 20 => {
                attempt += 1;
                std::thread::sleep(Duration::from_millis(250));
            }
            Err(e) => return Err(e),
        }
    }
    run(
        "launchctl",
        &["kickstart", &format!("{target}/{MAC_LABEL}")],
    )
}

/// Whether the user's services survive logout.
fn lingering() -> bool {
    let user = std::env::var("USER").unwrap_or_default();
    Command::new("loginctl")
        .args(["show-user", &user, "--property=Linger"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).contains("Linger=yes"))
        .unwrap_or(false)
}

/// The binary the installed unit runs, a systemd drop-in's `ExecStart`
/// included (`just node-dev` runs another build that way); `None` when no
/// unit is installed.
pub fn unit_runs() -> Result<Option<PathBuf>> {
    let path = unit_path()?;
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    let mut runs = crate::update::unit_binary(&text);
    let dropins = path.with_file_name(format!("{LINUX_UNIT}.d"));
    if let Ok(entries) = std::fs::read_dir(&dropins) {
        let mut confs: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "conf"))
            .collect();
        confs.sort();
        for conf in confs {
            if let Some(bin) = std::fs::read_to_string(&conf)
                .ok()
                .and_then(|text| crate::update::unit_binary(&text))
            {
                runs = Some(bin);
            }
        }
    }
    runs.map(Some)
        .with_context(|| format!("{} names no binary to run", path.display()))
}

/// Restart the node under its supervisor, onto whatever binary the unit names.
pub fn restart() -> Result<()> {
    let path = unit_path()?;
    if !path.exists() {
        bail!(
            "not installed (no unit at {}); run `tracon service install`",
            path.display()
        );
    }
    if cfg!(target_os = "macos") {
        reload_agent(&format!("gui/{}", uid()?), &path)?;
    } else {
        run("systemctl", &["--user", "restart", LINUX_UNIT])?;
    }
    println!("restarted the node");
    Ok(())
}

/// Stop the service and remove the unit. The node's state is left alone.
pub fn uninstall() -> Result<()> {
    let path = unit_path()?;
    if cfg!(target_os = "macos") {
        let _ = run(
            "launchctl",
            &[
                "bootout",
                &format!("gui/{}", uid()?),
                &path.to_string_lossy(),
            ],
        );
    } else {
        let _ = run("systemctl", &["--user", "disable", "--now", LINUX_UNIT]);
        // Units a runtime's older nodes installed beside the node's (a
        // gateway) keep running across a node restart; uninstalling the
        // node takes them too.
        let units = crate::driver::registry::DRIVERS
            .iter()
            .flat_map(|def| def.described.facts.units);
        for unit in units {
            let _ = run("systemctl", &["--user", "disable", "--now", unit]);
            if let Some(dir) = path.parent() {
                let unit = dir.join(unit);
                if unit.exists() {
                    std::fs::remove_file(&unit)
                        .with_context(|| format!("removing {}", unit.display()))?;
                    println!("removed {}", unit.display());
                }
            }
        }
    }
    if path.exists() {
        std::fs::remove_file(&path).with_context(|| format!("removing {}", path.display()))?;
        println!("removed {}", path.display());
    } else {
        println!("no unit at {}", path.display());
    }
    if !cfg!(target_os = "macos") {
        let _ = run("systemctl", &["--user", "daemon-reload"]);
    }
    println!("the node's state and credentials are untouched");
    Ok(())
}

/// What the supervisor says about it.
pub fn status() -> Result<()> {
    let path = unit_path()?;
    if !path.exists() {
        println!("not installed (no unit at {})", path.display());
        println!("  tracon service install");
        return Ok(());
    }
    let (program, args): (&str, Vec<String>) = if cfg!(target_os = "macos") {
        (
            "launchctl",
            vec!["print".into(), format!("gui/{}/{MAC_LABEL}", uid()?)],
        )
    } else {
        (
            "systemctl",
            vec![
                "--user".into(),
                "status".into(),
                LINUX_UNIT.into(),
                "--no-pager".into(),
            ],
        )
    };
    let out = Command::new(program)
        .args(&args)
        .output()
        .with_context(|| format!("running {program}"))?;
    // `systemctl status` exits non-zero for a stopped unit, which is a report,
    // not a failure to report.
    print!("{}", String::from_utf8_lossy(&out.stdout));
    let err = String::from_utf8_lossy(&out.stderr);
    if !err.trim().is_empty() {
        eprint!("{err}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_unit_for_this_platform_is_embedded_and_complete() {
        let text = unit_text().unwrap();
        assert!(!text.is_empty());
        // Placeholders are the one thing that must not survive: launchd
        // expands nothing, and systemd would run a file named `__BIN__`.
        assert!(!text.contains("__BIN__"), "{text}");
        // A service manager's own PATH has none of the tools the node runs.
        assert!(!text.contains("__PATH__"), "{text}");
        assert!(text.contains("/usr/bin"), "{text}");
        if cfg!(target_os = "macos") {
            assert!(text.contains("com.tracon.node"));
            assert!(!text.contains("__LOGS__"), "{text}");
        } else {
            assert!(text.contains("ExecStart="));
            // The node needs time to end sessions and tear down containers.
            assert!(text.contains("KillSignal=SIGTERM"));
            assert!(text.contains("TimeoutStopSec="));
        }
    }

    #[test]
    fn a_stop_still_reaches_every_process_in_the_units_cgroup() {
        let text = unit_text().unwrap();
        if cfg!(target_os = "macos") {
            return;
        }
        // `process` or `none` would leave the node's podman clients, git and
        // helpers behind; the sandboxes it leaves running are kept out of the
        // unit's cgroup instead (`driver::podman::cli::outside_the_service`).
        let kill_mode = text
            .lines()
            .filter_map(|l| l.trim().strip_prefix("KillMode="))
            .next_back()
            .unwrap_or("control-group");
        assert_eq!(kill_mode, "control-group", "{text}");
    }

    #[test]
    fn the_unit_names_the_binary_that_installed_it() {
        let exe = std::env::current_exe().unwrap();
        let text = unit_text().unwrap();
        assert!(text.contains(&*exe.to_string_lossy()), "{text}");
    }

    #[test]
    fn the_units_path_drops_what_only_exists_while_an_appimage_runs() {
        let current = std::env::join_paths([
            "/tmp/.mount_traconAb12/usr/bin",
            "/tmp/appimage_extracted_0123abcd/usr/bin",
            "/tmp/appimage_extracted_0123abcd/usr/sbin",
            "/opt/apps/tracon.AppDir/usr/lib/helpers",
            "/home/op/.local/bin",
            "/home/linuxbrew/.linuxbrew/bin",
            "/usr/bin",
        ])
        .unwrap();
        let path = compose_service_path(
            Some(current),
            Some("/opt/apps/tracon.AppDir".into()),
            Some("/home/op".into()),
        );
        let dirs: Vec<PathBuf> = std::env::split_paths(&path).collect();
        assert_eq!(
            dirs[..3],
            [
                PathBuf::from("/home/op/.local/bin"),
                PathBuf::from("/home/linuxbrew/.linuxbrew/bin"),
                PathBuf::from("/usr/bin"),
            ],
            "{path}"
        );
        assert!(!path.contains("mount_"), "{path}");
        assert!(!path.contains("appimage_extracted_"), "{path}");
        assert!(!path.contains("AppDir"), "{path}");
        // The usual locations still follow, once each.
        assert!(dirs.contains(&PathBuf::from("/bin")), "{path}");
        assert_eq!(
            dirs.iter().filter(|d| *d == Path::new("/usr/bin")).count(),
            1
        );

        // Without an APPDIR only the recognisable bundle directories go; a
        // directory that merely resembles one by prefix stays.
        let path = compose_service_path(
            Some("/tmp/.mount_x/usr/bin:/srv/mount_points/bin".into()),
            None,
            None,
        );
        assert!(path.starts_with("/srv/mount_points/bin:"), "{path}");
    }

    #[test]
    fn a_temporary_copy_cannot_be_named_by_a_unit() {
        assert!(stable_binary(Path::new("/tmp/.mount_traconAb12/usr/bin/tracon")).is_err());
        assert!(stable_binary(Path::new(
            "/private/var/folders/x/T/AppTranslocation/1A/d/tracon.app/Contents/MacOS/tracon"
        ))
        .is_err());
        assert!(stable_binary(Path::new("/home/op/.local/bin/tracon")).is_ok());
    }

    #[test]
    fn supervisor_pid_parsers_refuse_ambiguous_active_launchd_state() {
        assert_eq!(parse_systemd_main_pid("0\n").unwrap(), None);
        assert_eq!(parse_systemd_main_pid("4321\n").unwrap(), Some(4321));
        assert_eq!(
            parse_launchd_main_pid("state = running\npid = 4321\n").unwrap(),
            Some(4321)
        );
        assert_eq!(parse_launchd_main_pid("state = waiting\n").unwrap(), None);
        assert!(parse_launchd_main_pid("state = running\n").is_err());
    }

    #[test]
    fn launchd_actions_are_handed_to_a_detached_cli() {
        for (action, label) in [
            (LifecycleAction::Install, "install"),
            (LifecycleAction::Uninstall, "uninstall"),
            (LifecycleAction::Restart, "restart"),
        ] {
            assert_eq!(helper_args(action, true), Some(["service", label]));
            assert_eq!(helper_args(action, false), None);
        }
    }

    #[test]
    fn another_supervisor_pid_cannot_be_lifecycled() {
        assert!(service_target_preflight(Some(std::process::id())).is_ok());
        assert!(service_target_preflight(Some(std::process::id().saturating_add(1))).is_err());
    }

    #[test]
    fn the_unit_goes_where_the_platform_looks_for_it() {
        let path = unit_path().unwrap();
        let s = path.to_string_lossy();
        if cfg!(target_os = "macos") {
            assert!(
                s.ends_with("Library/LaunchAgents/com.tracon.node.plist"),
                "{s}"
            );
        } else {
            assert!(s.ends_with(".config/systemd/user/tracon.service"), "{s}");
        }
    }
}
