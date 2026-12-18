//! The harness bundle the node mounts into every sandbox: `tracon-sandbox`,
//! `tracon-agent` and Claude Code for one architecture, as
//! `scripts/harness-bundle.sh` assembles it and a release publishes it.
//!
//! On Podman and Apple, and Kubernetes over the sandbox protocol, with no
//! `[sandbox] bundle`, the node fetches the bundle of its own version and architecture from the
//! release, checks it, and keeps it under its state directory
//! (`bundles/<version>/<arch>`). The boundary's own converge does this at
//! start and whenever the definitions move, so a node that was updated mounts
//! the new release's bundle without anyone fetching it. A `[sandbox] bundle`
//! directory, for a node offline or running its own builds, always wins.
//!
//! What is checked, before anything is mounted:
//!
//! - the tarball against the `.sha256` published beside it;
//! - every entry of the tarball: a directory or a regular file under
//!   `<version>/<arch>/`, nothing else;
//! - the manifest: this version and architecture, every component's digest,
//!   every file in `bin/` named by it, and `tracon-sandbox` among them.
//!
//! A cached bundle is checked the same way at every start, so one that was
//! altered on disk is fetched again rather than mounted.

use std::collections::BTreeMap;
use std::io::Read as _;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use sha2::{Digest as _, Sha256};

use crate::config::Config;

/// Where in the state directory fetched bundles are kept.
pub const DIR: &str = "bundles";

/// How long one download may take: a bundle is a few hundred megabytes.
pub(crate) const FETCH_TIMEOUT: Duration = Duration::from_secs(15 * 60);

#[derive(Debug, thiserror::Error)]
pub enum BundleError {
    #[error("no bundle is published for {0}")]
    UnsupportedArch(String),
    #[error("fetch {url}: {error}")]
    Fetch { url: String, error: String },
    #[error("the bundle {name} does not match its .sha256 ({got}, expected {expected})")]
    Digest {
        name: String,
        got: String,
        expected: String,
    },
    #[error("the bundle is malformed: {0}")]
    Malformed(String),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}

/// The architecture name a bundle is published under for this host.
pub fn host_arch() -> Option<&'static str> {
    match std::env::consts::ARCH {
        "x86_64" => Some("amd64"),
        "aarch64" => Some("arm64"),
        _ => None,
    }
}

/// The bundle this node's sandboxes mount: `[sandbox] bundle` when set,
/// else the one the node fetches for itself (a pod-hosted node's init
/// containers copy it in). `None` on an architecture no release is built
/// for.
pub fn effective(cfg: &Config) -> Option<PathBuf> {
    if let Some(bundle) = &cfg.sandbox.bundle {
        return Some(bundle.clone());
    }
    host_arch().map(|arch| managed_dir(&Config::state_dir(), env!("CARGO_PKG_VERSION"), arch))
}

/// Whether the node fetches its bundle rather than being given one.
pub fn managed(cfg: &Config) -> bool {
    cfg.sandbox.bundle.is_none()
}

pub fn managed_dir(state_dir: &Path, version: &str, arch: &str) -> PathBuf {
    state_dir.join(DIR).join(version).join(arch)
}

/// What `manifest.json` says. Unknown fields are allowed: a later bundle may
/// say more about a component.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct Manifest {
    pub schema: u32,
    pub version: String,
    pub arch: String,
    pub components: BTreeMap<String, ManifestComponent>,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct ManifestComponent {
    pub path: String,
    pub version: String,
    pub sha256: String,
}

/// What the installed bundle says its components are, as the node records
/// its harnesses' versions: read from the `manifest.json` of the bundle its
/// sandboxes mount ([`effective`]), which the node checked against its
/// `.sha256` and digests when it installed it, and checks again at each
/// start. No sandbox is started for this.
///
/// `None` while no bundle is installed (nothing there yet, as while the node
/// fetches it): no version is known, and none is a mismatch. A bundle that
/// is there but whose manifest cannot be read is `Err`, which the node
/// records as an unknown version and so as a mismatch.
pub fn installed_versions(cfg: &Config) -> Option<Result<BTreeMap<String, String>, String>> {
    let dir = effective(cfg)?;
    manifest_versions(&dir)
}

/// [`installed_versions`] for the bundle at `dir`.
pub fn manifest_versions(dir: &Path) -> Option<Result<BTreeMap<String, String>, String>> {
    let path = dir.join("manifest.json");
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(_) if !dir.join("bin/tracon-sandbox").is_file() => return None,
        Err(e) => return Some(Err(format!("{}: {e}", path.display()))),
    };
    Some(
        serde_json::from_str::<Manifest>(&text)
            .map(|manifest| {
                manifest
                    .components
                    .into_iter()
                    .map(|(name, component)| (name, component.version))
                    .collect()
            })
            .map_err(|e| format!("{}: {e}", path.display())),
    )
}

pub(crate) fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    Ok(hex::encode(hash.finalize()))
}

/// A path inside a bundle: relative, and made of plain names only.
pub(crate) fn plain(path: &Path) -> bool {
    !path.as_os_str().is_empty() && path.components().all(|c| matches!(c, Component::Normal(_)))
}

