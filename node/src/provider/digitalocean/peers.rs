//! A consumer's side of templates made by peers (`[digitalocean] templates
//! = "peer"`): what each builder says in its hello of the templates it
//! holds, and which of them this node has asked for.
//!
//! Only a hello the mirror verified as the sender's own is recorded (a node
//! speaks only for itself). A builder says hello when what it holds changes,
//! not on a timer, so its last word stands until its next one: a template it
//! called ready is DigitalOcean's to keep and stays usable while the builder
//! is asleep or this node restarts (the word is kept in [`FILE`]). One that
//! turns out to be gone is forgotten when a create is refused for it
//! ([`forget_template`]). Only a builder the hub sees connected is asked to
//! make anything.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use super::shared::{Advert, AdvertState, Adverts};
use super::templates::TemplateState;

/// The file under the state directory that holds what builders last said.
pub const FILE: &str = "digitalocean/peer-templates.json";

/// How often a template that is not ready, or that no builder holds, is
/// asked for again.
pub const ASK_AGAIN: Duration = Duration::from_secs(15 * 60);

/// How often a failed one is.
pub const ASK_AFTER_FAILURE: Duration = Duration::from_secs(3600);

/// How often a ready one in use is asked for, so its builder keeps it.
pub const TOUCH_EVERY: Duration = Duration::from_secs(24 * 3600);

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct Builder {
    name: String,
    /// Whether the hub sees it connected: never read back from the file.
    #[serde(skip)]
    reachable: bool,
    templates: Vec<Advert>,
}

/// What this node asked one builder for one key, and what came back.
#[derive(Debug, Clone)]
struct Asked {
    peer: String,
    at_ms: i64,
    refused: Option<String>,
}

#[derive(Default)]
struct Peers {
    builders: HashMap<String, Builder>,
    asked: HashMap<String, Asked>,
    /// Where the builders' words are kept, once [`load`] named it.
    path: Option<PathBuf>,
}

impl Peers {
    fn save(&self) {
        let Some(path) = &self.path else { return };
        let write = || -> std::io::Result<()> {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let tmp = path.with_extension("json.tmp");
            std::fs::write(&tmp, serde_json::to_vec_pretty(&self.builders)?)?;
            std::fs::rename(&tmp, path)
        };
        if let Err(error) = write() {
            tracing::warn!(%error, path = %path.display(), "what builders said of their templates not saved");
        }
    }
}

/// Take up what builders last said from `path`, and keep it there from now
/// on. None of them counts as connected until the hub says so. A file that
/// is missing or unreadable holds nothing.
pub fn load(path: PathBuf) {
    let mut builders = std::fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<HashMap<String, Builder>>(&bytes).ok())
        .unwrap_or_default();
    for builder in builders.values_mut() {
        builder
            .templates
            .retain(|a| super::portable::valid_key(&a.key) && template_name(&a.name));
    }
    let mut peers = peers().lock().unwrap();
    // A hello that arrived before the file was read is the newer word.
    for (id, builder) in builders {
        peers.builders.entry(id).or_insert(builder);
    }
    peers.path = Some(path);
}

fn peers() -> &'static Mutex<Peers> {
    static PEERS: std::sync::OnceLock<Mutex<Peers>> = std::sync::OnceLock::new();
    PEERS.get_or_init(Default::default)
}

/// Record `sender`'s word from its verified hello: `adverts` is its
/// `do_templates`, absent for a node that builds none. `reachable` is
/// whether the hub sees it connected now; a hello read from the hub's
/// backlog may be from a node that has since gone.
pub fn record(sender: &str, name: &str, adverts: Option<&serde_json::Value>, reachable: bool) {
    let mut peers = peers().lock().unwrap();
    match adverts.and_then(|v| serde_json::from_value::<Adverts>(v.clone()).ok()) {
        Some(adverts) => {
            let templates = adverts
                .templates
                .into_iter()
                .filter(|a| super::portable::valid_key(&a.key) && template_name(&a.name))
                .collect();
            peers.builders.insert(
                sender.to_string(),
                Builder {
                    name: name.to_string(),
                    reachable,
                    templates,
                },
            );
        }
        None => {
            peers.builders.remove(sender);
        }
    }
    peers.save();
}

