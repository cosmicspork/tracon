//! Which images a node may remove, on any provider that keeps an image store.
//!
//! A container host's image store is shared: two nodes, or a node and a test,
//! can build under the same names (a repository image's name carries no
//! node). So ownership is a label, not a name. Every image a node builds or
//! commits — a repository's image and the `-src` image under it, a layered
//! `-claude`/`-native` image, a build-steps image, a prepared snapshot —
//! carries [`owner_labels`]: the node's `[boundary] resource_prefix` and its
//! node id. A sweep offers only images carrying this node's pair. An image
//! with no owner labels at all, but named the way this node names its own, is
//! from before the labels (or from a node that did not know its id yet): it is
//! listed as `unowned` and removed only when the operator adopts it.
//!
//! Labels pass to an image built or committed on a labelled one, so a label
//! alone does not make an image the node's: it also has to carry a name the
//! node gives its images, or be a `<none>` image nothing is built on.
//!
//! What can go, by class:
//!
//! - **base**: a stock base other than the one this node pins, unless an image
//!   that stays is built on it. Pulled, so it carries no node's label: only a
//!   node with the default prefix (the store's own node) takes it for its own,
//!   and a node with a prefix of its own only when it adopts unlabelled images.
//! - **repository**: a repository image no current build, snapshot or open
//!   session uses.
//! - **tools**: a tools image (`[sandbox] build`, `crate::tools_image`) that
//!   is not the node's current one, and that no current build or open
//!   session stands on.
//! - **snapshot**: a prepared snapshot that is no repository's current one.
//! - **dangling**: an image of this node's whose tag a later build took.
//! - **legacy**: the harness images and the layered (`-claude`, `-native`)
//!   and superseded `-src` repository images older nodes made, and the
//!   DigitalOcean template sources they built
//!   (`<registry>/<prefix>-do-sandbox:<tag>`), which nothing runs any more;
//!   and every stock base tag of another release left on an
//!   image that stays (the pinned base under another release's tag, or a
//!   base only other bases stand on), untagged rather than removed: one
//!   verdict per tag, each with its reason, and a tag of an image an image
//!   that is no base stands on (a live repository image) stays. Only when
//!   asked for.
//!
//! Nothing a container uses (running or stopped, any node's) is removed, and
//! nothing any remaining image is built on. An unnamed intermediate image (a
//! build's layer) goes with the last image built on it, as the store prunes
//! it, so it never holds what it stands on once those go. Removing can still
//! free more than a list foresaw (a container gone in between), so an applied
//! sweep lists and removes again until a pass removes nothing. The
//! classification is pure, over
//! an image list a provider reads ([`Image`]); each runtime that keeps an
//! image store reads and removes its own (`crate::driver::Images`).

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::Serialize;

/// On an image a node built or committed: the node's `[boundary]
/// resource_prefix`.
pub const PREFIX_LABEL: &str = "io.tracon.node.prefix";
/// On an image a node built or committed: the node's id.
pub const NODE_LABEL: &str = "io.tracon.node.id";

/// An image made this recently may be a build whose row is not written yet
/// (the tag lands before the store hears of it), so it is never removed.
pub const GRACE_MS: i64 = 60 * 60 * 1000;

static NODE_ID: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// This process's node id, once the node knows it; images built after carry
/// it.
pub fn set_node_id(id: &str) {
    let _ = NODE_ID.set(id.to_string());
}

pub fn node_id() -> Option<&'static str> {
    NODE_ID.get().map(String::as_str)
}

/// The labels every image this node builds or commits carries.
pub fn owner_labels() -> Vec<(String, String)> {
    let mut labels = vec![(
        PREFIX_LABEL.to_string(),
        crate::config::resource_prefix().to_string(),
    )];
    if let Some(id) = node_id() {
        labels.push((NODE_LABEL.to_string(), id.to_string()));
    }
    labels
}

/// `labels` with this node's owner labels added.
pub fn with_owner(labels: &[(String, String)]) -> Vec<(String, String)> {
    let mut out = labels.to_vec();
    out.extend(owner_labels());
    out
}

/// One image as a runtime's store holds it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Image {
    pub id: String,
    /// The image it was built or committed on, where the store knows.
    pub parent: Option<String>,
    /// `repository:tag`, every one the image has.
    pub names: Vec<String>,
    /// `sha256:…`, every digest the store knows the image by.
    pub digests: Vec<String>,
    pub labels: BTreeMap<String, String>,
    /// Bytes, its parent's layers included.
    pub size: u64,
    /// Containers (running or not) made from it.
    pub containers: u64,
    pub created_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Class {
    Base,
    Tools,
    Repository,
    Snapshot,
    Dangling,
    Legacy,
    Unowned,
}

impl Class {
    pub fn as_str(self) -> &'static str {
        match self {
            Class::Base => "base",
            Class::Tools => "tools",
            Class::Repository => "repository",
            Class::Snapshot => "snapshot",
            Class::Dangling => "dangling",
            Class::Legacy => "legacy",
            Class::Unowned => "unowned",
        }
    }
}

/// An image something of this node's still names, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kept {
    /// `name@sha256:…`, `name:tag`, or an image id.
    pub reference: String,
    pub why: String,
}

/// What a sweep knows about this node.
#[derive(Debug, Clone, Default)]
pub struct Knowledge {
    pub prefix: String,
    pub node_id: String,
    /// The stock base's repository (`ghcr.io/cosmicspork/tracon-sandbox-base`),
    /// where this node runs on it.
    pub base_repository: Option<String>,
    /// The base this node pins, by digest; `None` until it has pinned one.
    pub pinned_base: Option<String>,
    /// The base as `[sandbox] base_image` names it (this release's tag
    /// unless set): the one base tag that is never another release's.
    pub configured_base: Option<String>,
    /// Whether a superseded base is this node's to remove: pulled images carry
    /// no node's label, so only the store's default node takes them as its
    /// own.
    pub bases_are_ours: bool,
    pub kept: Vec<Kept>,
    /// The harness images' repositories, and the old gateway's.
    pub legacy_repositories: Vec<String>,
    pub now_ms: i64,
    /// Remove legacy images too.
    pub legacy: bool,
    /// Take unlabelled images named as this node's for its own.
    pub adopt_unlabelled: bool,
    /// The images of containers the sweep removes before it gets to images
    /// (a transfer's, left after its copy): each one counts a container
    /// fewer, so a dry run lists what the apply would free.
    pub departing: Vec<String>,
}

impl Knowledge {
    fn repo_stem(&self) -> String {
        format!("localhost/{}-repo-", self.prefix)
    }

    fn snapshot_stem(&self) -> String {
        format!("localhost/{}-snapshot", self.prefix)
    }

    /// Whether `repository` is where this node keeps its tools images, in a
    /// local store or under a registry.
    fn is_tools(&self, repository: &str) -> bool {
        let name = format!("{}-tools", self.prefix);
        repository == format!("localhost/{name}") || repository.ends_with(&format!("/{name}"))
    }