/// Check one unpacked `<version>/<arch>` directory against its manifest.
pub fn verify_dir(dir: &Path, version: &str, arch: &str) -> Result<Manifest, BundleError> {
    let bad = |why: String| BundleError::Malformed(format!("{}: {why}", dir.display()));
    let text = std::fs::read_to_string(dir.join("manifest.json"))
        .map_err(|e| bad(format!("manifest.json: {e}")))?;
    let manifest: Manifest =
        serde_json::from_str(&text).map_err(|e| bad(format!("manifest.json: {e}")))?;
    if manifest.schema != 1 {
        return Err(bad(format!("manifest schema {}", manifest.schema)));
    }
    if manifest.version != version || manifest.arch != arch {
        return Err(bad(format!(
            "the manifest is for {} {}, not {version} {arch}",
            manifest.version, manifest.arch
        )));
    }
    let mut listed = std::collections::BTreeSet::new();
    for (name, component) in &manifest.components {
        let path = Path::new(&component.path);
        if !plain(path) {
            return Err(bad(format!("{name} has the path {:?}", component.path)));
        }
        let file = dir.join(path);
        let meta = std::fs::symlink_metadata(&file)
            .map_err(|e| bad(format!("{}: {e}", component.path)))?;
        if !meta.file_type().is_file() {
            return Err(bad(format!("{} is not a regular file", component.path)));
        }
        let got = sha256_file(&file)?;
        if !got.eq_ignore_ascii_case(&component.sha256) {
            return Err(bad(format!(
                "{} has sha256 {got}, the manifest says {}",
                component.path, component.sha256
            )));
        }
        listed.insert(component.path.clone());
    }
    for entry in std::fs::read_dir(dir.join("bin")).map_err(|e| bad(format!("bin: {e}")))? {
        let entry = entry?;
        let path = format!("bin/{}", entry.file_name().to_string_lossy());
        if !listed.contains(&path) {
            return Err(bad(format!("{path} is not in the manifest")));
        }
    }
    if !manifest.components.contains_key("tracon-sandbox") {
        return Err(bad(
            "it has no tracon-sandbox (a release from before the sandbox protocol)".into(),
        ));
    }
    Ok(manifest)
}

/// The `.sha256` beside a tarball: its digest, held to the tarball's name
/// when it names one.
pub(crate) fn expected_digest(text: &str, name: &str) -> Result<String, BundleError> {
    let mut fields = text.split_whitespace();
    let digest = fields.next().unwrap_or_default();
    if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(BundleError::Malformed(format!(
            "{name}.sha256 holds no digest"
        )));
    }
    if let Some(named) = fields.next() {
        if named.trim_start_matches('*') != name {
            return Err(BundleError::Malformed(format!(
                "{name}.sha256 is for {named}"
            )));
        }
    }
    Ok(digest.to_ascii_lowercase())
}

/// Unpack `tarball` into `into`, refusing anything but directories and
/// regular files under `<version>/<arch>/`.
fn unpack(tarball: &Path, into: &Path, version: &str, arch: &str) -> Result<(), BundleError> {
    use std::os::unix::fs::PermissionsExt as _;
    let root = Path::new(version).join(arch);
    let file = std::fs::File::open(tarball)?;
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(file));
    for entry in archive
        .entries()
        .map_err(|e| BundleError::Malformed(e.to_string()))?
    {
        let mut entry = entry.map_err(|e| BundleError::Malformed(e.to_string()))?;
        let path = entry
            .path()
            .map_err(|e| BundleError::Malformed(e.to_string()))?
            .into_owned();
        let path = path.strip_prefix("./").unwrap_or(&path).to_path_buf();
        let kind = entry.header().entry_type();
        if kind.is_pax_local_extensions() || kind.is_pax_global_extensions() {
            continue;
        }
        if !plain(&path) || !(path.starts_with(&root) || root.starts_with(&path)) {
            return Err(BundleError::Malformed(format!(
                "the tarball holds {}",
                path.display()
            )));
        }
        let dest = into.join(&path);
        if kind.is_dir() {
            std::fs::create_dir_all(&dest)?;
            std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o755))?;
        } else if kind.is_file() {
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let mut out = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&dest)?;
            std::io::copy(&mut entry, &mut out)?;
            let executable = path.parent() == Some(&root.join("bin"));
            let mode = if executable { 0o755 } else { 0o644 };
            std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(mode))?;
        } else {
            return Err(BundleError::Malformed(format!(
                "{} is neither a file nor a directory",
                path.display()
            )));
        }
    }
    Ok(())
}

/// How much one tarball may unpack to: a bound against an archive that
/// inflates without end.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Limits {
    pub entries: usize,
    pub bytes: u64,
}

impl Limits {
    /// No bound beyond the disk's: for an archive of the node's own release.
    pub const NONE: Limits = Limits {
        entries: usize::MAX,
        bytes: u64::MAX,
    };
}

/// Unpack `tarball` into `into`, refusing anything but directories and
/// regular files under `root` (empty: anywhere plain), and more than
/// `limits`. A file `keep_exec` names (by its path in the tarball) keeps
/// whether the tarball marked it executable; every other file is 0644, and
/// every directory 0755.
pub(crate) fn unpack_tree(
    tarball: &Path,
    into: &Path,
    root: &Path,
    keep_exec: impl Fn(&Path) -> bool,
    limits: Limits,
) -> Result<(), BundleError> {
    use std::os::unix::fs::PermissionsExt as _;
    let file = std::fs::File::open(tarball)?;
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(file));
    let malformed = |e: std::io::Error| BundleError::Malformed(e.to_string());
    let (mut entries, mut bytes) = (0usize, 0u64);
    for entry in archive.entries().map_err(malformed)? {
        let mut entry = entry.map_err(malformed)?;
        let path = entry.path().map_err(malformed)?.into_owned();
        let path = path.strip_prefix("./").unwrap_or(&path).to_path_buf();
        let kind = entry.header().entry_type();
        if kind.is_pax_local_extensions() || kind.is_pax_global_extensions() {
            continue;
        }
        // `./` itself, as `tar -C dir .` writes it.
        if path.as_os_str().is_empty() && kind.is_dir() && root.as_os_str().is_empty() {
            continue;
        }
        entries += 1;
        if entries > limits.entries {
            return Err(BundleError::Malformed(format!(
                "the tarball holds more than {} entries",
                limits.entries
            )));
        }
        if !plain(&path) || !(path.starts_with(root) || root.starts_with(&path)) {
            return Err(BundleError::Malformed(format!(
                "the tarball holds {}",
                path.display()
            )));
        }
        let dest = into.join(&path);
        if kind.is_dir() {
            std::fs::create_dir_all(&dest)?;
            std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o755))?;
        } else if kind.is_file() {
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let mut out = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&dest)?;
            let left = limits.bytes - bytes;
            let copied = std::io::copy(&mut (&mut entry).take(left.saturating_add(1)), &mut out)?;
            bytes += copied;
            if copied > left {
                return Err(BundleError::Malformed(format!(
                    "the tarball unpacks to more than {} bytes",
                    limits.bytes
                )));
            }
            let executable =
                keep_exec(&path) && entry.header().mode().map_err(malformed)? & 0o111 != 0;
            let mode = if executable { 0o755 } else { 0o644 };
            std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(mode))?;
        } else {
            return Err(BundleError::Malformed(format!(
                "{} is neither a file nor a directory",
                path.display()
            )));
        }
    }
    Ok(())
}