/// The hub's word on whether the node `id` is connected.
pub fn presence(id: &str, reachable: bool) {
    if let Some(builder) = peers().lock().unwrap().builders.get_mut(id) {
        builder.reachable = reachable;
    }
}

/// Forget the template `name`, which DigitalOcean no longer has, whichever
/// builder called it ready: it is asked for again, and its builder says so
/// when it has made it anew.
pub fn forget_template(name: &str) {
    let mut peers = peers().lock().unwrap();
    let mut changed = false;
    for builder in peers.builders.values_mut() {
        let before = builder.templates.len();
        builder.templates.retain(|a| a.name != name);
        changed |= builder.templates.len() != before;
    }
    if changed {
        peers.save();
    }
}

/// Whether a builder's word names a template as the runtime names one:
/// what goes into each session's manifest here.
fn template_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 63
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Whether `id` (a node id or name) is the builder `wanted` names.
fn names(id: &str, builder: &Builder, wanted: &str) -> bool {
    id == wanted || builder.name == wanted
}

/// The builders `only` allows, by id: every one whose word is held, or
/// with `connected` only those the hub sees now.
fn candidates<'a>(
    peers: &'a Peers,
    only: Option<&'a str>,
    connected: bool,
) -> impl Iterator<Item = (&'a String, &'a Builder)> + 'a {
    let mut found: Vec<_> = peers
        .builders
        .iter()
        .filter(move |(id, b)| (b.reachable || !connected) && only.is_none_or(|w| names(id, b, w)))
        .collect();
    found.sort_by(|a, b| a.0.cmp(b.0));
    found.into_iter()
}

/// A ready template for `key` and the builder that made it, `(id, name,
/// template)`, whether or not that builder is connected now.
pub fn ready(key: &str, only: Option<&str>) -> Option<(String, String, String)> {
    let peers = peers().lock().unwrap();
    let found = candidates(&peers, only, false).find_map(|(id, b)| {
        b.templates
            .iter()
            .find(|a| a.key == key && a.state == AdvertState::Ready)
            .map(|a| (id.clone(), b.name.clone(), a.name.clone()))
    });
    found
}

/// The builder to ask for `key`, `(id, name)`, among those connected now:
/// the one `only` names, else one that already lists it, else the first.
pub fn builder_for(key: &str, only: Option<&str>) -> Option<(String, String)> {
    let peers = peers().lock().unwrap();
    let all: Vec<_> = candidates(&peers, only, true).collect();
    all.iter()
        .find(|(_, b)| b.templates.iter().any(|a| a.key == key))
        .or_else(|| all.first())
        .map(|(id, b)| ((*id).clone(), b.name.clone()))
}

