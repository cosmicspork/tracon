//! The event stream the interface consumes. Persisted events carry their store
//! `seq` as the SSE id, so a client that reconnects with `Last-Event-ID` gets
//! exactly what it missed. Ephemeral frames (live chunks, tool progress,
//! snapshots) carry no id: they are superseded by the persisted event or by a
//! refetch, and replaying them would be noise.

use std::sync::{Arc, Mutex};

use serde::Serialize;
use serde_json::Value;
use tokio::sync::{broadcast, mpsc};
use tokio_util::sync::CancellationToken;

use crate::store::{PermissionView, SessionRow};

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Frame {
    Event {
        seq: i64,
        /// The node that owns the session. Local events carry this node's id;
        /// mirrored ones carry the owner's.
        node_id: String,
        session_id: String,
        kind: String,
        ref_id: Option<String>,
        payload: Value,
        at_ms: i64,
    },
    /// A call from a harness the operator runs themselves. Its seq is the
    /// channel log's, not the event table's, so it is never an SSE id.
    ExternalEvent(Box<crate::store::external::ExternalEventRow>),
    Chunk {
        session_id: String,
        message_id: Option<String>,
        kind: &'static str,
        text: String,
    },
    ToolUpdate {
        session_id: String,
        tool_call_id: String,
        status: Option<String>,
        /// The end of what a running call has printed so far, as text.
        #[serde(skip_serializing_if = "Option::is_none")]
        output: Option<String>,
    },
    Session(Box<SessionRow>),
    Queue {
        /// Each request with the intent of the session that raised it: the
        /// card the operator answers is built from this frame alone.
        waiting: Vec<PermissionView>,
    },
    Reviews {
        waiting: Vec<crate::store::ReviewRow>,
    },
    Node(Value),
    /// Hub reachability and mesh counters, for the banner.
    Mesh(Value),
    /// Every configured model provider and its state on this node.
    Providers {
        providers: Vec<Value>,
    },
    /// Record changes: local ones on their way to the mesh, or mirrored ones
    /// that won here, for the interface.
    Changes {
        channel: String,
        changes: Vec<proto::frame::Change>,
    },
    /// An operator name set or reverted, here or on a peer: `name` is null
    /// after a revert, when the record reads by its generated name again.
    /// Derived from the `entity_name` changes a `Changes` frame carries, for
    /// subscribers only; the change itself is what replicates.
    Name {
        channel: String,
        kind: String,
        id: String,
        name: Option<String>,
    },
    /// Open promotion batches: the third thing that can wait on the operator.
    Promotions {
        waiting: Vec<crate::store::PromotionRow>,
    },
    /// Unanswered `ask_operator` questions, published when one is asked,
    /// answered or withdrawn, so the notifier hears of it. The interface polls
    /// for these instead. This node's own questions on a session go to the
    /// channel's members, who show and answer them as their own.
    Questions {
        waiting: Vec<crate::store::OperatorQuestionRow>,
    },
    /// Whether this node is holding its machine awake, and the last suspend
    /// it noticed. This node's alone; never forwarded.
    Awake(Value),
    /// What a restart of this node would change, and one asked for and
    /// waiting (`GET /api/restart`). This node's alone; never forwarded.
    Restart(Value),
    /// A publication attempt moved on: the step it is on, the steps it
    /// planned, and how it ended with why (`authority::publication_progress`).
    /// Published at every step, so the review page shows the attempt as it
    /// runs. This node's alone; never forwarded: a peer's review page reads
    /// the owner's record.
    Publication(Value),
    /// A peer's review this node watches has new detail from its owner: the
    /// review page reads it again (from what this node now holds, not the
    /// owner). This node's alone; never forwarded.
    ReviewDetail {
        review_id: String,
    },
    /// Schedules changed here or on a peer, or one fired: the Schedules page
    /// reads them again. This node's own are listed to the members of each
    /// of their channels (`Payload::Schedules`).
    Schedules,
    /// The policy pins offered this node changed (`GET
    /// /api/operator-key/pin-offers`): one arrived, was accepted or was
    /// rejected. Read them again.
    PinOffers,
    /// The staged packages waiting for the operator to import changed
    /// (`GET /api/transfers/waiting`): one arrived, was imported, failed to
    /// start or was dismissed. Read the list again.
    Transfers,
}