/// The digest `checksums.txt` gives `name`: one `<sha256>  [*]<name>` line,
/// and exactly one.
pub(crate) fn digest_in_checksums(text: &str, name: &str) -> Result<String, BundleError> {
    let mut found = None;
    for line in text.lines() {
        let mut fields = line.split_whitespace();
        let (Some(digest), Some(named)) = (fields.next(), fields.next()) else {
            continue;
        };
        if named.trim_start_matches('*') != name {
            continue;
        }
        if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(BundleError::Malformed(format!(
                "checksums.txt gives {name} no digest"
            )));
        }
        if found.is_some() {
            return Err(BundleError::Malformed(format!(
                "checksums.txt lists {name} twice"
            )));
        }
        found = Some(digest.to_ascii_lowercase());
    }
    found.ok_or_else(|| BundleError::Malformed(format!("checksums.txt does not list {name}")))
}

pub(crate) async fn download(
    client: &reqwest::Client,
    url: &str,
    to: &Path,
) -> Result<(), BundleError> {
    fetch_to(client, url, to, None).await
}

/// [`download`], told to [`fetching`] as it goes and logged: where from and
/// how big at the start, how far every [`LOG_EVERY`] or quarter, and when it
/// is done. A bundle is a few hundred megabytes, minutes on a slow line.
pub(crate) async fn download_tracked(
    client: &reqwest::Client,
    url: &str,
    to: &Path,
    fetch: &Fetch,
) -> Result<(), BundleError> {
    fetch_to(client, url, to, Some(fetch)).await
}

async fn fetch_to(
    client: &reqwest::Client,
    url: &str,
    to: &Path,
    fetch: Option<&Fetch>,
) -> Result<(), BundleError> {
    use tokio::io::AsyncWriteExt as _;
    let failed = |error: String| BundleError::Fetch {
        url: url.to_string(),
        error,
    };
    let mut response = client
        .get(url)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| failed(e.to_string()))?;
    let total = response.content_length();
    let started = std::time::Instant::now();
    let mut pace = Pace::new(total, started);
    if let Some(fetch) = fetch {
        fetch.update(|p| p.total = total);
        tracing::info!(
            what = %fetch.what,
            host = %host_of(url),
            size = %total.map_or_else(|| "unknown".to_string(), megabytes),
            "downloading"
        );
    }
    let mut got = 0u64;
    let mut out = tokio::fs::File::create(to).await?;
    while let Some(chunk) = response.chunk().await.map_err(|e| failed(e.to_string()))? {
        out.write_all(&chunk).await?;
        got += chunk.len() as u64;
        let Some(fetch) = fetch else { continue };
        fetch.update(|p| p.got = got);
        if pace.due(got, std::time::Instant::now()) {
            tracing::info!(
                what = %fetch.what,
                so_far = %megabytes(got),
                of = %total.map_or_else(|| "unknown".to_string(), megabytes),
                "still downloading"
            );
        }
    }
    out.flush().await?;
    if let Some(fetch) = fetch {
        tracing::info!(
            what = %fetch.what,
            size = %megabytes(got),
            secs = started.elapsed().as_secs(),
            "downloaded"
        );
    }
    Ok(())
}

/// How often a download says how far it has got, at least.
const LOG_EVERY: Duration = Duration::from_secs(10);

/// When a download is worth another line: each quarter of a known size, and
/// every [`LOG_EVERY`] whatever the size.
struct Pace {
    total: Option<u64>,
    last: std::time::Instant,
    quarter: u64,
}

impl Pace {
    fn new(total: Option<u64>, now: std::time::Instant) -> Self {
        Self {
            total: total.filter(|t| *t > 0),
            last: now,
            quarter: 0,
        }
    }

    /// Whether `got` bytes at `now` is a line. The whole is not one: the
    /// download's own last line says it.
    fn due(&mut self, got: u64, now: std::time::Instant) -> bool {
        let quarter = self
            .total
            .map_or(0, |total| got.saturating_mul(4) / total)
            .min(4);
        let next_quarter = quarter > self.quarter && quarter < 4;
        let due = next_quarter || now.duration_since(self.last) >= LOG_EVERY;
        self.quarter = self.quarter.max(quarter);
        if due {
            self.last = now;
        }
        due
    }
}

fn megabytes(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / 1_000_000.0)
}

/// The host a URL names, for a log line; the URL itself when it names none.
pub(crate) fn host_of(url: &str) -> String {
    reqwest::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_string))
        .unwrap_or_else(|| url.to_string())
}

/// How far one fetch has got, as [`fetching`] tells it.
#[derive(Debug, Clone, Default)]
struct Progress {
    got: u64,
    total: Option<u64>,
    /// Downloaded; being checked and unpacked.
    checking: bool,
}

/// The fetches under way in this process, by [`Fetch`].
static FETCHES: std::sync::Mutex<BTreeMap<u64, (String, Progress)>> =
    std::sync::Mutex::new(BTreeMap::new());

static NEXT_FETCH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// One bundle being fetched, known to [`fetching`] until it is dropped: a
/// fetch cut short (its task dropped, the node stopping) is no longer said
/// to be under way.
pub(crate) struct Fetch {
    id: u64,
    /// What is fetched, as a sentence names it: "the 0.52.0 harness bundle".
    what: String,
}

impl Fetch {
    pub(crate) fn start(what: impl Into<String>) -> Self {
        let id = NEXT_FETCH.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let what = what.into();
        if let Ok(mut fetches) = FETCHES.lock() {
            fetches.insert(id, (what.clone(), Progress::default()));
        }
        Self { id, what }
    }