    /// Whether `repository` is where an older node built a DigitalOcean
    /// template's source, in whichever registry it was configured with.
    fn is_template_source(&self, repository: &str) -> bool {
        let name = format!("{}-do-sandbox", self.prefix);
        repository == name || repository.ends_with(&format!("/{name}"))
    }
}

/// What the sweep makes of one image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verdict {
    /// Into the image list classified.
    pub index: usize,
    pub class: Class,
    pub remove: bool,
    pub reason: String,
    /// What removing it frees, about: its size less the nearest named image
    /// it stands on, whose layers it shares.
    pub reclaim: u64,
    /// One tag of the image, when the verdict is about that tag alone: a
    /// stock base tag of another release, which goes by untagging and
    /// leaves the image.
    pub tag: Option<String>,
}

/// Why the base this node pins stays.
const PINNED: &str = "the stock base this node pins";
/// Why an image something that stays is built on stays.
const BUILT_ON: &str = "an image that stays is built on it";

/// `name` less its tag (a `:` after the last `/`) or digest.
pub fn repository_of(name: &str) -> &str {
    let name = name.split_once('@').map_or(name, |(name, _)| name);
    match name.rsplit_once(':') {
        Some((repository, tag)) if !tag.contains('/') => repository,
        _ => name,
    }
}

/// How an image shows itself to be this node's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Owner {
    Ours,
    Unlabelled,
    Theirs,
}

fn owner(image: &Image, k: &Knowledge) -> Owner {
    match (image.labels.get(PREFIX_LABEL), image.labels.get(NODE_LABEL)) {
        (None, None) => Owner::Unlabelled,
        (Some(prefix), Some(node)) if *prefix == k.prefix && *node == k.node_id => Owner::Ours,
        // Built by this node before it knew its id: its, probably, but
        // not provably.
        (Some(prefix), None) if *prefix == k.prefix => Owner::Unlabelled,
        _ => Owner::Theirs,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    Base,
    /// The node's tools image (`[sandbox] build`).
    Tools,
    Harness,
    Snapshot,
    /// A DigitalOcean template's local source, which an older node built
    /// on a snapshot before pushing it.
    TemplateSource,
    /// A repository image; `true` for a layer over one or the image under
    /// one (`-claude`, `-native`, `-src`).
    Repository(bool),
    Dangling,
}

/// The suffixes `repo_image` names the images around a repository's own.
const LAYERED: [&str; 3] = ["-src", "-claude", "-native"];

fn shape(image: &Image, k: &Knowledge, owner: Owner, leaf: bool) -> Option<Shape> {
    if image.names.is_empty() {
        return (owner == Owner::Ours && leaf).then_some(Shape::Dangling);
    }
    let repositories: Vec<&str> = image.names.iter().map(|n| repository_of(n)).collect();
    if let Some(base) = &k.base_repository {
        if repositories.iter().any(|r| r == base) {
            return Some(Shape::Base);
        }
    }
    if repositories
        .iter()
        .any(|r| k.legacy_repositories.iter().any(|l| l == r))
    {
        return Some(Shape::Harness);
    }
    // Before snapshots and repository images, which may be built on one and
    // carry its labels.
    if repositories.iter().any(|r| k.is_tools(r)) {
        return Some(Shape::Tools);
    }
    // Before snapshots: a template's source is built on a snapshot, and
    // carries its labels.
    if repositories.iter().any(|r| k.is_template_source(r)) {
        return Some(Shape::TemplateSource);
    }
    let snapshot_stem = k.snapshot_stem();
    if repositories.iter().any(|r| r.starts_with(&snapshot_stem))
        || (owner == Owner::Ours && image.labels.contains_key(crate::sandbox_images::KEY_LABEL))
    {
        return Some(Shape::Snapshot);
    }
    let repo_stem = k.repo_stem();
    if let Some(repository) = repositories.iter().find(|r| r.starts_with(&repo_stem)) {
        return Some(Shape::Repository(
            LAYERED.iter().any(|suffix| repository.ends_with(suffix)),
        ));
    }
    None
}

/// Whether this node named `name` for an image of `shape`.
fn claims(name: &str, shape: Shape, k: &Knowledge) -> bool {
    let repository = repository_of(name);
    match shape {
        Shape::Base => Some(repository) == k.base_repository.as_deref(),
        Shape::Tools => k.is_tools(repository),
        Shape::Harness => k.legacy_repositories.iter().any(|l| l == repository),
        Shape::Snapshot => repository.starts_with(&k.snapshot_stem()),
        Shape::TemplateSource => k.is_template_source(repository),
        Shape::Repository(_) => repository.starts_with(&k.repo_stem()),
        Shape::Dangling => false,
    }
}

/// The image `reference` names in `images`: by id, `name:tag`, or digest.
pub fn resolve_in(images: &[Image], reference: &str) -> Option<usize> {
    if reference.is_empty() {
        return None;
    }
    let bare = reference.strip_prefix("sha256:").unwrap_or(reference);
    if let Some(at) = images
        .iter()
        .position(|i| i.id == bare || (bare.len() >= 12 && i.id.starts_with(bare)))
    {
        return Some(at);
    }
    if let Some((_, digest)) = reference.split_once('@') {
        return images
            .iter()
            .position(|i| i.digests.iter().any(|d| d == digest));
    }
    images
        .iter()
        .position(|i| i.names.iter().any(|n| n == reference))
}

/// Classify every image of this node's in `images`. Images that are not (or
/// another node's) get no verdict.
pub fn classify(images: &[Image], k: &Knowledge) -> Vec<Verdict> {
    let by_id: HashMap<&str, usize> = images
        .iter()
        .enumerate()
        .map(|(at, i)| (i.id.as_str(), at))
        .collect();
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); images.len()];
    for (at, image) in images.iter().enumerate() {
        if let Some(parent) = image.parent.as_deref().and_then(|p| by_id.get(p)) {
            children[*parent].push(at);
        }
    }
    // What each image stands on: its parent, and the image a snapshot's
    // label names (a commit's parent is not always recorded).
    let parents: Vec<Vec<usize>> = images
        .iter()
        .map(|image| {
            let mut parents = Vec::new();
            if let Some(parent) = image.parent.as_deref().and_then(|p| by_id.get(p)) {
                parents.push(*parent);
            }
            if let Some(from) = image.labels.get(crate::sandbox_images::FROM_LABEL) {
                parents.extend(resolve_in(images, from));
            }
            parents
        })
        .collect();
    let mut kept: HashMap<usize, &str> = HashMap::new();
    for entry in &k.kept {
        if let Some(at) = resolve_in(images, &entry.reference) {
            kept.entry(at).or_insert(&entry.why);
        }
    }
    let pinned = k.pinned_base.as_deref().and_then(|p| resolve_in(images, p));
    let mut leaving: HashMap<usize, u64> = HashMap::new();
    for reference in &k.departing {
        if let Some(at) = resolve_in(images, reference) {
            *leaving.entry(at).or_default() += 1;
        }
    }

    let mut verdicts = Vec::new();
    for (at, image) in images.iter().enumerate() {
        let owner = owner(image, k);
        if owner == Owner::Theirs {
            continue;
        }
        let Some(shape) = shape(image, k, owner, children[at].is_empty()) else {
            continue;
        };
        let containers = image
            .containers
            .saturating_sub(leaving.get(&at).copied().unwrap_or(0));
        let (class, remove, reason) = judge(image, at, containers, shape, owner, k, &kept, pinned);
        verdicts.push(Verdict {
            index: at,
            class,
            remove,
            reason,
            reclaim: 0,
            tag: None,
        });
    }

    // Nothing anything that stays stands on goes: every image not removed,
    // listed or not, keeps what it is built on, and an image kept that way
    // keeps what it stands on in turn. An unlisted intermediate (no name, no
    // container) goes with the last image built on it, as the store prunes
    // it then: it holds nothing once they go.
    let listed: HashSet<usize> = verdicts.iter().map(|v| v.index).collect();
    let intermediate = |at: usize| {
        let image = &images[at];
        !listed.contains(&at)
            && image.names.is_empty()
            && image.containers == 0
            && !children[at].is_empty()
    };
    let removing = loop {
        let mut removing: HashSet<usize> = verdicts
            .iter()
            .filter(|v| v.remove)
            .map(|v| v.index)
            .collect();
        loop {
            let pruned: Vec<usize> = (0..images.len())
                .filter(|at| !removing.contains(at) && intermediate(*at))
                .filter(|at| children[*at].iter().all(|c| removing.contains(c)))
                .collect();
            if pruned.is_empty() {
                break;
            }
            removing.extend(pruned);
        }
        let mut held = HashSet::new();
        for at in (0..images.len()).filter(|at| !removing.contains(at)) {
            let mut stack = parents[at].clone();
            while let Some(parent) = stack.pop() {
                if held.insert(parent) {
                    stack.extend(parents[parent].iter().copied());
                }
            }
        }
        let mut changed = false;
        for verdict in verdicts.iter_mut().filter(|v| v.remove) {
            if held.contains(&verdict.index) {
                verdict.remove = false;
                verdict.reason = BUILT_ON.into();
                changed = true;
            }
        }
        if !changed {
            break removing;
        }
    };

    for verdict in &mut verdicts {
        verdict.reclaim = reclaim(images, &by_id, verdict.index);
    }
    let tags = base_tags(images, k, &verdicts, &parents, &removing, pinned);
    verdicts.extend(tags);
    verdicts.sort_by(|a, b| {
        a.class
            .cmp(&b.class)
            .then_with(|| b.remove.cmp(&a.remove))
            .then_with(|| verdict_name(images, a).cmp(&verdict_name(images, b)))
    });
    verdicts
}

