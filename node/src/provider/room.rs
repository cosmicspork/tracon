//! How much room there is for one more sandbox: on a cluster
//! (`provider::kubernetes::room`) or on this node's own machine, for Apple's
//! VMs and Podman's containers.
//!
//! On a machine the measure is its memory available now. A sandbox's VM or
//! container takes memory as it is touched and mostly keeps it until it
//! stops, so its limit is not reserved when it starts, and adding up limits
//! would refuse sandboxes that fit. But it grows after it starts, so what is
//! available has to leave room for it to grow to its limit. A sandbox fits
//! when `available − reserve − recent ≥ needs`:
//!
//! - `needs`: this sandbox's memory limit (`provider::memory::limit`). Checks
//!   are admitted when they start. With no limit set, this term is zero.
//! - `reserve`: what is kept free for the machine itself
//!   (`[runtime.apple] reserve_memory`, `[runtime.podman] reserve_memory`).
//! - `recent`: every sandbox started here in the last [`ROOM_SETTLE`], at its
//!   full `needs`, since one just started holds almost nothing yet and two
//!   starts seconds apart would otherwise see the same free memory.
//!
//! A session is held to it by placement (`Backend::room`), and a check or a
//! preparation before its sandbox is made (`runner::protocol`), refused with
//! [`HOST_SHORT`] so it waits in line for room as a cluster's does.
//! DigitalOcean makes a droplet sized to each sandbox, so it has no shared
//! machine to run short of, and keeps its own limits.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;

use super::ProviderKind;
use crate::config::limits::parse_size;
use crate::config::Config;

/// Where a [`Fit`] was read: a cluster's node, or this node's own machine.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Place {
    #[default]
    Cluster,
    Machine,
}

/// What a workload needs, against what the roomiest
/// schedulable node, or this node's machine, has free. CPU in millicores,
/// memory in bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Fit {
    pub free_cpu: u64,
    pub free_memory: u64,
    pub needs_cpu: u64,
    pub needs_memory: u64,
    pub fits: bool,
    /// The pool has no node now: one is added when a pod asks, so it fits
    /// without anything free yet.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub awaits_node: bool,
    /// On a machine: what is kept free for it, beside `needs_memory`.
    #[serde(skip_serializing_if = "is_zero")]
    pub reserve_memory: u64,
    /// On a machine: what sandboxes started in the last [`ROOM_SETTLE`] may
    /// still grow into, already taken off `free_memory`.
    #[serde(skip_serializing_if = "is_zero")]
    pub recent_memory: u64,
    /// `machine` for this node's own; left out for a cluster's.
    #[serde(skip_serializing_if = "Place::is_cluster")]
    pub place: Place,
    /// What `needs_memory` is for: `a session` or `a check` on a machine.
    #[serde(skip)]
    pub what: &'static str,
    /// The keys that set `needs_memory` and `reserve_memory`, for a machine.
    #[serde(skip)]
    pub memory_key: &'static str,
    #[serde(skip)]
    pub reserve_key: &'static str,
    /// The harness's share of a session's memory limit, if sized separately.
    #[serde(skip)]
    pub harness_memory: u64,
}

impl Place {
    fn is_cluster(&self) -> bool {
        *self == Place::Cluster
    }
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}

/// Memory as an operator reads it: `630 Mi`, `1.5 Gi`.
pub fn memory_words(bytes: u64) -> String {
    const MI: f64 = 1024.0 * 1024.0;
    const GI: f64 = MI * 1024.0;
    let bytes = bytes as f64;
    if bytes >= GI {
        let gi = format!("{:.1}", bytes / GI);
        format!("{} Gi", gi.strip_suffix(".0").unwrap_or(&gi))
    } else {
        format!("{} Mi", (bytes / MI).floor())
    }
}

/// CPU in cores: `2`, `0.75`.
pub fn cpu_words(millis: u64) -> String {
    let cores = format!("{:.2}", millis as f64 / 1000.0);
    cores
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_string()
}

impl std::fmt::Display for Fit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.place == Place::Machine {
            return self.machine(f);
        }
        if self.awaits_node {
            write!(
                f,
                "the sandbox pool has no node now, and the cluster's autoscaler adds one when a \
                 pod asks; a session and its checks need {} and {} CPU",
                memory_words(self.needs_memory),
                cpu_words(self.needs_cpu)
            )
        } else if self.fits {
            write!(
                f,
                "the cluster has {} and {} CPU free; a session and its checks need {} and {} CPU",
                memory_words(self.free_memory),
                cpu_words(self.free_cpu),
                memory_words(self.needs_memory),
                cpu_words(self.needs_cpu)
            )
        } else if self.free_memory < self.needs_memory {
            write!(
                f,
                "the cluster has {} free, a session and its checks need {}",
                memory_words(self.free_memory),
                memory_words(self.needs_memory)
            )
        } else {
            write!(
                f,
                "the cluster has {} CPU free, a session and its checks need {} CPU",
                cpu_words(self.free_cpu),
                cpu_words(self.needs_cpu)
            )
        }
    }
}