/// Where `key`'s template stands, as the builders say and as this node
/// asked.
pub fn state(key: &str, only: Option<&str>) -> TemplateState {
    let peers = peers().lock().unwrap();
    let held: Vec<_> = candidates(&peers, only, false).collect();
    let all: Vec<_> = candidates(&peers, only, true).collect();
    let listed = held.iter().find_map(|(_, b)| {
        b.templates
            .iter()
            .filter(|a| a.key == key)
            .min_by_key(|a| match a.state {
                AdvertState::Ready => 0,
                AdvertState::Building => 1,
                AdvertState::Preparing => 2,
                AdvertState::Failed => 3,
            })
            .map(|a| (b.name.clone(), a.clone()))
    });
    match listed {
        Some((_, a)) if a.state == AdvertState::Ready => TemplateState::Ready {
            template_id: a.name,
        },
        Some((peer, a)) if a.state == AdvertState::Failed => TemplateState::Failed {
            reason: format!(
                "on {peer}: {}",
                a.reason.unwrap_or_else(|| "it failed".into())
            ),
        },
        Some((peer, a)) => TemplateState::OnPeer {
            peer,
            detail: match a.state {
                AdvertState::Building => "building",
                _ => "preparing",
            }
            .into(),
        },
        None => match (peers.asked.get(key), all.is_empty()) {
            (
                Some(Asked {
                    refused: Some(why),
                    peer,
                    ..
                }),
                _,
            ) => TemplateState::Failed {
                reason: format!("{peer} refused it: {why}"),
            },
            (Some(asked), _) => TemplateState::OnPeer {
                peer: asked.peer.clone(),
                detail: "asked for".into(),
            },
            (None, true) => TemplateState::NoBuilder {
                named: only.map(str::to_string),
            },
            (None, false) => TemplateState::Unknown,
        },
    }
}

/// Whether `key` should be asked for now, given where it stands.
pub fn should_ask(key: &str, state: &TemplateState, now: i64) -> bool {
    let since = peers()
        .lock()
        .unwrap()
        .asked
        .get(key)
        .map(|a| now - a.at_ms);
    let after = match state {
        TemplateState::Ready { .. } => TOUCH_EVERY,
        TemplateState::Failed { .. } => ASK_AFTER_FAILURE,
        TemplateState::NoBuilder { .. } => return false,
        _ => ASK_AGAIN,
    };
    since.is_none_or(|since| since >= after.as_millis() as i64)
}

/// This node asked `peer` (by name) for `key` at `now`.
pub fn asked(key: &str, peer: &str, now: i64) {
    peers().lock().unwrap().asked.insert(
        key.to_string(),
        Asked {
            peer: peer.to_string(),
            at_ms: now,
            refused: None,
        },
    );
}

/// What `peer` answered: a refusal is shown until it is asked again.
pub fn answered(key: &str, peer: &str, refused: Option<String>) {
    if let Some(asked) = peers()
        .lock()
        .unwrap()
        .asked
        .get_mut(key)
        .filter(|a| a.peer == peer)
    {
        asked.refused = refused;
    }
}