/// How a list shows what `verdict` is about: its tag, or its image.
pub fn verdict_name(images: &[Image], verdict: &Verdict) -> String {
    match &verdict.tag {
        Some(tag) => tag.clone(),
        None => display_name(&images[verdict.index]),
    }
}

/// One verdict per stock base tag of another release on a base image that
/// stays: every tag but the configured one. A tag goes (untagged, never
/// removed with its image) when its image stays only as the pinned base or
/// as what other bases stand on; one of an image an image that is no base
/// stands on stays, naming that image, and any other stays for the reason
/// its image does.
fn base_tags(
    images: &[Image],
    k: &Knowledge,
    verdicts: &[Verdict],
    parents: &[Vec<usize>],
    removing: &HashSet<usize>,
    pinned: Option<usize>,
) -> Vec<Verdict> {
    let is_base = |at: usize| {
        k.base_repository.as_deref().is_some_and(|base| {
            images[at]
                .names
                .iter()
                .any(|name| repository_of(name) == base)
        })
    };
    // What each image stands under, of the images that stay and are no
    // base: the nearest one, for the reason a tag under it stays.
    let mut under: HashMap<usize, usize> = HashMap::new();
    for at in (0..images.len()).filter(|at| !removing.contains(at) && !is_base(*at)) {
        let mut stack = parents[at].clone();
        let mut seen = HashSet::new();
        while let Some(parent) = stack.pop() {
            if seen.insert(parent) {
                under.entry(parent).or_insert(at);
                stack.extend(parents[parent].iter().copied());
            }
        }
    }
    let ours = k.bases_are_ours || k.adopt_unlabelled;
    let mut out = Vec::new();
    for verdict in verdicts
        .iter()
        .filter(|v| v.class == Class::Base && !v.remove)
    {
        let at = verdict.index;
        let image = &images[at];
        let tags: Vec<&String> = image
            .names
            .iter()
            .filter(|name| !name.contains('@'))
            .filter(|name| Some(name.as_str()) != k.configured_base.as_deref())
            .collect();
        // The pinned base keeps the tag a start offline finds it by: with
        // none, its tags are all it is known by, and stay.
        let pinned_named = image
            .names
            .iter()
            .any(|name| Some(name.as_str()) == k.configured_base.as_deref());
        let goes = match verdict.reason.as_str() {
            PINNED if Some(at) == pinned && ours && pinned_named => Ok(
                "a tag from another release on the stock base this node pins; \
                 untagging leaves the image",
            ),
            BUILT_ON => match under.get(&at) {
                Some(above) => Err(format!("{} is built on it", display_name(&images[*above]))),
                None => Ok(
                    "a tag from another release; only other stock bases are built on it, \
                     and untagging leaves them whole",
                ),
            },
            why => Err(why.to_string()),
        };
        for tag in tags {
            let (remove, reason) = match &goes {
                Ok(why) if k.legacy => (true, why.to_string()),
                Ok(why) => (false, format!("{why}; untagged only with --legacy")),
                Err(why) => (false, why.clone()),
            };
            out.push(Verdict {
                index: at,
                class: Class::Legacy,
                remove,
                reason,
                reclaim: 0,
                tag: Some(tag.clone()),
            });
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn judge(
    image: &Image,
    at: usize,
    containers: u64,
    shape: Shape,
    owner: Owner,
    k: &Knowledge,
    kept: &HashMap<usize, &str>,
    pinned: Option<usize>,
) -> (Class, bool, String) {
    let class = match shape {
        Shape::Base => Class::Base,
        Shape::Tools => Class::Tools,
        Shape::Harness => Class::Legacy,
        Shape::Snapshot => Class::Snapshot,
        Shape::TemplateSource => Class::Legacy,
        Shape::Repository(true) => Class::Legacy,
        Shape::Repository(false) => Class::Repository,
        Shape::Dangling => Class::Dangling,
    };
    let keep = |class: Class, why: &str| (class, false, why.to_string());
    let labelled = matches!(
        shape,
        Shape::Tools
            | Shape::Snapshot
            | Shape::TemplateSource
            | Shape::Repository(_)
            | Shape::Dangling
    );
    if labelled && owner == Owner::Unlabelled && !k.adopt_unlabelled {
        return keep(
            Class::Unowned,
            "carries no owner label (made before labels, or by another node); \
             --adopt-unlabelled takes it as this node's",
        );
    }
    if let Some(foreign) = image.names.iter().find(|n| !claims(n, shape, k)) {
        return keep(
            class,
            &format!("also named {foreign}, which this node did not name"),
        );
    }
    if containers > 0 {
        return keep(class, "a container uses it");
    }
    if let Some(why) = kept.get(&at) {
        return keep(class, why);
    }
    if Some(at) == pinned {
        return keep(class, PINNED);
    }
    if k.now_ms - image.created_ms < GRACE_MS {
        return keep(
            class,
            "made in the last hour; a build may not have recorded it yet",
        );
    }
    let remove = |why: &str| (class, true, why.to_string());
    match class {
        Class::Base if pinned.is_none() => {
            keep(class, "this node has not pinned a stock base to compare")
        }
        Class::Base if !k.bases_are_ours && !k.adopt_unlabelled => keep(
            class,
            "a pulled base carries no owner label, and this node shares the store under \
             a prefix of its own; --adopt-unlabelled takes it as this node's",
        ),
        Class::Base => remove("a superseded stock base"),
        Class::Tools => {
            remove("a superseded tools image; no current build or open session stands on it")
        }
        Class::Snapshot => remove("a superseded prepared snapshot; no repository starts from it"),
        Class::Repository => remove("no current build, snapshot or open session uses it"),
        Class::Dangling => remove("a later build of this node's took its tag"),
        Class::Legacy if !k.legacy && shape == Shape::TemplateSource => keep(
            class,
            "a DigitalOcean template's source; nothing runs from it now DigitalOcean \
             sandboxes are gone; removed only with --legacy",
        ),
        Class::Legacy if shape == Shape::TemplateSource => {
            remove("a DigitalOcean template's source; nothing runs from it now")
        }
        Class::Legacy if !k.legacy => keep(
            class,
            "unused now sessions run from the bundle; removed only with --legacy",
        ),
        Class::Legacy => remove("unused now sessions run from the bundle"),
        Class::Unowned => keep(class, "not this node's"),
    }
}

/// What removing `at` frees, about: its size less the nearest named image it
/// stands on.
fn reclaim(images: &[Image], by_id: &HashMap<&str, usize>, at: usize) -> u64 {
    let mut seen = HashSet::new();
    let mut next = images[at].parent.as_deref();
    while let Some(parent) = next.and_then(|p| by_id.get(p)) {
        if !seen.insert(*parent) {
            break;
        }
        let parent = &images[*parent];
        if !parent.names.is_empty() {
            return images[at].size.saturating_sub(parent.size);
        }
        next = parent.parent.as_deref();
    }
    images[at].size
}

/// How a list shows an image: its first name, or `<none>` and its short id.
pub fn display_name(image: &Image) -> String {
    match image.names.first() {
        Some(name) => name.clone(),
        None => format!("<none> {}", &image.id[..image.id.len().min(12)]),
    }
}

/// How deep `at` stands on other images: removal goes deepest first, so a
/// child goes before the image it is built on.
pub fn depth(images: &[Image], at: usize) -> usize {
    let by_id: HashMap<&str, usize> = images
        .iter()
        .enumerate()
        .map(|(at, i)| (i.id.as_str(), at))
        .collect();
    let mut seen = HashSet::new();
    let mut next = images[at].parent.as_deref();
    while let Some(parent) = next.and_then(|p| by_id.get(p)) {
        if !seen.insert(*parent) {
            break;
        }
        next = images[*parent].parent.as_deref();
    }
    seen.len()
}

/// The untagged images nothing ties to an owner: no name, no container and
/// no owner label (any node's) on it or on anything built on it. A sweep
/// never removes them (any node, or your own builds, may have left them),
/// so they are only counted: each image's own layer, its size less its
/// parent's. Indexes into `images`.
pub fn untied_layers(images: &[Image]) -> Vec<usize> {
    let by_id: HashMap<&str, usize> = images
        .iter()
        .enumerate()
        .map(|(at, i)| (i.id.as_str(), at))
        .collect();
    let mut tied = vec![false; images.len()];
    for (at, image) in images.iter().enumerate() {
        let claimed = !image.names.is_empty()
            || image.containers > 0
            || image.labels.contains_key(PREFIX_LABEL)
            || image.labels.contains_key(NODE_LABEL);
        if !claimed {
            continue;
        }
        // It and everything it stands on.
        let mut seen = HashSet::new();
        let mut next = Some(at);
        while let Some(here) = next {
            if !seen.insert(here) {
                break;
            }
            tied[here] = true;
            next = images[here]
                .parent
                .as_deref()
                .and_then(|p| by_id.get(p))
                .copied();
        }
    }
    (0..images.len()).filter(|at| !tied[*at]).collect()
}

/// About what an image's own layer takes: its size less its parent's.
pub fn own_size(images: &[Image], at: usize) -> u64 {
    let parent = images[at]
        .parent
        .as_deref()
        .and_then(|p| images.iter().find(|i| i.id == p));
    images[at].size.saturating_sub(parent.map_or(0, |p| p.size))
}

/// What a failed build left: the images it committed (a layer per step that
/// finished) that are new since it began (`before` holds the ids listed
/// then), made while it ran, untagged, used by no container and stood on by
/// nothing that stays, and its own tag if that landed on a new image (a
/// build killed after tagging). Podman tags only a build that finishes and
/// leaves no label on a layer, so once the build is over nothing else ties
/// them to the node: they go now or never. Deepest first. `tag` is never an
/// image that existed before the build, so a rebuild under a reused tag
/// cannot take the image it replaced.
pub fn failed_build_leftovers(
    before: &HashSet<String>,
    after: &[Image],
    started_ms: i64,
    ended_ms: i64,
    tag: &str,
) -> Vec<usize> {
    // The store keeps seconds.
    let during = |image: &Image| {
        image.created_ms >= started_ms - 1000 && image.created_ms <= ended_ms + 1000
    };
    let fresh =
        |image: &Image| !before.contains(&image.id) && during(image) && image.containers == 0;
    let mut going: Vec<usize> = after
        .iter()
        .enumerate()
        .filter(|(_, image)| fresh(image))
        .filter(|(_, image)| {
            image
                .names
                .iter()
                .all(|n| n == tag || n.strip_prefix("localhost/") == Some(tag))
        })
        .map(|(at, _)| at)
        .collect();
    // Only what nothing that stays is built on.
    loop {
        let keep: HashSet<&str> = after
            .iter()
            .enumerate()
            .filter(|(at, _)| !going.contains(at))
            .filter_map(|(_, image)| image.parent.as_deref())
            .collect();
        let before_len = going.len();
        going.retain(|at| !keep.contains(after[*at].id.as_str()));
        if going.len() == before_len {
            break;
        }
    }
    going.sort_by_key(|at| std::cmp::Reverse(depth(after, *at)));
    going
}

/// One image a sweep listed, and what came of it.
#[derive(Debug, Clone)]
pub struct Swept {
    pub name: String,
    pub class: Class,
    pub remove: bool,
    pub reason: String,
    pub reclaim: u64,
    pub removed: bool,
    pub error: Option<String>,
}

/// An applied sweep stops after this many passes even if each removes
/// something; every pass removes at least one image, so a store needs as
/// many only for a chain this deep.
pub(crate) const MAX_PASSES: usize = 16;

/// What one pass of an applied sweep makes of `images`: their verdicts, less
/// the images an earlier pass failed to remove (already listed with why),
/// which stay and keep what they are built on.
pub(crate) fn pass(
    images: &[Image],
    k: &Knowledge,
    failed: &HashMap<String, String>,
) -> Vec<Verdict> {
    let mut k = k.clone();
    for id in failed.keys() {
        k.kept.push(Kept {
            reference: id.clone(),
            why: "could not be removed".into(),
        });
    }
    classify(images, &k)
        .into_iter()
        .filter(|v| !failed.contains_key(&images[v.index].id))
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    const NOW: i64 = 100 * GRACE_MS;
    const OLD: i64 = 0;

    pub(crate) fn knowledge() -> Knowledge {
        Knowledge {
            prefix: "tracon".into(),
            node_id: "node-a".into(),
            base_repository: Some("ghcr.io/cosmicspork/tracon-sandbox-base".into()),
            pinned_base: Some("ghcr.io/cosmicspork/tracon-sandbox-base@sha256:b2".into()),
            configured_base: Some("ghcr.io/cosmicspork/tracon-sandbox-base:0.46.0".into()),
            bases_are_ours: true,
            kept: Vec::new(),
            legacy_repositories: vec![
                "localhost/tracon-harness-claude".into(),
                "localhost/tracon-harness-native".into(),
            ],
            now_ms: NOW,
            legacy: false,
            adopt_unlabelled: false,
            departing: Vec::new(),
        }
    }

    pub(crate) fn ours() -> BTreeMap<String, String> {
        [(PREFIX_LABEL, "tracon"), (NODE_LABEL, "node-a")]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    fn image(
        id: &str,
        parent: Option<&str>,
        names: &[&str],
        labels: BTreeMap<String, String>,
    ) -> Image {
        Image {
            id: id.into(),
            parent: parent.map(str::to_string),
            names: names.iter().map(|n| n.to_string()).collect(),
            digests: vec![format!("sha256:{id}")],
            labels,
            size: 100,
            containers: 0,
            created_ms: OLD,
        }
    }

    pub(crate) fn snapshot_labels(from: &str) -> BTreeMap<String, String> {
        let mut labels = ours();
        labels.insert(crate::sandbox_images::KEY_LABEL.into(), "k".into());
        labels.insert(crate::sandbox_images::FROM_LABEL.into(), from.into());
        labels
    }

    fn verdict<'a>(verdicts: &'a [Verdict], images: &[Image], id: &str) -> &'a Verdict {
        let at = images.iter().position(|i| i.id == id).unwrap();
        verdicts
            .iter()
            .find(|v| v.index == at)
            .unwrap_or_else(|| panic!("no verdict for {id}"))
    }

    fn unlisted(verdicts: &[Verdict], images: &[Image], id: &str) -> bool {
        let at = images.iter().position(|i| i.id == id).unwrap();
        !verdicts.iter().any(|v| v.index == at)
    }

    pub(crate) const BASE: &str = "ghcr.io/cosmicspork/tracon-sandbox-base";
    pub(crate) const REPO: &str = "localhost/tracon-repo-app-0123456789";
    pub(crate) const SNAP: &str = "localhost/tracon-snapshot-app-0123456789";

    /// The store as a node that moved from base b1 to b2 leaves it.
    fn store() -> Vec<Image> {
        vec![
            image("b0", None, &[&format!("{BASE}:0.44.0")], BTreeMap::new()),
            image("b1", None, &[&format!("{BASE}:0.45.0")], BTreeMap::new()),
            image("b2", None, &[&format!("{BASE}:0.46.0")], BTreeMap::new()),
            // The current build, on the old base b0, and a superseded one.
            image("r-cur", Some("b0"), &[&format!("{REPO}:cur")], ours()),
            image("r-old", Some("b2"), &[&format!("{REPO}:old")], ours()),
            image(
                "s-cur",
                Some("r-cur"),
                &[&format!("{SNAP}:cur")],
                snapshot_labels(&format!("{REPO}@sha256:r-cur")),
            ),
            image(
                "s-old",
                Some("r-cur"),
                &[&format!("{SNAP}:old")],
                snapshot_labels(&format!("{REPO}@sha256:r-cur")),
            ),
            image("dangling", Some("b2"), &[], ours()),
            image("theirs", Some("b2"), &[&format!("{REPO}:theirs")], {
                let mut l = ours();
                l.insert(NODE_LABEL.into(), "node-b".into());
                l
            }),
            image(
                "unlabelled",
                Some("b2"),
                &[&format!("{REPO}:unlabelled")],
                BTreeMap::new(),
            ),
            image(
                "other",
                None,
                &["docker.io/library/alpine:3"],
                BTreeMap::new(),
            ),
        ]
    }

    fn current() -> Vec<Kept> {
        vec![
            Kept {
                reference: format!("{REPO}@sha256:r-cur"),
                why: "the current build of app".into(),
            },
            Kept {
                reference: format!("{SNAP}@sha256:s-cur"),
                why: "app's current snapshot".into(),
            },
        ]
    }

    /// A tools image is its own class: the current one stays, one a kept
    /// repository image or an open session's snapshot stands on stays, and
    /// a superseded one nothing stands on goes. Another node's never.
    #[test]
    fn a_tools_image_goes_once_nothing_current_stands_on_it() {
        const TOOLS: &str = "localhost/tracon-tools";
        let mut images = store();
        images.extend([
            image("t-cur", Some("b2"), &[&format!("{TOOLS}:cur")], ours()),
            image("t-under", Some("b2"), &[&format!("{TOOLS}:under")], ours()),
            image("t-old", Some("b2"), &[&format!("{TOOLS}:old")], ours()),
            image("t-theirs", Some("b2"), &["localhost/scr-tools:x"], {
                let mut l = ours();
                l.insert(PREFIX_LABEL.into(), "scr".into());
                l
            }),
            image(
                "r-tools",
                Some("t-under"),
                &[&format!("{REPO}:on-tools")],
                ours(),
            ),
        ]);
        let mut k = knowledge();
        k.kept = current();
        k.kept.extend([
            Kept {
                reference: format!("{TOOLS}@sha256:t-cur"),
                why: "the node's current tools image ([sandbox] build)".into(),
            },
            Kept {
                reference: format!("{REPO}@sha256:r-tools"),
                why: "the current build of app".into(),
            },
        ]);
        let v = classify(&images, &k);
        let it = |id| verdict(&v, &images, id);
        for id in ["t-cur", "t-under", "t-old"] {
            assert_eq!(it(id).class, Class::Tools, "{id}");
        }
        assert!(!it("t-cur").remove);
        assert!(it("t-cur").reason.contains("current tools image"));
        assert!(
            !it("t-under").remove,
            "a kept repository image stands on it"
        );
        assert!(it("t-under").reason.contains("built on it"));
        assert!(it("t-old").remove, "{:?}", it("t-old"));
        assert!(it("t-old").reason.contains("superseded tools image"));
        assert!(unlisted(&v, &images, "t-theirs"));
    }

    #[test]
    fn each_class_goes_only_when_nothing_of_this_node_uses_it() {
        let images = store();
        let mut k = knowledge();
        k.kept = current();
        let v = classify(&images, &k);
        let removes = |id| verdict(&v, &images, id).remove;
        let class = |id| verdict(&v, &images, id).class;

        assert_eq!(class("b1"), Class::Base);
        assert!(removes("b1"), "a superseded base nothing stands on");
        assert!(!removes("b2"), "the pinned base");
        assert!(!removes("b0"), "the current build stands on it");
        assert!(verdict(&v, &images, "b0").reason.contains("built on it"));

        assert_eq!(class("r-old"), Class::Repository);
        assert!(removes("r-old"));
        assert!(!removes("r-cur"));

        assert_eq!(class("s-old"), Class::Snapshot);
        assert!(removes("s-old"));
        assert!(!removes("s-cur"));

        assert_eq!(class("dangling"), Class::Dangling);
        assert!(removes("dangling"));

        assert!(unlisted(&v, &images, "theirs"), "another node's label");
        assert!(unlisted(&v, &images, "other"), "not a name this node makes");
    }

    #[test]
    fn an_unlabelled_image_is_unowned_until_adopted() {
        let images = store();
        let mut k = knowledge();
        k.kept = current();
        let v = classify(&images, &k);
        let unlabelled = verdict(&v, &images, "unlabelled");
        assert_eq!(unlabelled.class, Class::Unowned);
        assert!(!unlabelled.remove);
        k.adopt_unlabelled = true;
        let v = classify(&images, &k);
        let adopted = verdict(&v, &images, "unlabelled");
        assert_eq!(adopted.class, Class::Repository);
        assert!(adopted.remove);
        // A dangling image with no label is nobody's that can be told.
        let mut images = store();
        images.push(image("bare", Some("b2"), &[], BTreeMap::new()));
        assert!(unlisted(&classify(&images, &k), &images, "bare"));
    }

    #[test]
    fn nothing_in_use_or_new_or_named_by_another_goes() {
        let mut images = store();
        let mut k = knowledge();
        k.kept = current();
        images
            .iter_mut()
            .find(|i| i.id == "r-old")
            .unwrap()
            .containers = 1;
        images
            .iter_mut()
            .find(|i| i.id == "s-old")
            .unwrap()
            .created_ms = NOW - 1000;
        images
            .iter_mut()
            .find(|i| i.id == "dangling")
            .unwrap()
            .names
            .push("localhost/mine:1".into());
        let v = classify(&images, &k);
        let r = verdict(&v, &images, "r-old");
        assert!(!r.remove && r.reason.contains("container"), "{r:?}");
        let s = verdict(&v, &images, "s-old");
        assert!(!s.remove && s.reason.contains("last hour"), "{s:?}");
        // Named by someone else now, so not a dangling one, and not one of
        // this node's names.
        assert!(unlisted(&v, &images, "dangling"));
        // A container on the superseded build keeps the base it stands on.
        assert!(!verdict(&v, &images, "b2").remove);
    }

    #[test]
    fn an_image_that_stays_keeps_what_it_is_built_on() {
        // A snapshot kept by its label alone (no recorded parent) keeps the
        // build it was made from, and that build its base.
        let mut images = store();
        images.iter_mut().find(|i| i.id == "s-cur").unwrap().parent = None;
        images.iter_mut().find(|i| i.id == "s-old").unwrap().parent = None;
        let mut k = knowledge();
        k.kept = vec![current().remove(1)];
        let v = classify(&images, &k);
        assert!(!verdict(&v, &images, "r-cur").remove);
        assert!(!verdict(&v, &images, "b0").remove);
        // An unlisted image built on one of this node's keeps it too.
        let mut images = store();
        images.push(image(
            "child",
            Some("r-old"),
            &["localhost/someone:1"],
            BTreeMap::new(),
        ));
        let v = classify(&images, &k);
        assert!(!verdict(&v, &images, "r-old").remove);
    }

    /// A layered image built on a repository image stands on the build's
    /// unnamed layers, not on the repository image itself. They go with it
    /// (the store prunes them), so one list shows the whole chain a removal
    /// frees rather than the next layer down only once the first has gone.
    #[test]
    fn a_chain_through_unnamed_layers_goes_in_one_list() {
        let mut images = store();
        images.push(image("src", None, &[&format!("{REPO}-src:k")], ours()));
        images.push(image(
            "dockerfile",
            Some("src"),
            &[&format!("{REPO}:k")],
            ours(),
        ));
        images.push(image("step-1", Some("dockerfile"), &[], ours()));
        images.push(image("step-2", Some("step-1"), &[], ours()));
        images.push(image(
            "layer",
            Some("step-2"),
            &[&format!("{REPO}-claude:k")],
            ours(),
        ));
        let mut k = knowledge();
        k.kept = current();
        k.legacy = true;
        let v = classify(&images, &k);
        for id in ["layer", "dockerfile", "src"] {
            assert!(verdict(&v, &images, id).remove, "{id}");
        }
        assert!(unlisted(&v, &images, "step-1"));
        // An unnamed layer something that stays is built on still holds.
        k.legacy = false;
        let v = classify(&images, &k);
        let dockerfile = verdict(&v, &images, "dockerfile");
        assert!(!dockerfile.remove && dockerfile.reason.contains("built on it"));
        // As does one a container uses.
        k.legacy = true;
        images
            .iter_mut()
            .find(|i| i.id == "step-1")
            .unwrap()
            .containers = 1;
        assert!(!verdict(&classify(&images, &k), &images, "dockerfile").remove);
    }

    /// A container the sweep removes first (a leftover transfer's) no longer
    /// counts, so the dry run lists the image it held as going.
    #[test]
    fn a_container_the_sweep_removes_first_holds_nothing() {
        let mut images = store();
        images.push(image(
            "h",
            None,
            &["localhost/tracon-harness-claude:latest"],
            BTreeMap::new(),
        ));
        images.last_mut().unwrap().containers = 1;
        let mut k = knowledge();
        k.kept = current();
        k.legacy = true;
        let h = verdict(&classify(&images, &k), &images, "h").clone();
        assert!(!h.remove && h.reason.contains("container"), "{h:?}");
        k.departing = vec!["h".into()];
        assert!(verdict(&classify(&images, &k), &images, "h").remove);
        // Only the containers that leave: another still holds it.
        images.last_mut().unwrap().containers = 2;
        assert!(!verdict(&classify(&images, &k), &images, "h").remove);
    }

    /// Each pass of an applied sweep lists anew; an image an earlier pass
    /// could not remove is not offered again, and keeps what it stands on.
    #[test]
    fn a_pass_leaves_out_what_an_earlier_one_could_not_remove() {
        let mut images = store();
        images.push(image(
            "b9",
            None,
            &[&format!("{BASE}:0.40.0")],
            BTreeMap::new(),
        ));
        images.push(image("r-9", Some("b9"), &[&format!("{REPO}:9")], ours()));
        let mut k = knowledge();
        k.kept = current();
        let first = pass(&images, &k, &HashMap::new());
        assert!(verdict(&first, &images, "r-9").remove);
        assert!(verdict(&first, &images, "b9").remove);
        let failed = HashMap::from([("r-9".to_string(), "in use".to_string())]);
        let next = pass(&images, &k, &failed);
        assert!(unlisted(&next, &images, "r-9"));
        let b9 = verdict(&next, &images, "b9");
        assert!(!b9.remove && b9.reason.contains("built on it"), "{b9:?}");
        assert!(verdict(&next, &images, "r-old").remove);
    }

    #[test]
    fn legacy_images_go_only_when_asked() {
        let mut images = store();
        images.push(image(
            "h",
            None,
            &["localhost/tracon-harness-claude:latest"],
            BTreeMap::new(),
        ));
        images.push(image(
            "layer",
            Some("r-cur"),
            &[&format!("{REPO}-claude:k")],
            ours(),
        ));
        images.push(image("src", None, &[&format!("{REPO}-src:k")], ours()));
        let mut k = knowledge();
        k.kept = current();
        // Without --legacy: listed, kept.
        let v = classify(&images, &k);
        for id in ["h", "layer", "src"] {
            let it = verdict(&v, &images, id);
            assert_eq!(it.class, Class::Legacy, "{id}");
            assert!(!it.remove && it.reason.contains("--legacy"), "{it:?}");
        }
        // With it.
        k.legacy = true;
        let v = classify(&images, &k);
        for id in ["h", "layer", "src"] {
            assert!(verdict(&v, &images, id).remove, "{id}");
        }
        // The gateway's image is legacy only where the caller names it,
        // as `gc::legacy_repositories` does; this knowledge names none.
        assert!(!k.legacy_repositories.iter().any(|r| r.contains("gateway")));
    }

    /// The store after upgrades across releases: the pinned base also under
    /// the tag of the release before (carried over unchanged), a base only
    /// the pinned one stands on, one the current build stands on, and one
    /// nothing stands on.
    #[test]
    fn base_tags_of_other_releases_are_legacy_one_by_one() {
        let tag = |version: &str| format!("{BASE}:{version}");
        let images = vec![
            image("b46", None, &[&tag("0.46.0")], BTreeMap::new()),
            image("b52", None, &[&tag("0.52.0")], BTreeMap::new()),
            image("b55", None, &[&tag("0.55.0")], BTreeMap::new()),
            image("pin", Some("b55"), &[&tag("0.57.0"), &tag("0.56.0")], {
                BTreeMap::new()
            }),
            image("r-cur", Some("b52"), &[&format!("{REPO}:cur")], ours()),
        ];
        let mut k = knowledge();
        k.pinned_base = Some(format!("{BASE}@sha256:pin"));
        k.configured_base = Some(tag("0.57.0"));
        k.kept = vec![Kept {
            reference: format!("{REPO}@sha256:r-cur"),
            why: "the current build of app".into(),
        }];
        let of = |v: &[Verdict], name: &str| -> Option<Verdict> {
            v.iter().find(|v| v.tag.as_deref() == Some(name)).cloned()
        };

        // Without --legacy: every other release's tag listed, none goes.
        let v = classify(&images, &k);
        for version in ["0.52.0", "0.55.0", "0.56.0"] {
            let t = of(&v, &tag(version)).unwrap_or_else(|| panic!("{version}: {v:#?}"));
            assert_eq!(t.class, Class::Legacy);
            assert!(!t.remove, "{t:?}");
        }
        assert!(of(&v, &tag("0.55.0")).unwrap().reason.contains("--legacy"));

        k.legacy = true;
        let v = classify(&images, &k);
        let stale = of(&v, &tag("0.55.0")).unwrap();
        assert!(stale.remove, "only the pinned base stands on it: {stale:?}");
        assert!(stale.reason.contains("only other stock bases"), "{stale:?}");
        assert_eq!(stale.reclaim, 0, "the image stays");
        let carried = of(&v, &tag("0.56.0")).unwrap();
        assert!(carried.remove, "another release's tag on the pinned base");
        assert!(carried.reason.contains("pins"), "{carried:?}");
        let live = of(&v, &tag("0.52.0")).unwrap();
        assert!(!live.remove, "the current build stands on it: {live:?}");
        assert_eq!(live.reason, format!("{REPO}:cur is built on it"));
        // The tag the node pins by is no other release's.
        assert!(of(&v, &tag("0.57.0")).is_none(), "{v:#?}");
        let pinned = verdict(&v, &images, "pin");
        assert!(!pinned.remove && pinned.tag.is_none());
        // A base nothing stands on goes whole, as a base.
        let gone = verdict(&v, &images, "b46");
        assert!(gone.class == Class::Base && gone.remove, "{gone:?}");
        assert!(of(&v, &tag("0.46.0")).is_none());
        // The legacy list names each tag once.
        let names: Vec<String> = v
            .iter()
            .filter(|v| v.class == Class::Legacy)
            .map(|v| verdict_name(&images, v))
            .collect();
        for version in ["0.52.0", "0.55.0", "0.56.0"] {
            assert_eq!(names.iter().filter(|n| **n == tag(version)).count(), 1);
        }

        // A node that does not take pulled bases for its own untags none.
        k.bases_are_ours = false;
        let v = classify(&images, &k);
        assert!(
            v.iter().filter(|v| v.tag.is_some()).all(|v| !v.remove),
            "{v:#?}"
        );
    }

    #[test]
    fn a_node_with_its_own_prefix_leaves_bases_to_the_store_s_node() {
        let images = store();
        let mut k = knowledge();
        k.kept = current();
        k.bases_are_ours = false;
        let v = classify(&images, &k);
        let b1 = verdict(&v, &images, "b1");
        assert!(
            !b1.remove && b1.reason.contains("--adopt-unlabelled"),
            "{b1:?}"
        );
        k.adopt_unlabelled = true;
        assert!(verdict(&classify(&images, &k), &images, "b1").remove);
        // Unpinned, nothing is superseded.
        k.pinned_base = None;
        assert!(!verdict(&classify(&images, &k), &images, "b1").remove);
    }

    #[test]
    fn a_node_s_prefix_and_id_both_have_to_match() {
        let images = store();
        let mut k = knowledge();
        k.kept = current();
        k.node_id = "node-b".into();
        let v = classify(&images, &k);
        assert!(unlisted(&v, &images, "r-old"));
        assert!(!unlisted(&v, &images, "theirs"));
        let mut k = knowledge();
        k.prefix = "spike".into();
        let v = classify(&images, &k);
        // Its own names are `spike-repo-…`, and the labels say `tracon`.
        assert!(unlisted(&v, &images, "r-old"));
        assert!(unlisted(&v, &images, "unlabelled"));
    }

    #[test]
    fn reclaim_counts_what_an_image_adds_to_what_it_stands_on() {
        let mut images = store();
        images.iter_mut().find(|i| i.id == "r-old").unwrap().size = 350;
        let v = classify(&images, &knowledge());
        assert_eq!(verdict(&v, &images, "r-old").reclaim, 250);
        assert_eq!(verdict(&v, &images, "b1").reclaim, 100);
    }

    #[test]
    fn names_and_references_resolve() {
        assert_eq!(repository_of("localhost/a:1"), "localhost/a");
        assert_eq!(repository_of("localhost:5000/a"), "localhost:5000/a");
        assert_eq!(repository_of("localhost:5000/a:t"), "localhost:5000/a");
        assert_eq!(repository_of("ghcr.io/a/b@sha256:00"), "ghcr.io/a/b");
        let images = store();
        assert_eq!(resolve_in(&images, &format!("{REPO}:old")), Some(4));
        assert_eq!(
            resolve_in(&images, &format!("{REPO}@sha256:r-old")),
            Some(4)
        );
        assert_eq!(resolve_in(&images, "r-old"), Some(4));
        assert_eq!(resolve_in(&images, "nothing:1"), None);
    }

    const DO: &str = "registry.example.com/acme/tracon-do-sandbox";

    /// A DigitalOcean template's source an older node built stays until the
    /// operator asks for legacy images, and then goes like the rest of them.
    #[test]
    fn a_template_source_left_by_an_older_node_is_legacy() {
        let images = vec![
            image("s1", None, &[&format!("{SNAP}:1")], snapshot_labels("x")),
            // Built on a snapshot, so it carries the snapshot's labels too.
            image(
                "t1",
                Some("s1"),
                &[&format!("{DO}:1111111111111111")],
                snapshot_labels("x"),
            ),
            // Another node's prefix: not this node's name.
            image(
                "t3",
                None,
                &["registry.example.com/acme/other-do-sandbox:3333333333333333"],
                ours(),
            ),
            // Unlabelled: listed, never removed without adopting.
            image(
                "t4",
                None,
                &[&format!("{DO}:4444444444444444")],
                BTreeMap::new(),
            ),
        ];
        let mut k = knowledge();
        let verdicts = classify(&images, &k);
        let t1 = verdict(&verdicts, &images, "t1");
        assert_eq!((t1.class, t1.remove), (Class::Legacy, false));
        assert!(t1.reason.contains("--legacy"), "{}", t1.reason);
        assert!(unlisted(&verdicts, &images, "t3"));
        let t4 = verdict(&verdicts, &images, "t4");
        assert_eq!((t4.class, t4.remove), (Class::Unowned, false));
        // The snapshot under it stays while it does.
        assert!(!verdict(&verdicts, &images, "s1").remove);

        k.legacy = true;
        let verdicts = classify(&images, &k);
        let t1 = verdict(&verdicts, &images, "t1");
        assert_eq!((t1.class, t1.remove), (Class::Legacy, true));
        assert!(t1.reason.contains("template's source"), "{}", t1.reason);
        assert!(verdict(&verdicts, &images, "s1").remove);
    }

    #[test]
    fn a_template_source_in_use_or_new_stays() {
        let mut images = vec![
            image("t1", None, &[&format!("{DO}:1111111111111111")], ours()),
            image("t2", None, &[&format!("{DO}:2222222222222222")], ours()),
        ];
        images[0].containers = 1;
        images[1].created_ms = NOW - 1000;
        let mut k = knowledge();
        k.legacy = true;
        let verdicts = classify(&images, &k);
        assert!(!verdict(&verdicts, &images, "t1").remove);
        assert!(!verdict(&verdicts, &images, "t2").remove);
    }

    #[test]
    fn untagged_layers_are_untied_only_when_nothing_claims_them() {
        let mut images = vec![
            image("named", None, &["docker.io/library/x:1"], BTreeMap::new()),
            // A layer under a named image: tied.
            image("l1", None, &[], BTreeMap::new()),
            image("top", Some("l1"), &["localhost/y:1"], BTreeMap::new()),
            // A failed build's chain: nothing above it.
            image("f1", Some("named"), &[], BTreeMap::new()),
            image("f2", Some("f1"), &[], BTreeMap::new()),
            // Labelled by some node: that node's sweep's.
            image("d1", None, &[], ours()),
            // Used by a container.
            image("c1", None, &[], BTreeMap::new()),
        ];
        images[6].containers = 1;
        images[3].size = 150;
        images[4].size = 180;
        let untied: Vec<&str> = untied_layers(&images)
            .into_iter()
            .map(|at| images[at].id.as_str())
            .collect();
        assert_eq!(untied, ["f1", "f2"]);
        assert_eq!(own_size(&images, 3), 50);
        assert_eq!(own_size(&images, 4), 30);
    }

    #[test]
    fn a_failed_build_takes_only_its_own_new_layers() {
        let before: HashSet<String> = ["base", "old"].map(str::to_string).into();
        let at = |ms: i64, mut image: Image| {
            image.created_ms = ms;
            image
        };
        let images = vec![
            at(
                0,
                image("base", None, &["localhost/base:1"], BTreeMap::new()),
            ),
            // Existed before: never taken, though untagged.
            at(0, image("old", Some("base"), &[], BTreeMap::new())),
            at(5_000, image("n1", Some("base"), &[], BTreeMap::new())),
            at(6_000, image("n2", Some("n1"), &[], BTreeMap::new())),
            // The tag landed before the build was killed.
            at(
                7_000,
                image("n3", Some("n2"), &["localhost/t:1"], BTreeMap::new()),
            ),
            // Another build's, finished meanwhile: named, and what it is
            // built on stays.
            at(6_000, image("o1", Some("base"), &[], BTreeMap::new())),
            at(
                6_500,
                image("o2", Some("o1"), &["localhost/other:1"], BTreeMap::new()),
            ),
            // Made before the build began.
            at(1_000, image("early", Some("base"), &[], BTreeMap::new())),
        ];
        let going: Vec<&str> =
            failed_build_leftovers(&before, &images, 4_000, 8_000, "localhost/t:1")
                .into_iter()
                .map(|at| images[at].id.as_str())
                .collect();
        assert_eq!(going, ["n3", "n2", "n1"], "deepest first");
        // A tag given without `localhost/` matches as Podman names it.
        assert_eq!(
            failed_build_leftovers(&before, &images, 4_000, 8_000, "t:1").len(),
            3
        );
        // A layer something else stands on stays, and so does what it is on.
        let mut held = images.clone();
        held.push(at(
            7_500,
            image("x", Some("n2"), &["localhost/x:1"], BTreeMap::new()),
        ));
        let going: Vec<&str> =
            failed_build_leftovers(&before, &held, 4_000, 8_000, "localhost/t:1")
                .into_iter()
                .map(|at| held[at].id.as_str())
                .collect();
        assert_eq!(going, ["n3"]);
    }
}