impl Fit {
    /// This node's machine, in the figures and keys that decide it.
    fn machine(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let what = if self.what.is_empty() {
            "a session"
        } else {
            self.what
        };
        let needs = match (self.needs_memory, self.harness_memory) {
            (0, _) => format!("no memory limit ({} is unset)", self.memory_key),
            (bytes, 0) => format!("{} ({})", memory_words(bytes), self.memory_key),
            (bytes, harness) => format!(
                "{} ({} harness + {}, {})",
                memory_words(bytes),
                memory_words(harness),
                memory_words(bytes.saturating_sub(harness)),
                self.memory_key
            ),
        };
        let recent = match self.recent_memory {
            0 => String::new(),
            bytes => format!(
                " after {} held for sandboxes started in the last {} minutes",
                memory_words(bytes),
                ROOM_SETTLE.as_secs() / 60
            ),
        };
        if self.fits {
            write!(
                f,
                "this node's machine has {} free{recent}; {what} needs {needs} and {} kept for \
                 the host ({})",
                memory_words(self.free_memory),
                memory_words(self.reserve_memory),
                self.reserve_key
            )
        } else {
            write!(
                f,
                "this node's machine is short of memory for {what}: needs {needs} and {} kept \
                 for the host ({}); {} is free{recent}",
                memory_words(self.reserve_memory),
                self.reserve_key,
                memory_words(self.free_memory)
            )
        }
    }
}

/// [`crate::runner::RunnerError::Refused`]'s reason for a check or a
/// preparation this node's machine has no room for: it waits in line, as a
/// cluster's unschedulable pod does (`review::checks::no_room`).
pub const HOST_SHORT: &str = "host_short_of_memory";

/// How long a sandbox started here counts at its full limit.
pub const ROOM_SETTLE: Duration = Duration::from_secs(5 * 60);

/// The sandboxes started here in the last [`ROOM_SETTLE`], by name, with
/// what each may grow into. A restart drops it, as it ends every check.
#[derive(Default)]
pub struct Ledger {
    entries: Mutex<Vec<(String, Instant, u64)>>,
}

impl Ledger {
    pub fn record(&self, name: &str, bytes: u64) {
        self.record_at(name, bytes, Instant::now());
    }

    fn record_at(&self, name: &str, bytes: u64, at: Instant) {
        let mut entries = self.entries.lock().unwrap();
        entries.retain(|(held, ..)| held != name);
        entries.push((name.to_string(), at, bytes));
    }

    /// A sandbox that ended holds nothing more.
    pub fn release(&self, name: &str) {
        self.entries
            .lock()
            .unwrap()
            .retain(|(held, ..)| held != name);
    }

    /// What the sandboxes started in the last [`ROOM_SETTLE`] before `now`
    /// may still grow into; older ones are dropped.
    pub fn recent(&self, now: Instant) -> u64 {
        let mut entries = self.entries.lock().unwrap();
        entries.retain(|(_, at, _)| now.saturating_duration_since(*at) < ROOM_SETTLE);
        entries.iter().map(|(_, _, bytes)| bytes).sum()
    }
}

/// The node's one ledger: sessions and checks start on the same machine.
pub fn ledger() -> &'static Ledger {
    static LEDGER: std::sync::OnceLock<Ledger> = std::sync::OnceLock::new();
    LEDGER.get_or_init(Ledger::default)
}

/// The fit rule: `available − reserve − recent ≥ needs`, with no
/// subtraction going below zero.
pub fn machine_fit(available: u64, reserve: u64, recent: u64, needs: u64) -> Fit {
    let free = available.saturating_sub(recent);
    Fit {
        free_memory: free,
        needs_memory: needs,
        reserve_memory: reserve,
        recent_memory: recent,
        fits: free >= reserve.saturating_add(needs),
        place: Place::Machine,
        ..Fit::default()
    }
}

/// Reads how much memory the machine that runs the sandboxes has available.
#[async_trait::async_trait]
pub trait MemoryReader: Send + Sync {
    async fn available(&self) -> Result<u64, String>;
}