#[cfg(test)]
pub(crate) fn clear() {
    *peers().lock().unwrap() = Peers::default();
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn advert(state: &str) -> serde_json::Value {
        serde_json::json!({"templates": [
            {"key": KEY, "name": "tracon-tp-0123456789abcdef", "state": state},
            {"key": "not a key", "name": "x", "state": "ready"},
        ]})
    }

    /// The static is one per process, and these tests each start from an
    /// empty one.
    fn alone() -> std::sync::MutexGuard<'static, ()> {
        static ONE: Mutex<()> = Mutex::new(());
        let guard = ONE.lock().unwrap_or_else(|e| e.into_inner());
        clear();
        guard
    }

    /// A builder's last word is what the template's state is; asking is
    /// paced by it; and a builder named in the settings is the only one
    /// taken.
    #[test]
    fn a_builders_hello_says_where_a_template_stands() {
        let _alone = alone();
        let now = 1_000_000;
        assert_eq!(state(KEY, None), TemplateState::NoBuilder { named: None });
        record("node-b", "builder", Some(&advert("building")), true);
        assert_eq!(
            state(KEY, None),
            TemplateState::OnPeer {
                peer: "builder".into(),
                detail: "building".into()
            }
        );
        assert_eq!(ready(KEY, None), None);
        assert!(should_ask(KEY, &state(KEY, None), now));
        asked(KEY, "builder", now);
        assert!(!should_ask(KEY, &state(KEY, None), now + 1));

        record("node-b", "builder", Some(&advert("ready")), true);
        assert_eq!(
            ready(KEY, None),
            Some((
                "node-b".into(),
                "builder".into(),
                "tracon-tp-0123456789abcdef".into()
            ))
        );
        assert_eq!(ready(KEY, Some("builder")).unwrap().0, "node-b");
        assert_eq!(ready(KEY, Some("node-b")).unwrap().0, "node-b");
        assert_eq!(ready(KEY, Some("other")), None);
        let touched = now + TOUCH_EVERY.as_millis() as i64;
        assert!(!should_ask(KEY, &state(KEY, None), now + 1));
        assert!(should_ask(KEY, &state(KEY, None), touched));
        // Builds no more.
        record("node-b", "builder", None, true);
        assert_eq!(builder_for(KEY, None), None);

        record(
            "node-c",
            "other",
            Some(&serde_json::json!({"templates": []})),
            true,
        );
        assert_eq!(
            builder_for(KEY, None),
            Some(("node-c".into(), "other".into()))
        );
        answered(KEY, "other", Some("no recipe".into()));
        // Asked of another peer: its answer is not this one's.
        assert!(matches!(state(KEY, None), TemplateState::OnPeer { .. }));
        asked(KEY, "other", now);
        answered(KEY, "other", Some("no recipe".into()));
        assert!(matches!(state(KEY, None), TemplateState::Failed { .. }));
        // A builder's refusal naming the part that differs is what the
        // asking node's runtime line says.
        let why = "this node's template key for the stock base differs from the asking node's: \
                   services: this node has browser (release:157), the asking node has none";
        answered(KEY, "other", Some(why.into()));
        match state(KEY, None) {
            TemplateState::Failed { reason } => {
                assert_eq!(reason, format!("other refused it: {why}"))
            }
            other => panic!("{other:?}"),
        }
        clear();
    }

    /// A builder says hello when something changes, not on a timer, and a
    /// laptop that builds sleeps: the template it called ready stays the
    /// one to start from however long ago that was, but nothing is asked of
    /// a builder the hub does not see.
    #[test]
    fn a_ready_template_outlasts_its_builders_presence() {
        let _alone = alone();
        record("node-b", "builder", Some(&advert("ready")), true);
        presence("node-b", false);
        assert_eq!(
            ready(KEY, None).map(|(_, _, template)| template),
            Some("tracon-tp-0123456789abcdef".into())
        );
        assert!(matches!(state(KEY, None), TemplateState::Ready { .. }));
        assert_eq!(builder_for(KEY, None), None);
        // A hello read from the hub's backlog, from a node that has gone.
        record("node-c", "other", Some(&advert("building")), false);
        assert_eq!(builder_for(KEY, None), None);
        presence("node-c", true);
        assert_eq!(
            builder_for(KEY, None),
            Some(("node-c".into(), "other".into()))
        );
        // The hub's word on a node that builds nothing changes nothing.
        presence("node-z", true);
        assert_eq!(builder_for(KEY, Some("node-z")), None);

        // DigitalOcean no longer has it: no one's word for it stands.
        forget_template("tracon-tp-0123456789abcdef");
        assert_eq!(ready(KEY, None), None);
        clear();
    }

    /// What builders said is kept across a restart of this node, with no
    /// builder taken as connected until the hub says so; a hello that came
    /// first is the newer word.
    #[test]
    fn a_builders_word_is_kept_across_a_restart() {
        let _alone = alone();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        load(path.clone());
        record("node-b", "builder", Some(&advert("ready")), true);
        record("node-c", "other", Some(&advert("ready")), true);
        assert!(path.is_file());

        clear();
        record("node-c", "other", Some(&advert("building")), true);
        load(path.clone());
        assert_eq!(ready(KEY, Some("node-b")).unwrap().1, "builder");
        assert_eq!(builder_for(KEY, Some("node-b")), None);
        assert_eq!(ready(KEY, Some("node-c")), None);

        forget_template("tracon-tp-0123456789abcdef");
        clear();
        load(path);
        assert_eq!(ready(KEY, None), None);
        clear();
    }
}