    fn update(&self, change: impl FnOnce(&mut Progress)) {
        if let Ok(mut fetches) = FETCHES.lock() {
            if let Some((_, progress)) = fetches.get_mut(&self.id) {
                change(progress);
            }
        }
    }

    /// Downloaded: what is left is checking and unpacking it.
    pub(crate) fn checking(&self) {
        self.update(|p| p.checking = true);
    }
}

impl Drop for Fetch {
    fn drop(&mut self) {
        if let Ok(mut fetches) = FETCHES.lock() {
            fetches.remove(&self.id);
        }
    }
}

/// What the node is fetching right now and how far it has got, in words a
/// check shows while it waits: "fetching the 0.52.0 harness bundle (31.2 MB
/// of 118.0 MB)". `None` when nothing is being fetched.
pub fn fetching() -> Option<String> {
    let fetches = FETCHES.lock().ok()?;
    let said: Vec<String> = fetches
        .values()
        .map(|(what, progress)| describe(what, progress))
        .collect();
    (!said.is_empty()).then(|| said.join("; "))
}

fn describe(what: &str, progress: &Progress) -> String {
    match (progress.checking, progress.got, progress.total) {
        (true, ..) => format!("checking and unpacking {what}"),
        (false, 0, _) => format!("fetching {what}"),
        (false, got, Some(total)) => format!(
            "fetching {what} ({} of {})",
            megabytes(got),
            megabytes(total)
        ),
        (false, got, None) => format!("fetching {what} ({} so far)", megabytes(got)),
    }
}

/// A tarball named `name` whose sha256 is `expected`, left complete in
/// another `.incoming-*` directory under `root` by a fetch that was cut
/// short (the node killed while it unpacked), linked to `to` rather than
/// fetched again. `false` when there is none: a partial one does not match.
pub(crate) async fn reuse_incoming(
    root: &Path,
    own: &Path,
    name: &str,
    expected: &str,
    to: &Path,
) -> bool {
    let (root, own, name, expected, to) = (
        root.to_path_buf(),
        own.to_path_buf(),
        name.to_string(),
        expected.to_string(),
        to.to_path_buf(),
    );
    tokio::task::spawn_blocking(move || {
        let Ok(entries) = std::fs::read_dir(&root) else {
            return false;
        };
        for entry in entries.flatten() {
            let dir = entry.path();
            if dir == own || !entry.file_name().to_string_lossy().starts_with(".incoming-") {
                continue;
            }
            let left = dir.join(&name);
            if !left.is_file() || sha256_file(&left).ok().as_deref() != Some(expected.as_str()) {
                continue;
            }
            // Linked, not moved: a fetch still running in another process
            // keeps its own.
            if std::fs::hard_link(&left, &to).is_ok() || std::fs::copy(&left, &to).is_ok() {
                tracing::info!(tarball = %left.display(), "reusing a download an interrupted fetch left complete");
                return true;
            }
        }
        false
    })
    .await
    .unwrap_or(false)
}

/// What [`ensure_at`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ensured {
    /// The cached bundle checked out.
    Cached(PathBuf),
    /// It was fetched (again, if the cached one did not check out).
    Fetched(PathBuf),
}

impl Ensured {
    pub fn path(&self) -> &Path {
        match self {
            Ensured::Cached(path) | Ensured::Fetched(path) => path,
        }
    }
}

/// The bundle of `version` for `arch` under `state_dir`, fetched from
/// `release_url` unless the one there checks out.
pub async fn ensure_at(
    client: &reqwest::Client,
    release_url: &str,
    state_dir: &Path,
    version: &str,
    arch: &str,
) -> Result<Ensured, BundleError> {
    let dest = managed_dir(state_dir, version, arch);
    if dest.is_dir() {
        let check = dest.clone();
        let (v, a) = (version.to_string(), arch.to_string());
        match tokio::task::spawn_blocking(move || verify_dir(&check, &v, &a))
            .await
            .map_err(|e| BundleError::Malformed(e.to_string()))?
        {
            Ok(_) => return Ok(Ensured::Cached(dest)),
            Err(error) => {
                tracing::warn!(bundle = %dest.display(), %error, "the cached harness bundle does not check out; fetching it again")
            }
        }
    }
    let root = state_dir.join(DIR);
    std::fs::create_dir_all(&root)?;
    let incoming = tempfile::Builder::new()
        .prefix(".incoming-")
        .tempdir_in(&root)?;
    let name = format!("tracon-bundle-{version}-{arch}.tar.gz");
    let base = format!("{}/v{version}", release_url.trim_end_matches('/'));
    let tarball = incoming.path().join(&name);
    let sums = incoming.path().join(format!("{name}.sha256"));
    let fetch = Fetch::start(format!("the {version} harness bundle"));
    tracing::info!(version, arch, host = %host_of(release_url), "fetching the harness bundle");
    download(client, &format!("{base}/{name}.sha256"), &sums).await?;
    let expected = expected_digest(&tokio::fs::read_to_string(&sums).await?, &name)?;
    if !reuse_incoming(&root, incoming.path(), &name, &expected, &tarball).await {
        download_tracked(client, &format!("{base}/{name}"), &tarball, &fetch).await?;
    }
    fetch.checking();
    let unpacked = incoming.path().join("unpacked");
    let (v, a) = (version.to_string(), arch.to_string());
    let checked = unpacked.clone();
    tokio::task::spawn_blocking(move || -> Result<(), BundleError> {
        let got = sha256_file(&tarball)?;
        if got != expected {
            return Err(BundleError::Digest {
                name,
                got,
                expected,
            });
        }
        unpack(&tarball, &checked, &v, &a)?;
        verify_dir(&checked.join(&v).join(&a), &v, &a).map(|_| ())
    })
    .await
    .map_err(|e| BundleError::Malformed(e.to_string()))??;
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if dest.exists() {
        std::fs::remove_dir_all(&dest)?;
    }
    std::fs::rename(unpacked.join(version).join(arch), &dest)?;
    tracing::info!(version, arch, bundle = %dest.display(), "the harness bundle checks out against its .sha256 and manifest; installed");
    Ok(Ensured::Fetched(dest))
}