impl Frame {
    /// The SSE event name.
    pub fn name(&self) -> &'static str {
        match self {
            Frame::Event { .. } => "event",
            Frame::ExternalEvent(_) => "external_event",
            Frame::Chunk { .. } => "chunk",
            Frame::ToolUpdate { .. } => "tool_update",
            Frame::Session(_) => "session",
            Frame::Queue { .. } => "queue",
            Frame::Reviews { .. } => "reviews",
            Frame::Node(_) => "node",
            Frame::Mesh(_) => "mesh",
            Frame::Providers { .. } => "providers",
            Frame::Changes { .. } => "changes",
            Frame::Name { .. } => "name",
            Frame::Promotions { .. } => "promotions",
            Frame::Questions { .. } => "questions",
            Frame::Awake(_) => "awake",
            Frame::Restart(_) => "restart",
            Frame::Publication(_) => "publication",
            Frame::ReviewDetail { .. } => "review_detail",
            Frame::Schedules => "schedules",
            Frame::PinOffers => "pin_offers",
            Frame::Transfers => "transfers",
        }
    }

    /// Only persisted events are replayable, so only they carry an id.
    pub fn id(&self) -> Option<i64> {
        match self {
            Frame::Event { seq, .. } => Some(*seq),
            _ => None,
        }
    }
}

/// Fan-out to connected clients. Slow clients lag and are told to resync rather
/// than holding the node's memory.
///
/// A tap, when set, receives every frame this node originates so the mesh
/// client can forward it. Mirrored frames (state that arrived from a peer) are
/// published untapped, which is what keeps a frame from looping back out.
#[derive(Clone)]
pub struct Bus {
    tx: broadcast::Sender<Frame>,
    tap: Arc<Mutex<Option<mpsc::Sender<Frame>>>>,
    /// Fires when the node is shutting down. SSE streams end when it does, so a
    /// browser holding one open does not stall graceful shutdown (a keep-alive
    /// stream never completes on its own).
    shutdown: CancellationToken,
}

impl Default for Bus {
    fn default() -> Self {
        Self::new()
    }
}