/// What is kept free for the machine on `runtime`, and its key.
pub fn reserve(cfg: &Config, runtime: ProviderKind) -> (u64, &'static str) {
    let live = cfg.live();
    let (value, default, key) = match runtime {
        ProviderKind::Apple => (
            live.runtime.apple.reserve_memory.clone(),
            "2G",
            "runtime.apple.reserve_memory",
        ),
        _ => (
            live.runtime.podman.reserve_memory.clone(),
            "512M",
            "runtime.podman.reserve_memory",
        ),
    };
    let value = match value.trim() {
        "" => default.to_string(),
        set => set.to_string(),
    };
    (parse_size(&value).unwrap_or(0), key)
}

/// This node's machine, as Apple's and Podman's sandboxes see it.
#[derive(Clone)]
pub struct HostRoom {
    runtime: ProviderKind,
    /// The node's own, shared: a clone of a `Config` stops taking in edits
    /// (`config::live`), and `reserve_memory` is live.
    cfg: Arc<Config>,
    reader: Arc<dyn MemoryReader>,
}

impl HostRoom {
    pub fn new(runtime: ProviderKind, cfg: &Arc<Config>, reader: Arc<dyn MemoryReader>) -> Self {
        Self {
            runtime,
            cfg: cfg.clone(),
            reader,
        }
    }

    /// What one more sandbox needs, for a repository with `figure` as its
    /// own (`[[repo]] memory`).
    fn needs(&self, session: bool, figure: Option<u64>) -> super::memory::MemoryLimit {
        super::memory::limit(&self.cfg, self.runtime, figure, None, !session)
    }

    /// The memory a sandbox here is made with, for a repository with
    /// `figure` as its own: None to leave it to the runtime's `memory`, as
    /// for a repository that states none.
    pub fn sandbox_memory(&self, session: bool, figure: Option<u64>) -> Option<u64> {
        figure?;
        self.needs(session, figure).bytes
    }

    /// The figure of the repository a run's labels name, if it states one.
    pub fn figure_named(&self, repo: Option<&str>) -> Option<u64> {
        crate::provider::memory::repo_figure_named(&self.cfg, repo?)
    }

    /// Whether one more sandbox fits now. `Err` with why when the machine's
    /// memory could not be read, said at `warn` once.
    pub async fn fit(&self, session: bool, figure: Option<u64>) -> Result<Fit, String> {
        let available = self.reader.available().await.inspect_err(|why| {
            static SAID: AtomicBool = AtomicBool::new(false);
            if !SAID.swap(true, Ordering::Relaxed) {
                tracing::warn!(reason = %why, "this node's free memory could not be read, so sandboxes start without the check");
            }
        })?;
        let (reserve, reserve_key) = reserve(&self.cfg, self.runtime);
        let needs = self.needs(session, figure);
        let recent = ledger().recent(Instant::now());
        Ok(Fit {
            what: if session { "a session" } else { "a check" },
            memory_key: needs.key,
            reserve_key,
            harness_memory: needs.harness,
            ..machine_fit(available, reserve, recent, needs.bytes.unwrap_or(0))
        })
    }

    /// Before a check's or a preparation's sandbox is made: `Err` with the
    /// refusal when it does not fit; otherwise it is counted from now. A
    /// machine whose memory could not be read lets it start, as before.
    pub async fn admit(
        &self,
        name: &str,
        figure: Option<u64>,
    ) -> Result<(), crate::runner::RunnerError> {
        match self.fit(false, figure).await {
            Ok(fit) if !fit.fits => Err(crate::runner::RunnerError::Refused {
                reason: HOST_SHORT,
                message: fit.to_string(),
            }),
            Ok(fit) => {
                ledger().record(name, fit.needs_memory);
                Ok(())
            }
            Err(_) => Ok(()),
        }
    }

    /// A session's sandbox, placed already: counted from now.
    pub fn started(&self, name: &str, figure: Option<u64>) {
        ledger().record(name, self.needs(true, figure).bytes.unwrap_or(0));
    }
}

/// `MemAvailable` out of a `/proc/meminfo`, in bytes. Not `MemFree`, which
/// leaves out the cache the kernel gives back when asked.
pub fn mem_available(meminfo: &str) -> Result<u64, String> {
    let line = meminfo
        .lines()
        .find(|line| line.starts_with("MemAvailable:"))
        .ok_or("/proc/meminfo has no MemAvailable line")?;
    let mut parts = line.split_whitespace().skip(1);
    let number: u64 = parts
        .next()
        .and_then(|n| n.parse().ok())
        .ok_or_else(|| format!("/proc/meminfo's {line:?} is not a number of kB"))?;
    match parts.next() {
        Some("kB") | None => Ok(number * 1024),
        Some(unit) => Err(format!(
            "/proc/meminfo gives MemAvailable in {unit}, not kB"
        )),
    }
}

