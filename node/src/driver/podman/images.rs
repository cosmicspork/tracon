//! Podman's image store: what the node pulls, builds and commits, swept by
//! `crate::image_gc`'s classes (`Driver::images`), and what its builds keep
//! beside it, listed and never removed (`Driver::build_cache`).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use async_trait::async_trait;

use super::cli::podman;
use super::PodmanDriver;
use crate::driver::{BuildCache, Images};
use crate::gc::{Item, Sweep};
use crate::image_gc::{
    depth, failed_build_leftovers, own_size, pass, resolve_in, untied_layers, verdict_name, Image,
    Knowledge, Swept, Verdict, MAX_PASSES,
};

#[async_trait]
impl Images for PodmanDriver {
    async fn sweep(&self, knowledge: &Knowledge, apply: bool) -> Result<Vec<Swept>, String> {
        sweep(knowledge, apply).await
    }
}

/// Untagged layers nothing ties to an owner, and Buildah's cache mounts:
/// neither is ever removed, so `sweep` asks nothing of them.
#[async_trait]
impl BuildCache for PodmanDriver {
    async fn items(&self, _sweep: &Sweep) -> Vec<Item> {
        let mut items = Vec::new();
        match list().await {
            Ok(images) => items.push(untied(&images)),
            Err(error) => tracing::debug!(%error, "could not list the image store"),
        }
        items.extend(cache_mounts(&buildah_cache_dirs()));
        items
    }
}

/// `podman images -a --format json`, intermediate images included so
/// what an image stands on can be followed.
pub async fn list() -> Result<Vec<Image>, String> {
    let out = podman(&["images", "-a", "--format", "json"])
        .await
        .map_err(|error| format!("podman images: {error}"))?;
    parse(&out)
}