impl Bus {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(1024);
        Self {
            tx,
            tap: Arc::new(Mutex::new(None)),
            shutdown: CancellationToken::new(),
        }
    }

    /// Route every locally originated frame to `tap` as well as to subscribers.
    pub fn with_tap(&self, tap: mpsc::Sender<Frame>) {
        *self.tap.lock().unwrap() = Some(tap);
    }

    /// Publish a frame this node originated: subscribers and the tap.
    pub fn publish(&self, frame: Frame) {
        if let Some(tap) = self.tap.lock().unwrap().as_ref() {
            // The tap consumer persists to an outbox promptly; a full buffer
            // means it has stalled, and dropping here beats blocking a session.
            if let Err(e) = tap.try_send(frame.clone()) {
                tracing::warn!(frame = frame.name(), error = %e, "mesh tap dropped a frame");
            }
        }
        self.publish_untapped(frame);
    }

    /// Publish a frame that arrived from a peer: subscribers only, never the
    /// tap, so mirrored state does not echo back onto the mesh.
    pub fn publish_untapped(&self, frame: Frame) {
        let names = name_frames(&frame);
        // An error here only means nobody is listening.
        let _ = self.tx.send(frame);
        for name in names {
            let _ = self.tx.send(name);
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Frame> {
        self.tx.subscribe()
    }

    /// A handle that resolves when the node begins shutting down.
    pub fn shutdown_token(&self) -> CancellationToken {
        self.shutdown.clone()
    }

    /// Signal every open stream to end.
    pub fn begin_shutdown(&self) {
        self.shutdown.cancel();
    }
}

/// The `name` frames a frame implies: one per operator name a `Changes`
/// frame sets or reverts. Every path a change takes to subscribers (a local
/// write, a mirrored one, a backfill) goes through the bus, so deriving them
/// here is what makes a rename anywhere reach every open tab.
fn name_frames(frame: &Frame) -> Vec<Frame> {
    let Frame::Changes { channel, changes } = frame else {
        return Vec::new();
    };
    changes
        .iter()
        .filter(|c| c.table == crate::store::names::TABLE)
        .filter_map(|c| {
            let (kind, id) = c.id.split_once(':')?;
            let name = match c.op {
                proto::frame::ChangeOp::Delete => None,
                proto::frame::ChangeOp::Upsert => c
                    .row
                    .get("name")
                    .and_then(Value::as_str)
                    .filter(|n| !n.is_empty())
                    .map(str::to_string),
            };
            Some(Frame::Name {
                channel: channel.clone(),
                kind: kind.to_string(),
                id: id.to_string(),
                name,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn event(seq: i64) -> Frame {
        Frame::Event {
            seq,
            node_id: "n".into(),
            session_id: "s".into(),
            kind: "message".into(),
            ref_id: None,
            payload: json!({}),
            at_ms: 0,
        }
    }

    #[test]
    fn only_persisted_events_are_replayable() {
        assert_eq!(event(7).id(), Some(7));
        assert_eq!(event(7).name(), "event");
        let chunk = Frame::Chunk {
            session_id: "s".into(),
            message_id: None,
            kind: "message",
            text: "hi".into(),
        };
        assert_eq!(chunk.id(), None);
        assert_eq!(chunk.name(), "chunk");
    }

    #[tokio::test]
    async fn subscribers_receive_published_frames() {
        let bus = Bus::new();
        let mut rx = bus.subscribe();
        bus.publish(event(1));
        let got = rx.recv().await.unwrap();
        assert_eq!(got.id(), Some(1));
    }

    #[tokio::test]
    async fn publishing_with_no_subscribers_is_not_an_error() {
        Bus::new().publish(event(1));
    }

    #[tokio::test]
    async fn tap_sees_published_but_not_untapped_frames() {
        let bus = Bus::new();
        let (tx, mut rx) = mpsc::channel(4);
        bus.with_tap(tx);
        let mut sub = bus.subscribe();
        bus.publish(event(1));
        bus.publish_untapped(event(2));
        assert_eq!(rx.recv().await.unwrap().id(), Some(1));
        assert!(rx.try_recv().is_err());
        assert_eq!(sub.recv().await.unwrap().id(), Some(1));
        assert_eq!(sub.recv().await.unwrap().id(), Some(2));
    }

    #[tokio::test]
    async fn an_entity_name_change_reaches_subscribers_as_a_name_frame_and_never_the_tap() {
        let bus = Bus::new();
        let (tx, mut tap) = mpsc::channel(4);
        bus.with_tap(tx);
        let mut sub = bus.subscribe();
        let change = |op, row| proto::frame::Change {
            table: "entity_name".into(),
            op,
            id: "session:s1".into(),
            site: "a".into(),
            site_seq: 1,
            hlc_ms: 1,
            hlc_ctr: 0,
            row,
        };
        bus.publish(Frame::Changes {
            channel: "personal".into(),
            changes: vec![change(
                proto::frame::ChangeOp::Upsert,
                json!({"name": "Login flow"}),
            )],
        });
        bus.publish_untapped(Frame::Changes {
            channel: "personal".into(),
            changes: vec![change(proto::frame::ChangeOp::Delete, Value::Null)],
        });
        assert_eq!(tap.recv().await.unwrap().name(), "changes");
        assert!(tap.try_recv().is_err(), "a name frame is never forwarded");
        let mut names = Vec::new();
        while let Ok(f) = sub.try_recv() {
            if let Frame::Name { kind, id, name, .. } = f {
                names.push((kind, id, name));
            }
        }
        assert_eq!(
            names,
            vec![
                ("session".into(), "s1".into(), Some("Login flow".into())),
                ("session".into(), "s1".into(), None),
            ]
        );
    }
}
