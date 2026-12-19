//! The node's way in to a sprite whose network reaches nothing (`dial =
//! "in"`): each sandbox connection is `tracon-sandbox relay <socket>` run in
//! the sprite through the API's WebSocket exec (`Api::exec_socket`), its
//! stdin and stdout carrying the connection to the supervisor listening on
//! that socket. It runs in the node process, with the driver's API client:
//! the token is read from the node's credential store for each open and
//! sent in a header to the API alone, never in an argument, an environment
//! or a log line.
//!
//! The API keeps an exec session running when its WebSocket drops, and each
//! holds one of the sprite's exec slots and keeps it awake, so a connection
//! that ends without the relay having exited has its session killed. While
//! the driver has put the sprite away nothing is opened: an exec starts a
//! suspended sprite.

use std::io;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt as _, StreamExt as _};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio_tungstenite::tungstenite::{Bytes, Message};
use tokio_util::sync::CancellationToken;
use tracon_sandbox::carrier::BoxedIo;
use tracon_sandbox::node::Opener;

use super::api::Api;

/// The socket the supervisor listens on in a sprite the node connects in
/// to.
pub const SOCKET: &str = "/run/tracon/sb.sock";

/// The frame types of the exec WebSocket (`api` module).
const STDIN: u8 = 0;
const STDOUT: u8 = 1;
const STDERR: u8 = 2;
const EXIT: u8 = 3;
const STDIN_EOF: u8 = 4;

/// The most stdin carried in one message.
const CHUNK: usize = 64 * 1024;
/// How long an open may take to reach the session: about a second as
/// measured, much longer only when the API is struggling.
const OPEN_WITHIN: Duration = Duration::from_secs(20);
/// How long the relay has to exit once the node's side has ended, before
/// its session is killed.
const EXIT_WITHIN: Duration = Duration::from_secs(5);

/// One exec session the opener started.
struct Session {
    id: String,
    /// Ends the session's pump now: the connection is over.
    cut: CancellationToken,
    /// It exited or was killed: nothing more to end.
    over: AtomicBool,
}

/// What the driver and the opener share about one sprite.
#[derive(Default)]
pub struct Gate {
    /// The driver suspended the sprite: nothing is opened, and nothing is
    /// sent to it, until it says the sprite is back.
    suspended: AtomicBool,
    /// The sprite is being removed: nothing is opened again.
    closed: AtomicBool,
    current: Mutex<Option<Arc<Session>>>,
    opens: AtomicU64,
    kills: AtomicU64,
}

impl Gate {
    pub fn is_suspended(&self) -> bool {
        self.suspended.load(Ordering::SeqCst)
    }

    /// How many sessions were started, and how many killed.
    pub fn counts(&self) -> (u64, u64) {
        (
            self.opens.load(Ordering::SeqCst),
            self.kills.load(Ordering::SeqCst),
        )
    }
}

/// Opens sandbox connections to one sprite. Cheap to clone; clones share
/// their gate.
#[derive(Clone)]
pub struct SpritesOpener {
    api: Api,
    sprite: String,
    argv: Vec<String>,
    gate: Arc<Gate>,
}

impl SpritesOpener {
    /// Connections to the supervisor of `sprite` listening at [`SOCKET`],
    /// through its `supervisor` binary's `relay`.
    pub fn new(api: Api, sprite: &str, supervisor: &str) -> Self {
        SpritesOpener {
            api,
            sprite: sprite.to_string(),
            argv: vec![supervisor.into(), "relay".into(), SOCKET.into()],
            gate: Arc::default(),
        }
    }

    pub fn gate(&self) -> &Arc<Gate> {
        &self.gate
    }

    /// The exec session carrying the connection now, if one does.
    pub fn session(&self) -> Option<String> {
        self.gate
            .current
            .lock()
            .unwrap()
            .as_ref()
            .map(|s| s.id.clone())
    }

    /// The sprite is about to be suspended: refuse every open from now
    /// on, and end the session carrying the connection while the sprite
    /// still runs, so nothing is left to end once it is away.
    pub async fn suspend(&self) {
        self.gate.suspended.store(true, Ordering::SeqCst);
        let current = self.gate.current.lock().unwrap().clone();
        if let Some(session) = current {
            session.cut.cancel();
            end(&self.api, &self.sprite, &session, &self.gate, true).await;
        }
    }

    /// The sprite runs again: opens may go ahead.
    pub fn resume(&self) {
        self.gate.suspended.store(false, Ordering::SeqCst);
    }

    /// The sprite is going: nothing more is opened, and the session that
    /// carries the connection is ended.
    pub async fn close(&self) {
        self.gate.closed.store(true, Ordering::SeqCst);
        let current = self.gate.current.lock().unwrap().take();
        if let Some(session) = current {
            session.cut.cancel();
            end(&self.api, &self.sprite, &session, &self.gate, true).await;
        }
    }
}

/// Kill `session` unless it is over. Not while the sprite is put away
/// unless `now` (the caller knows it still runs): an API call to a
/// suspended sprite may start it again, and suspending it ended what ran in
/// it.
async fn end(api: &Api, sprite: &str, session: &Session, gate: &Gate, now: bool) {
    if !now && gate.is_suspended() {
        return;
    }
    if session.over.swap(true, Ordering::SeqCst) {
        return;
    }
    gate.kills.fetch_add(1, Ordering::SeqCst);
    if let Err(error) = api.kill_exec(sprite, &session.id).await {
        tracing::debug!(%sprite, session = %session.id, %error, "could not end a sprite's exec session");
    }
}