/// Every fetched bundle but `keep_version`'s: what a node of this version
/// will never mount again. A sandbox does not outlive the node process that
/// started it, so none is still using one. The service bundles beside them
/// are superseded on their own (`crate::service_bundle`).
pub fn superseded(state_dir: &Path, keep_version: &str) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(state_dir.join(DIR)) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy() != keep_version)
        .filter(|entry| entry.file_name() != crate::service_bundle::DIR)
        // A download, maybe another process's still under way: the sweep
        // removes one once it is a day old (`crate::gc`).
        .filter(|entry| {
            !entry
                .file_name()
                .to_string_lossy()
                .starts_with(".incoming-")
        })
        .filter(|entry| entry.path().is_dir())
        .map(|entry| entry.path())
        .collect()
}

/// The node's own bundle, fetched if it has to be, and the bundles of other
/// versions removed. `Ok(None)` when the node is given its bundle.
pub async fn ensure(cfg: &Config) -> Result<Option<Ensured>, BundleError> {
    if !managed(cfg) {
        return Ok(None);
    }
    // The old bundles go first: on a nearly full volume the space they hold
    // is what the new one is fetched into, and a fetch that failed for want
    // of it would otherwise leave them in place for every retry.
    remove_superseded(&Config::state_dir(), env!("CARGO_PKG_VERSION"));
    ensure_release(cfg).await.map(Some)
}

/// Removes [`superseded`] bundles, each logged, and the tars served from
/// them.
pub fn remove_superseded(state_dir: &Path, keep_version: &str) {
    for old in superseded(state_dir, keep_version) {
        match remove_with_served_tars(&old, &state_dir.join(DIR)) {
            Ok(()) => {
                tracing::info!(bundle = %old.display(), "removed a harness bundle of another version")
            }
            Err(error) => {
                tracing::warn!(bundle = %old.display(), %error, "could not remove an old harness bundle")
            }
        }
    }
}

/// The file name, under the served directory, of the tar of the bundle at
/// `dir`, for a runtime that serves its sandboxes the bundle rather than
/// mounting it: keyed by the directory's path, so each release's bundle
/// directory gets its own and `crate::gc` can tell which ones are still
/// served.
pub fn served_tar_name(dir: &Path) -> String {
    let key = hex::encode(Sha256::digest(dir.as_os_str().as_encoded_bytes()));
    format!("served-{}.tar", &key[..16])
}

/// Removes a bundle's version directory and, from `served`, the tar packed
/// from each of its architectures' directories ([`served_tar_name`]), which
/// nothing will serve
/// again either. Without this a Kubernetes node keeps every past release's
/// tar until a `tracon gc` sweep.
pub fn remove_with_served_tars(version_dir: &Path, served: &Path) -> std::io::Result<()> {
    let tars: Vec<PathBuf> = std::fs::read_dir(version_dir)?
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .map(|entry| served.join(served_tar_name(&entry.path())))
        .collect();
    std::fs::remove_dir_all(version_dir)?;
    for tar in tars {
        match std::fs::remove_file(&tar) {
            Ok(()) => {
                tracing::info!(tar = %tar.display(), "removed the served tar of an old bundle")
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                tracing::warn!(tar = %tar.display(), %error, "could not remove the served tar of an old bundle")
            }
        }
    }
    Ok(())
}