pub fn parse(out: &str) -> Result<Vec<Image>, String> {
    let rows: Vec<serde_json::Value> = match out.trim() {
        "" => Vec::new(),
        out => serde_json::from_str(out).map_err(|e| format!("podman images: {e}"))?,
    };
    let strings = |value: &serde_json::Value| -> Vec<String> {
        value
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut images: Vec<Image> = Vec::new();
    for row in rows {
        let id = row["Id"].as_str().unwrap_or_default().to_string();
        if id.is_empty() {
            continue;
        }
        let mut digests: Vec<String> = strings(&row["RepoDigests"])
            .iter()
            .filter_map(|d| d.split_once('@').map(|(_, d)| d.to_string()))
            .collect();
        if let Some(digest) = row["Digest"].as_str().filter(|d| !d.is_empty()) {
            digests.push(digest.to_string());
        }
        digests.sort();
        digests.dedup();
        let labels = row["Labels"]
            .as_object()
            .map(|labels| {
                labels
                    .iter()
                    .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
                    .collect()
            })
            .unwrap_or_default();
        // `-a` can list an image once per name; one entry per id.
        let names = strings(&row["Names"]);
        if let Some(seen) = images.iter_mut().find(|i| i.id == id) {
            for name in names {
                if !seen.names.contains(&name) {
                    seen.names.push(name);
                }
            }
            continue;
        }
        images.push(Image {
            id,
            parent: row["ParentId"]
                .as_str()
                .filter(|p| !p.is_empty())
                .map(str::to_string),
            names,
            digests,
            labels,
            size: row["Size"].as_u64().unwrap_or(0),
            containers: row["Containers"].as_u64().unwrap_or(0),
            created_ms: row["Created"].as_i64().unwrap_or(0) * 1000,
        });
    }
    Ok(images)
}

/// The image id `reference` names, asked of Podman for one a list does
/// not resolve (a base pinned by a digest only Podman maps).
async fn inspect_id(reference: &str) -> Option<String> {
    podman(&["image", "inspect", "--format", "{{.Id}}", reference])
        .await
        .ok()
        .map(|id| id.trim().to_string())
        .filter(|id| !id.is_empty())
}

/// Remove one image by what this node named it, never forced: Podman
/// refuses an image a container uses or another is built on. Every name
/// but the last is untagged by name, then the image goes by id, so a tag
/// that moved since the list is never followed to another image.
async fn remove(image: &Image) -> Result<(), String> {
    use crate::driver::podman::cli::podman;
    if let Some((_, rest)) = image.names.split_last() {
        for name in rest {
            podman(&["untag", &image.id, name])
                .await
                .map_err(|e| e.to_string())?;
        }
    }
    podman(&["image", "rm", &image.id])
        .await
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Builds of this process under way in Podman's store: a failed one
/// cleans up after itself only while it is the only one, so it never
/// takes a layer another of the node's builds has just committed.
static BUILDING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// One build under way, from before it starts: what the store held then.
pub struct Build {
    before: Option<HashSet<String>>,
    started_ms: i64,
}

impl Drop for Build {
    fn drop(&mut self) {
        BUILDING.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Mark a build begun, and list the store's image ids for
/// [`Build::failed`]. A store that cannot be listed leaves nothing to
/// clean.
pub async fn begin_build() -> Build {
    BUILDING.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let before = list()
        .await
        .ok()
        .map(|images| images.into_iter().map(|i| i.id).collect());
    Build {
        before,
        started_ms: jiff::Timestamp::now().as_millisecond(),
    }
}

impl Build {
    /// The build failed: remove what it left ([`failed_build_leftovers`]),
    /// deepest first, never forced, unless another build of this node's
    /// ran meanwhile. Returns how many images went.
    pub async fn failed(self, tag: &str) -> usize {
        let Some(before) = &self.before else {
            return 0;
        };
        if BUILDING.load(std::sync::atomic::Ordering::SeqCst) > 1 {
            tracing::debug!(%tag, "another build is under way; leaving a failed build's layers");
            return 0;
        }
        let Ok(images) = list().await else {
            return 0;
        };
        let ended_ms = jiff::Timestamp::now().as_millisecond();
        let mut removed = 0;
        for at in failed_build_leftovers(before, &images, self.started_ms, ended_ms, tag) {
            match remove(&images[at]).await {
                Ok(()) => removed += 1,
                Err(error) => {
                    tracing::debug!(image = %images[at].id, %error, "kept a failed build's layer");
                }
            }
        }
        if removed > 0 {
            tracing::info!(%tag, images = removed, "removed what a failed build left");
        }
        removed
    }
}

/// What `verdict` removes: its tag alone, untagged from the image the
/// list saw it on (so a tag that moved since is not followed), or the
/// image.
async fn remove_verdict(images: &[Image], verdict: &Verdict) -> Result<(), String> {
    let image = &images[verdict.index];
    match &verdict.tag {
        Some(tag) => podman(&["untag", &image.id, tag])
            .await
            .map(|_| ())
            .map_err(|e| e.to_string()),
        None => remove(image).await,
    }
}

/// List this node's images in Podman's store and what each is, and with
/// `apply`, remove those that go, pass after pass until one removes
/// nothing: what a removal frees is removed in the same sweep.
pub async fn sweep(k: &Knowledge, apply: bool) -> Result<Vec<Swept>, String> {
    let mut swept = Vec::new();
    let mut failed = HashMap::new();
    for _ in 0..MAX_PASSES {
        let images = list().await?;
        let mut k = k.clone();
        for reference in k
            .kept
            .iter_mut()
            .map(|kept| &mut kept.reference)
            .chain(k.pinned_base.as_mut())
        {
            if resolve_in(&images, reference).is_none() {
                if let Some(id) = inspect_id(reference).await {
                    *reference = id;
                }
            }
        }
        let verdicts = pass(&images, &k, &failed);
        let mut order: Vec<&Verdict> = verdicts.iter().filter(|v| v.remove).collect();
        order.sort_by_key(|v| std::cmp::Reverse(depth(&images, v.index)));
        let mut outcome: HashMap<(usize, Option<String>), Result<(), String>> = HashMap::new();
        if apply {
            for verdict in order {
                outcome.insert(
                    (verdict.index, verdict.tag.clone()),
                    remove_verdict(&images, verdict).await,
                );
            }
        }
        let settled = !outcome.values().any(Result::is_ok);
        for v in verdicts {
            let done = outcome.remove(&(v.index, v.tag.clone()));
            // A pass that removed something lists only what it did; the
            // pass that removes nothing lists what stays.
            if done.is_none() && !settled {
                continue;
            }
            if let Some(Err(error)) = &done {
                failed.insert(images[v.index].id.clone(), error.clone());
            }
            swept.push(Swept {
                name: verdict_name(&images, &v),
                class: v.class,
                remove: v.remove,
                reason: v.reason,
                reclaim: v.reclaim,
                removed: matches!(done, Some(Ok(()))),
                error: done.and_then(Result::err),
            });
        }
        if settled {
            break;
        }
    }
    Ok(swept)
}

/// Untagged layers in Podman's store that nothing ties to an owner
/// ([`untied_layers`]), counted, never removed: no node can tell its own
/// from another's or from your own builds', and a broad prune would take
/// every one. The listing gives the command to remove them by hand.
pub fn untied(images: &[Image]) -> Item {
    let untied = untied_layers(images);
    let size: u64 = untied.iter().map(|at| own_size(images, *at)).sum();
    let reason = match untied.len() {
        0 => "none: every untagged layer stands under an image with a name, a container \
              or an owner label"
            .to_string(),
        n => format!(
            "{n} untagged layer{s}, about {size}, that no name, container or owner label ties \
             to a node; tracon leaves them, since another node's builds or your own may have \
             left them. Check with `podman images -a --filter dangling=true` and remove what \
             is yours with `podman image rm <id>`",
            s = if n == 1 { "" } else { "s" },
            size = crate::gc_schedule::bytes(size),
        ),
    };
    let mut item = crate::gc::item("builder", "podman untagged layers".into(), false, reason);
    item.size = Some(size);
    item
}

/// Where Buildah keeps `RUN --mount=type=cache` caches for this user:
/// `buildah-cache-<uid>` under `$TMPDIR` and `/var/tmp`.
fn buildah_cache_dirs() -> Vec<PathBuf> {
    // SAFETY: getuid cannot fail.
    let uid = unsafe { libc::getuid() };
    let name = format!("buildah-cache-{uid}");
    let mut dirs = vec![
        std::env::temp_dir().join(&name),
        Path::new("/var/tmp").join(&name),
    ];
    dirs.dedup();
    dirs
}

/// Each Buildah cache-mount directory that exists, measured and never
/// removed: a build may be using it, and it is shared with your own builds.
pub fn cache_mounts(dirs: &[PathBuf]) -> Vec<Item> {
    dirs.iter()
        .filter(|dir| dir.is_dir())
        .map(|dir| {
            let size = allocated_under(dir);
            let mut item = crate::gc::item(
                "builder",
                format!("build cache mounts ({})", dir.display()),
                false,
                format!(
                    "{}; Buildah's `RUN --mount=type=cache` caches, shared with your own builds; \
                     tracon leaves them. Remove the directory by hand while no build runs",
                    crate::gc_schedule::bytes(size)
                ),
            );
            item.size = Some(size);
            item
        })
        .collect()
}

/// The disk a directory's files take, by allocated blocks.
fn allocated_under(dir: &Path) -> u64 {
    use std::os::unix::fs::MetadataExt as _;
    let mut total = 0;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(here) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&here) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else { continue };
            total += meta.blocks() * 512;
            if meta.is_dir() {
                stack.push(entry.path());
            }
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn podman_s_list_is_read_one_entry_per_image() {
        let out = r#"[
          {"Id":"aa","ParentId":"","Names":["localhost/a:1"],"RepoDigests":["localhost/a@sha256:d1"],
           "Digest":"sha256:d1","Labels":{"io.tracon.node.prefix":"tracon"},"Size":10,"Containers":2,"Created":5},
          {"Id":"aa","ParentId":"","Names":["localhost/a:2"],"Labels":null,"Size":10,"Containers":2,"Created":5},
          {"Id":"bb","ParentId":"aa","Names":null,"RepoDigests":null,"Digest":"","Labels":null,"Size":20,"Containers":0,"Created":6}
        ]"#;
        let images = parse(out).unwrap();
        assert_eq!(images.len(), 2);
        assert_eq!(images[0].names, ["localhost/a:1", "localhost/a:2"]);
        assert_eq!(images[0].digests, ["sha256:d1"]);
        assert_eq!(images[0].containers, 2);
        assert_eq!(images[0].created_ms, 5000);
        assert_eq!(images[1].parent.as_deref(), Some("aa"));
        assert!(images[1].names.is_empty());
        assert!(parse("").unwrap().is_empty());
    }

    #[test]
    fn podman_lists_what_it_cannot_tie_and_never_removes_it() {
        let images = vec![
            Image {
                id: "f1".into(),
                size: 120,
                ..Default::default()
            },
            Image {
                id: "named".into(),
                names: vec!["localhost/x:1".into()],
                ..Default::default()
            },
        ];
        let item = untied(&images);
        assert_eq!(
            (item.kind, item.remove, item.size),
            ("builder", false, Some(120))
        );
        assert!(item.reason.contains("1 untagged layer,"), "{}", item.reason);
        assert!(item.reason.contains("podman image rm"), "{}", item.reason);
        assert!(untied(&images[1..]).reason.starts_with("none"));

        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("buildah-cache-1000");
        std::fs::create_dir_all(cache.join("a")).unwrap();
        std::fs::write(cache.join("a/f"), vec![1u8; 10_000]).unwrap();
        let items = cache_mounts(&[cache.clone(), dir.path().join("missing")]);
        assert_eq!(items.len(), 1);
        assert!(!items[0].remove);
        assert!(items[0].size.unwrap() >= 10_000);
        assert!(items[0].name.contains(&cache.display().to_string()));
    }
}