#[async_trait::async_trait]
impl Opener for SpritesOpener {
    async fn open(&self) -> io::Result<BoxedIo> {
        if self.gate.closed.load(Ordering::SeqCst) {
            return Err(io::Error::other(format!(
                "sprite {} is being removed",
                self.sprite
            )));
        }
        if self.gate.is_suspended() {
            return Err(io::Error::other(format!(
                "sprite {} is put away; nothing is opened until it is brought back",
                self.sprite
            )));
        }
        let opened = self
            .api
            .exec_socket(&self.sprite, &self.argv, OPEN_WITHIN)
            .await
            .map_err(|e| io::Error::new(io::ErrorKind::ConnectionRefused, e.to_string()))?;
        self.gate.opens.fetch_add(1, Ordering::SeqCst);
        let session = Arc::new(Session {
            id: opened.session,
            cut: CancellationToken::new(),
            over: AtomicBool::new(false),
        });
        // Put away or removed while it opened: it is not used.
        if self.gate.is_suspended() || self.gate.closed.load(Ordering::SeqCst) {
            session.cut.cancel();
            let (api, sprite, gate) = (self.api.clone(), self.sprite.clone(), self.gate.clone());
            tokio::spawn(async move { end(&api, &sprite, &session, &gate, true).await });
            return Err(io::Error::other(format!(
                "sprite {} was put away as it was opened",
                self.sprite
            )));
        }
        *self.gate.current.lock().unwrap() = Some(session.clone());
        let (ours, theirs) = tokio::io::duplex(1 << 20);
        tokio::spawn(pump(
            opened.socket,
            theirs,
            session,
            self.api.clone(),
            self.sprite.clone(),
            self.gate.clone(),
        ));
        Ok(Box::new(ours))
    }

    /// An open is about a second: tried again soon, and not much later
    /// than a few seconds while the sprite is not answering.
    fn pacing(&self) -> (Duration, Duration) {
        (Duration::from_millis(500), Duration::from_secs(4))
    }

    fn label(&self) -> String {
        format!("sprite {} (exec)", self.sprite)
    }

    /// What `open` returns is the relay already running; the handshake
    /// over it took about a second as measured.
    fn handshake_within(&self) -> Option<Duration> {
        Some(Duration::from_secs(15))
    }

    /// The connection it opened is over: its session is ended at once
    /// rather than after the relay's grace.
    fn ended(&self) {
        if let Some(session) = self.gate.current.lock().unwrap().clone() {
            session.cut.cancel();
        }
    }
}

/// Carry bytes between the node's end of the duplex and the exec's frames
/// until either side ends, then end the session unless the relay exited.
async fn pump(
    socket: tokio_tungstenite::WebSocketStream<BoxedIo>,
    theirs: tokio::io::DuplexStream,
    session: Arc<Session>,
    api: Api,
    sprite: String,
    gate: Arc<Gate>,
) {
    let (mut sink, mut stream) = socket.split();
    let (mut from_node, mut to_node) = tokio::io::split(theirs);
    let node_ended = CancellationToken::new();
    let exited = {
        let up = {
            let node_ended = node_ended.clone();
            async move {
                let mut buf = vec![0u8; CHUNK + 1];
                loop {
                    match from_node.read(&mut buf[1..]).await {
                        Ok(0) | Err(_) => {
                            let _ = sink
                                .send(Message::Binary(Bytes::from_static(&[STDIN_EOF])))
                                .await;
                            node_ended.cancel();
                            break;
                        }
                        Ok(n) => {
                            buf[0] = STDIN;
                            if sink
                                .send(Message::Binary(Bytes::copy_from_slice(&buf[..n + 1])))
                                .await
                                .is_err()
                            {
                                node_ended.cancel();
                                break;
                            }
                        }
                    }
                }
                // The sink stays, so the socket's pongs still go out while the
                // relay finishes.
                std::future::pending::<()>().await
            }
        };
        let down = async {
            loop {
                match stream.next().await {
                    Some(Ok(Message::Binary(frame))) if !frame.is_empty() => match frame[0] {
                        STDOUT => {
                            if to_node.write_all(&frame[1..]).await.is_err() {
                                return false;
                            }
                        }
                        STDERR => {
                            tracing::debug!(%sprite, line = %String::from_utf8_lossy(&frame[1..]).trim_end(), "sprite relay");
                        }
                        EXIT => return true,
                        _ => {}
                    },
                    Some(Ok(Message::Text(text))) => {
                        let message: serde_json::Value =
                            serde_json::from_str(text.as_str()).unwrap_or_default();
                        match message["type"].as_str() {
                            Some("exit") => return true,
                            Some("error") => {
                                tracing::debug!(%sprite, error = %message["error"], "sprite exec session failed");
                                return false;
                            }
                            _ => {}
                        }
                    }
                    Some(Ok(Message::Close(_))) | Some(Err(_)) | None => return false,
                    Some(Ok(_)) => {}
                }
            }
        };
        tokio::pin!(up, down);
        let exited = tokio::select! {
            exited = &mut down => exited,
            _ = session.cut.cancelled() => false,
            _ = async {
                node_ended.cancelled().await;
                tokio::time::sleep(EXIT_WITHIN).await;
            } => false,
            _ = &mut up => unreachable!("never ends"),
        };
        exited
    };
    let _ = to_node.shutdown().await;
    if exited {
        session.over.store(true, Ordering::SeqCst);
    } else {
        end(&api, &sprite, &session, &gate, false).await;
    }
    let mut current = gate.current.lock().unwrap();
    if current.as_ref().is_some_and(|c| Arc::ptr_eq(c, &session)) {
        *current = None;
    }
}