/// A Mac's memory available, from `host_statistics64(HOST_VM_INFO64)`'s
/// page counts: free, inactive, purgeable and speculative pages, which the
/// kernel hands out without swapping.
pub fn mac_available(free: u64, inactive: u64, purgeable: u64, speculative: u64, page: u64) -> u64 {
    (free + inactive + purgeable + speculative) * page
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    const GI: u64 = 1 << 30;

    #[test]
    fn a_sandbox_fits_in_what_is_left_after_the_reserve_and_recent_starts() {
        assert!(machine_fit(8 * GI, 2 * GI, 0, 6 * GI).fits);
        assert!(!machine_fit(8 * GI, 2 * GI, GI, 6 * GI).fits);
        let fit = machine_fit(8 * GI, 2 * GI, GI, 6 * GI);
        assert_eq!(fit.free_memory, 7 * GI);
        assert_eq!(fit.recent_memory, GI);
        // No limit set: only the reserve is held.
        assert!(machine_fit(3 * GI, 2 * GI, 0, 0).fits);
        assert!(!machine_fit(GI, 2 * GI, 0, 0).fits);
        // Nothing goes below zero.
        assert!(!machine_fit(GI, 2 * GI, 4 * GI, 1).fits);
        assert_eq!(machine_fit(GI, 2 * GI, 4 * GI, 1).free_memory, 0);
        assert!(machine_fit(0, 0, 0, 0).fits);
    }

    #[test]
    fn the_ledger_counts_recent_starts_until_they_settle_or_end() {
        let ledger = Ledger::default();
        let now = Instant::now();
        let long_ago = now
            .checked_sub(ROOM_SETTLE + Duration::from_secs(1))
            .unwrap();
        ledger.record_at("old", 4 * GI, long_ago);
        ledger.record_at("a", GI, now);
        ledger.record_at("b", 2 * GI, now);
        assert_eq!(ledger.recent(now), 3 * GI);
        ledger.release("a");
        assert_eq!(ledger.recent(now), 2 * GI);
        // The same sandbox recorded again is counted once.
        ledger.record_at("b", 2 * GI, now);
        assert_eq!(ledger.recent(now), 2 * GI);
        assert_eq!(ledger.recent(now + ROOM_SETTLE), 0);
    }

    #[test]
    fn mem_available_is_read_and_its_absence_is_an_error() {
        let meminfo = "MemTotal:       16303584 kB\nMemFree:          512000 kB\nMemAvailable:    8151792 kB\nBuffers:          102400 kB\n";
        assert_eq!(mem_available(meminfo).unwrap(), 8_151_792 * 1024);
        let missing = "MemTotal:       16303584 kB\nMemFree:          512000 kB\n";
        assert!(mem_available(missing).unwrap_err().contains("MemAvailable"));
        assert!(mem_available("MemAvailable: lots kB\n").is_err());
    }

    #[test]
    fn a_macs_available_memory_counts_the_pages_it_hands_out_without_swapping() {
        assert_eq!(mac_available(100, 200, 30, 20, 16384), 350 * 16384);
    }

    #[test]
    fn a_machines_fit_says_where_it_was_read_and_a_clusters_does_not() {
        let machine = serde_json::to_value(machine_fit(8 * GI, 2 * GI, GI, 3 * GI)).unwrap();
        assert_eq!(machine["place"], "machine");
        assert_eq!(machine["reserve_memory"], 2 * GI);
        assert_eq!(machine["recent_memory"], GI);
        let cluster = serde_json::to_value(Fit::default()).unwrap();
        assert!(cluster.get("place").is_none(), "{cluster}");
        assert!(cluster.get("reserve_memory").is_none(), "{cluster}");
    }

    #[test]
    fn the_refusal_names_the_figures_and_the_keys() {
        let fit = Fit {
            what: "a check",
            memory_key: "runtime.apple.memory",
            reserve_key: "runtime.apple.reserve_memory",
            ..machine_fit(4 * GI + GI / 10, 2 * GI, 0, 3 * GI)
        };
        assert_eq!(
            fit.to_string(),
            "this node's machine is short of memory for a check: needs 3 Gi \
             (runtime.apple.memory) and 2 Gi kept for the host \
             (runtime.apple.reserve_memory); 4.1 Gi is free"
        );
    }

    #[test]
    fn a_sessions_refusal_says_its_parts_and_the_key_behind_each() {
        let fit = Fit {
            what: "a session",
            memory_key: "repo.memory",
            reserve_key: "runtime.apple.reserve_memory",
            harness_memory: GI,
            ..machine_fit(4 * GI, 2 * GI, 0, 3 * GI)
        };
        assert_eq!(
            fit.to_string(),
            "this node's machine is short of memory for a session: needs 3 Gi \
             (1 Gi harness + 2 Gi, repo.memory) and 2 Gi kept for the host \
             (runtime.apple.reserve_memory); 4 Gi is free"
        );
    }

    #[test]
    fn a_repositorys_figure_sizes_what_a_session_needs_here() {
        struct Plenty;
        #[async_trait::async_trait]
        impl MemoryReader for Plenty {
            async fn available(&self) -> Result<u64, String> {
                Ok(64 * GI)
            }
        }
        let mut cfg = Config::default();
        cfg.runtime.apple.memory = "6G".into();
        let room = HostRoom::new(ProviderKind::Apple, &Arc::new(cfg), Arc::new(Plenty));
        assert_eq!(room.needs(true, None).bytes, Some(6 * GI));
        assert_eq!(room.needs(false, None).bytes, Some(6 * GI));
        assert_eq!(room.sandbox_memory(true, None), None);
        // mavride at 2G: a 3G session and a 2G check.
        let needs = room.needs(true, Some(2 * GI));
        assert_eq!((needs.bytes, needs.harness), (Some(3 * GI), GI));
        assert_eq!(room.needs(false, Some(2 * GI)).bytes, Some(2 * GI));
        assert_eq!(room.sandbox_memory(true, Some(2 * GI)), Some(3 * GI));
        assert_eq!(room.sandbox_memory(false, Some(2 * GI)), Some(2 * GI));
    }

    /// A machine with a fixed amount available.
    struct Available(u64);

    #[async_trait::async_trait]
    impl MemoryReader for Available {
        async fn available(&self) -> Result<u64, String> {
            Ok(self.0)
        }
    }

    /// The node's config, and a way to save `text` as its file and take in
    /// its live keys, as a save from Settings does.
    pub(crate) fn editable(boot: &str) -> (Arc<Config>, impl Fn(&str), tempfile::TempDir) {
        let load = |text: &str| Config::from_toml(text, std::path::Path::new("node.toml")).unwrap();
        let cfg = Arc::new(load(boot));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("node.toml");
        let node = cfg.clone();
        let save = move |text: &str| {
            std::fs::write(&path, text).unwrap();
            node.apply_live_at(
                &path,
                &load(text),
                &crate::config::edit::hash(text.as_bytes()),
            );
        };
        (cfg, save, dir)
    }

    /// #1568: a room made before `reserve_memory` is edited admits by the
    /// edited reserve, as the room a runtime's runners hold does; clearing
    /// it brings back the runtime's default, and `memory`, which waits for a
    /// restart, keeps the value the node started with.
    #[tokio::test]
    async fn an_edited_reserve_reaches_a_room_made_before_it() {
        const MI: u64 = 1 << 20;
        for (runtime, table, key, default) in [
            (
                ProviderKind::Apple,
                "apple",
                "runtime.apple.reserve_memory",
                2 * GI,
            ),
            (
                ProviderKind::Podman,
                "podman",
                "runtime.podman.reserve_memory",
                512 * MI,
            ),
        ] {
            let boot = format!("[runtime.{table}]\nmemory = \"2G\"\n");
            let (cfg, save, _dir) = editable(&boot);
            // Short of a 2G check by a byte with the default reserve.
            let room = HostRoom::new(runtime, &cfg, Arc::new(Available(2 * GI + default - 1)));
            let name = format!("reserve-edit-{table}");

            let before = room.fit(false, None).await.unwrap();
            assert_eq!((before.reserve_memory, before.reserve_key), (default, key));
            assert!(!before.fits, "{table}");
            assert!(room.admit(&name, None).await.is_err(), "{table}");

            save(&format!(
                "[runtime.{table}]\nmemory = \"8G\"\nreserve_memory = \"1MB\"\n"
            ));
            let after = room.fit(false, None).await.unwrap();
            assert_eq!((after.reserve_memory, after.reserve_key), (MI, key));
            assert_eq!(
                after.needs_memory,
                2 * GI,
                "{table}: memory waits for a restart"
            );
            assert!(after.fits, "{table}");
            room.admit(&name, None).await.unwrap();
            ledger().release(&name);

            save(&boot);
            assert_eq!(room.fit(false, None).await.unwrap().reserve_memory, default);
        }
    }
}