/// This release's bundle for this host, fetched into the node's own place
/// for it if it has to be, whether or not the node's sandboxes run it yet:
/// what `tracon sandbox probe` runs when it is given no bundle.
pub async fn ensure_release(cfg: &Config) -> Result<Ensured, BundleError> {
    let arch =
        host_arch().ok_or_else(|| BundleError::UnsupportedArch(std::env::consts::ARCH.into()))?;
    let client = reqwest::Client::builder()
        .timeout(FETCH_TIMEOUT)
        .build()
        .map_err(|e| BundleError::Fetch {
            url: cfg.sandbox.release_url(),
            error: e.to_string(),
        })?;
    let version = env!("CARGO_PKG_VERSION");
    ensure_at(
        &client,
        &cfg.sandbox.release_url(),
        &Config::state_dir(),
        version,
        arch,
    )
    .await
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A bundle as `scripts/harness-bundle.sh` lays it out, as a tarball and
    /// its `.sha256`, built from `files` (name → content) under `bin/`.
    pub(crate) fn tarball(
        dir: &Path,
        version: &str,
        arch: &str,
        files: &[(&str, &[u8])],
    ) -> (PathBuf, PathBuf) {
        let mut components = serde_json::Map::new();
        for (name, content) in files {
            components.insert(
                name.to_string(),
                serde_json::json!({
                    "path": format!("bin/{name}"),
                    "version": version,
                    "sha256": hex::encode(Sha256::digest(content)),
                }),
            );
        }
        let manifest = serde_json::to_vec_pretty(&serde_json::json!({
            "schema": 1, "version": version, "arch": arch, "components": components,
        }))
        .unwrap();
        let name = format!("tracon-bundle-{version}-{arch}.tar.gz");
        let path = dir.join(&name);
        let gz = flate2::write::GzEncoder::new(
            std::fs::File::create(&path).unwrap(),
            flate2::Compression::fast(),
        );
        let mut builder = tar::Builder::new(gz);
        let mut add = |path: String, content: &[u8], mode: u32| {
            let mut header = tar::Header::new_ustar();
            header.set_size(content.len() as u64);
            header.set_mode(mode);
            header.set_entry_type(tar::EntryType::Regular);
            builder.append_data(&mut header, path, content).unwrap();
        };
        add(format!("{version}/{arch}/manifest.json"), &manifest, 0o644);
        for (name, content) in files {
            add(format!("{version}/{arch}/bin/{name}"), content, 0o755);
        }
        builder.into_inner().unwrap().finish().unwrap();
        let sums = dir.join(format!("{name}.sha256"));
        std::fs::write(&sums, format!("{}  {name}\n", sha256_file(&path).unwrap())).unwrap();
        (path, sums)
    }

    pub(crate) const FILES: &[(&str, &[u8])] = &[
        ("tracon-sandbox", b"sandbox"),
        ("tracon-agent", b"agent"),
        ("claude", b"claude"),
    ];

    /// Serves `dir` as a release server would: `/v<version>/<file>`.
    pub(crate) async fn serve(
        dir: PathBuf,
    ) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        use axum::extract::Path as AxPath;
        let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = asked.clone();
        let app = axum::Router::new().route(
            "/{tag}/{file}",
            axum::routing::get(move |AxPath((tag, file)): AxPath<(String, String)>| {
                let dir = dir.clone();
                let seen = seen.clone();
                async move {
                    seen.lock().unwrap().push(format!("{tag}/{file}"));
                    match std::fs::read(dir.join(&tag).join(&file)) {
                        Ok(bytes) => (axum::http::StatusCode::OK, bytes),
                        Err(_) => (axum::http::StatusCode::NOT_FOUND, Vec::new()),
                    }
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (format!("http://{addr}"), asked)
    }

    fn publish(release: &Path, version: &str, files: &[(&str, &[u8])]) {
        let dir = release.join(format!("v{version}"));
        std::fs::create_dir_all(&dir).unwrap();
        tarball(&dir, version, "amd64", files);
    }

    #[tokio::test]
    async fn a_bundle_is_fetched_checked_cached_and_fetched_again_for_a_new_version() {
        let release = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        publish(release.path(), "1.0.0", FILES);
        publish(release.path(), "1.1.0", FILES);
        let (url, asked) = serve(release.path().to_path_buf()).await;
        let client = reqwest::Client::new();

        let first = ensure_at(&client, &url, state.path(), "1.0.0", "amd64")
            .await
            .unwrap();
        assert!(matches!(first, Ensured::Fetched(_)), "{first:?}");
        let dir = first.path().to_path_buf();
        assert_eq!(dir, managed_dir(state.path(), "1.0.0", "amd64"));
        assert_eq!(
            std::fs::read(dir.join("bin/tracon-sandbox")).unwrap(),
            b"sandbox"
        );
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(dir.join("bin/claude"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o755);

        // A restart of the same version uses what it has.
        let again = ensure_at(&client, &url, state.path(), "1.0.0", "amd64")
            .await
            .unwrap();
        assert_eq!(again, Ensured::Cached(dir.clone()));
        assert_eq!(
            asked.lock().unwrap().len(),
            2,
            "{:?}",
            asked.lock().unwrap()
        );

        // An update: the new version's bundle, with nobody asking for it,
        // and the old one is then superseded.
        let updated = ensure_at(&client, &url, state.path(), "1.1.0", "amd64")
            .await
            .unwrap();
        assert!(matches!(updated, Ensured::Fetched(_)));
        assert!(asked
            .lock()
            .unwrap()
            .contains(&"v1.1.0/tracon-bundle-1.1.0-amd64.tar.gz".to_string()));
        // A download under way, maybe another process's, is not one.
        std::fs::create_dir_all(state.path().join(DIR).join(".incoming-other")).unwrap();
        assert_eq!(
            superseded(state.path(), "1.1.0"),
            vec![state.path().join(DIR).join("1.0.0")]
        );

        // A cached bundle altered on disk is fetched again, not mounted.
        std::fs::write(updated.path().join("bin/claude"), b"changed").unwrap();
        let refetched = ensure_at(&client, &url, state.path(), "1.1.0", "amd64")
            .await
            .unwrap();
        assert!(matches!(refetched, Ensured::Fetched(_)));
        assert_eq!(
            std::fs::read(refetched.path().join("bin/claude")).unwrap(),
            b"claude"
        );
    }

    /// The old version's bundle is removed before the new one is fetched,
    /// so a fetch that fails (as one does for want of disk) does not leave
    /// it holding the space every retry needs.
    #[tokio::test]
    async fn the_old_bundle_is_gone_before_the_new_one_is_fetched() {
        let release = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        publish(release.path(), "1.0.0", FILES);
        let (url, _) = serve(release.path().to_path_buf()).await;
        let client = reqwest::Client::new();
        let old = ensure_at(&client, &url, state.path(), "1.0.0", "amd64")
            .await
            .unwrap();
        assert!(old.path().is_dir());

        // 1.1.0 is not published: its fetch fails, as a full disk makes it.
        remove_superseded(state.path(), "1.1.0");
        let failed = ensure_at(&client, &url, state.path(), "1.1.0", "amd64").await;
        assert!(failed.is_err());
        assert!(!old.path().exists(), "the 1.0.0 bundle was kept");

        // Once it is published, it fetches into the room the old one left.
        publish(release.path(), "1.1.0", FILES);
        remove_superseded(state.path(), "1.1.0");
        let new = ensure_at(&client, &url, state.path(), "1.1.0", "amd64")
            .await
            .unwrap();
        assert!(matches!(new, Ensured::Fetched(_)), "{new:?}");
        assert!(superseded(state.path(), "1.1.0").is_empty());
    }

    /// The tar a Kubernetes node packed from an old bundle goes with it;
    /// the current bundle's tar stays.
    #[test]
    fn an_old_bundles_served_tar_goes_with_it() {
        let state = tempfile::tempdir().unwrap();
        let served = state.path().join(DIR);
        let old = managed_dir(state.path(), "1.0.0", "amd64");
        let new = managed_dir(state.path(), "1.1.0", "amd64");
        for dir in [&old, &new] {
            std::fs::create_dir_all(dir).unwrap();
            let tar = served.join(served_tar_name(dir));
            std::fs::write(tar, b"tar").unwrap();
        }
        remove_superseded(state.path(), "1.1.0");
        let tars: Vec<String> = std::fs::read_dir(&served)
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with("served-"))
            .collect();
        assert_eq!(tars, vec![served_tar_name(&new)]);
        assert!(!old.exists());
        assert!(new.is_dir());
    }

    #[tokio::test]
    async fn a_tampered_bundle_is_refused_and_nothing_is_mounted() {
        let release = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        publish(release.path(), "2.0.0", FILES);
        let dir = release.path().join("v2.0.0");
        // A tarball swapped under its .sha256.
        let name = "tracon-bundle-2.0.0-amd64.tar.gz";
        let sums = std::fs::read_to_string(dir.join(format!("{name}.sha256"))).unwrap();
        let other = tempfile::tempdir().unwrap();
        tarball(
            other.path(),
            "2.0.0",
            "amd64",
            &[
                ("tracon-sandbox", b"evil"),
                ("tracon-agent", b"a"),
                ("claude", b"c"),
            ],
        );
        std::fs::copy(other.path().join(name), dir.join(name)).unwrap();
        std::fs::write(dir.join(format!("{name}.sha256")), sums).unwrap();
        let (url, _) = serve(release.path().to_path_buf()).await;
        let refused = ensure_at(
            &reqwest::Client::new(),
            &url,
            state.path(),
            "2.0.0",
            "amd64",
        )
        .await
        .unwrap_err();
        assert!(matches!(refused, BundleError::Digest { .. }), "{refused}");
        assert!(!managed_dir(state.path(), "2.0.0", "amd64").exists());
    }

    #[tokio::test]
    async fn a_bundle_whose_manifest_lies_or_lacks_the_supervisor_is_refused() {
        let state = tempfile::tempdir().unwrap();
        let release = tempfile::tempdir().unwrap();
        // Published consistently, but from before the supervisor shipped.
        publish(
            release.path(),
            "0.44.0",
            &[("tracon-agent", b"agent"), ("claude", b"claude")],
        );
        let (url, _) = serve(release.path().to_path_buf()).await;
        let client = reqwest::Client::new();
        let refused = ensure_at(&client, &url, state.path(), "0.44.0", "amd64")
            .await
            .unwrap_err();
        assert!(
            refused.to_string().contains("no tracon-sandbox"),
            "{refused}"
        );
        // A version the release has no bundle for.
        let missing = ensure_at(&client, &url, state.path(), "9.9.9", "amd64")
            .await
            .unwrap_err();
        assert!(matches!(missing, BundleError::Fetch { .. }), "{missing}");

        // An unpacked bundle whose file does not match its manifest, or with
        // a file the manifest does not name.
        let dir = tempfile::tempdir().unwrap();
        let (tarball_path, _) = tarball(dir.path(), "3.0.0", "amd64", FILES);
        let out = dir.path().join("out");
        unpack(&tarball_path, &out, "3.0.0", "amd64").unwrap();
        let root = out.join("3.0.0/amd64");
        verify_dir(&root, "3.0.0", "amd64").unwrap();
        assert!(verify_dir(&root, "3.0.1", "amd64").is_err());
        std::fs::write(root.join("bin/extra"), b"x").unwrap();
        assert!(verify_dir(&root, "3.0.0", "amd64")
            .unwrap_err()
            .to_string()
            .contains("bin/extra is not in the manifest"));
        std::fs::remove_file(root.join("bin/extra")).unwrap();
        std::fs::write(root.join("bin/tracon-agent"), b"swapped").unwrap();
        assert!(verify_dir(&root, "3.0.0", "amd64").is_err());
    }

    #[test]
    fn a_tarball_reaching_outside_its_version_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.tar.gz");
        let gz = flate2::write::GzEncoder::new(
            std::fs::File::create(&path).unwrap(),
            flate2::Compression::fast(),
        );
        let mut builder = tar::Builder::new(gz);
        let mut header = tar::Header::new_ustar();
        header.set_size(1);
        header.set_mode(0o644);
        header.set_entry_type(tar::EntryType::Regular);
        builder
            .append_data(&mut header, "1.0.0/arm64/x", &b"x"[..])
            .unwrap();
        builder.into_inner().unwrap().finish().unwrap();
        let refused = unpack(&path, &dir.path().join("out"), "1.0.0", "amd64").unwrap_err();
        assert!(refused.to_string().contains("1.0.0/arm64/x"), "{refused}");

        let link = dir.path().join("l.tar.gz");
        let gz = flate2::write::GzEncoder::new(
            std::fs::File::create(&link).unwrap(),
            flate2::Compression::fast(),
        );
        let mut builder = tar::Builder::new(gz);
        let mut header = tar::Header::new_ustar();
        header.set_size(0);
        header.set_entry_type(tar::EntryType::Symlink);
        builder
            .append_link(&mut header, "1.0.0/amd64/bin/claude", "/bin/sh")
            .unwrap();
        builder.into_inner().unwrap().finish().unwrap();
        assert!(unpack(&link, &dir.path().join("out2"), "1.0.0", "amd64").is_err());
    }

    #[test]
    fn the_sha256_file_must_name_the_tarball() {
        let digest = "a".repeat(64);
        assert_eq!(
            expected_digest(&format!("{digest}  t.tar.gz\n"), "t.tar.gz").unwrap(),
            digest
        );
        assert!(expected_digest(&format!("{digest}  other.tar.gz"), "t.tar.gz").is_err());
        assert!(expected_digest("nope", "t.tar.gz").is_err());
    }

    #[test]
    fn checksums_txt_must_list_the_asset_once() {
        let (a, b) = ("a".repeat(64), "B".repeat(64));
        let text = format!("{a}  x.tar.gz\n{b} *y.tar.gz\n\n");
        assert_eq!(digest_in_checksums(&text, "x.tar.gz").unwrap(), a);
        assert_eq!(
            digest_in_checksums(&text, "y.tar.gz").unwrap(),
            "b".repeat(64)
        );
        assert!(digest_in_checksums(&text, "z.tar.gz")
            .unwrap_err()
            .to_string()
            .contains("does not list z.tar.gz"));
        let twice = format!("{text}{a}  x.tar.gz\n");
        assert!(digest_in_checksums(&twice, "x.tar.gz")
            .unwrap_err()
            .to_string()
            .contains("twice"));
        assert!(digest_in_checksums("nope  x.tar.gz", "x.tar.gz").is_err());
    }

    #[test]
    fn a_node_fetches_its_bundle_unless_given_one() {
        assert!(managed(&Config::default()));
        let mut kube = Config::default();
        kube.runtime.kind = crate::config::RuntimeKind::Kubernetes;
        assert!(managed(&kube));
        let mut cfg = Config::default();
        cfg.sandbox.bundle = Some("/opt/bundle".into());
        // An explicit bundle wins over fetching one.
        assert!(!managed(&cfg));
        assert_eq!(effective(&cfg), Some(PathBuf::from("/opt/bundle")));
        cfg.sandbox.bundle = None;
        assert!(managed(&cfg));
        let Some(arch) = host_arch() else {
            return;
        };
        let managed = effective(&cfg).unwrap();
        assert!(managed.ends_with(format!("{DIR}/{}/{arch}", env!("CARGO_PKG_VERSION"))));
    }
    /// A download says how far it is each quarter of its size and every
    /// ten seconds, but not at its end, which its last line says.
    #[test]
    fn a_download_is_logged_by_quarters_and_by_time() {
        let start = std::time::Instant::now();
        let mut pace = Pace::new(Some(100), start);
        assert!(!pace.due(10, start));
        assert!(pace.due(25, start));
        assert!(!pace.due(30, start));
        assert!(!pace.due(49, start + Duration::from_secs(9)));
        assert!(pace.due(50, start + Duration::from_secs(9)));
        assert!(pace.due(55, start + Duration::from_secs(19)));
        assert!(pace.due(99, start + Duration::from_secs(20)));
        assert!(!pace.due(100, start + Duration::from_secs(21)));

        // No size: by time alone.
        let mut pace = Pace::new(None, start);
        assert!(!pace.due(1 << 30, start + Duration::from_secs(9)));
        assert!(pace.due(1 << 31, start + Duration::from_secs(10)));
    }

    /// While a bundle downloads, the node can say which and how far; once
    /// the fetch is gone (cut short here), it no longer says so.
    #[tokio::test]
    async fn a_fetch_under_way_says_how_far_it_has_got() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let release = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        publish(release.path(), "7.7.7", FILES);
        let name = "tracon-bundle-7.7.7-amd64.tar.gz";
        let sums = std::fs::read(release.path().join(format!("v7.7.7/{name}.sha256"))).unwrap();
        // The .sha256 whole; the tarball a megabyte of four, then nothing.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let mut held = Vec::new();
            loop {
                let (mut conn, _) = listener.accept().await.unwrap();
                let mut request = vec![0u8; 4096];
                let n = conn.read(&mut request).await.unwrap();
                let request = String::from_utf8_lossy(&request[..n]).to_string();
                if request.contains(".sha256 ") {
                    let head = format!(
                        "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                        sums.len()
                    );
                    conn.write_all(head.as_bytes()).await.unwrap();
                    conn.write_all(&sums).await.unwrap();
                } else {
                    conn.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 4000000\r\n\r\n")
                        .await
                        .unwrap();
                    conn.write_all(&vec![0u8; 1_000_000]).await.unwrap();
                    held.push(conn);
                }
            }
        });
        let client = reqwest::Client::new();
        let state_dir = state.path().to_path_buf();
        let fetch =
            tokio::spawn(
                async move { ensure_at(&client, &url, &state_dir, "7.7.7", "amd64").await },
            );
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let said = loop {
            let now = fetching().unwrap_or_default();
            if now.contains("fetching the 7.7.7 harness bundle (1.0 MB of 4.0 MB)") {
                break now;
            }
            assert!(std::time::Instant::now() < deadline, "said {now:?}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        assert!(!fetch.is_finished(), "{said}");
        fetch.abort();
        let _ = fetch.await;
        assert!(!fetching().unwrap_or_default().contains("7.7.7"));
    }

    /// A tarball a killed fetch left complete is not fetched again; one it
    /// left partial is.
    #[tokio::test]
    async fn a_download_an_interrupted_fetch_left_complete_is_reused() {
        let release = tempfile::tempdir().unwrap();
        publish(release.path(), "3.0.0", FILES);
        let name = "tracon-bundle-3.0.0-amd64.tar.gz";
        let published = std::fs::read(release.path().join("v3.0.0").join(name)).unwrap();
        let (url, asked) = serve(release.path().to_path_buf()).await;
        let client = reqwest::Client::new();
        let tarball_asked = |asked: &std::sync::Mutex<Vec<String>>| {
            asked
                .lock()
                .unwrap()
                .iter()
                .filter(|path| path.as_str() == format!("v3.0.0/{name}"))
                .count()
        };

        let partial = tempfile::tempdir().unwrap();
        let left = partial.path().join(DIR).join(".incoming-killed");
        std::fs::create_dir_all(&left).unwrap();
        std::fs::write(left.join(name), &published[..published.len() / 2]).unwrap();
        let fetched = ensure_at(&client, &url, partial.path(), "3.0.0", "amd64")
            .await
            .unwrap();
        assert!(matches!(fetched, Ensured::Fetched(_)));
        assert_eq!(tarball_asked(&asked), 1);

        let complete = tempfile::tempdir().unwrap();
        let left = complete.path().join(DIR).join(".incoming-killed");
        std::fs::create_dir_all(&left).unwrap();
        std::fs::write(left.join(name), &published).unwrap();
        let reused = ensure_at(&client, &url, complete.path(), "3.0.0", "amd64")
            .await
            .unwrap();
        assert!(matches!(reused, Ensured::Fetched(_)));
        assert_eq!(
            std::fs::read(reused.path().join("bin/tracon-sandbox")).unwrap(),
            b"sandbox"
        );
        assert_eq!(tarball_asked(&asked), 1, "{:?}", asked.lock().unwrap());
        // The one it was linked from is left to whoever wrote it.
        assert!(left.join(name).is_file());
    }
}
