//! A run outliving its connection: the real binary, cut off from its node
//! and taken back, with what its processes did meanwhile neither lost nor
//! repeated.

mod support;

use std::time::Duration;

use sha2::{Digest as _, Sha256};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tracon_sandbox::carrier::BoxedIo;
use tracon_sandbox::carrier::Listener;
use tracon_sandbox::node::{
    Accepted, Opener, SandboxConn, SandboxError, SandboxServer, ServerOptions,
};
use tracon_sandbox::protocol::{ListenAddr, SpawnSpec, OUTPUT_AHEAD};

use support::{start, start_with, Carrier};

fn sh(script: &str) -> SpawnSpec {
    let mut spec = SpawnSpec::new(["sh", "-c", script]);
    spec.stdin = false;
    spec.stderr = false;
    spec
}

/// The sandbox's next connection on `listener`, which must be it coming
/// back.
async fn taken_back(server: &SandboxServer, listener: &Listener) -> SandboxConn {
    let io = tokio::time::timeout(Duration::from_secs(10), listener.accept())
        .await
        .expect("the sandbox redialled in time")
        .unwrap();
    match server.accept_any(io).await.unwrap() {
        Accepted::Resumed(conn) => conn,
        Accepted::New(_) => panic!("a redial is not a new run"),
    }
}

#[tokio::test]
async fn output_written_while_away_arrives_once_and_in_order() {
    let sandbox = start().await;
    let process = sandbox
        .conn
        .spawn(sh(
            "i=0; while [ $i -lt 300 ]; do echo line $i; i=$((i+1)); sleep 0.005; done",
        ))
        .await
        .unwrap();
    let mut stdout = process.stdout().await.unwrap();
    let reader = tokio::spawn(async move {
        let mut all = Vec::new();
        stdout.read_to_end(&mut all).await.map(|_| all)
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    sandbox.conn.sever();
    assert!(!sandbox.conn.is_connected());
    assert!(!sandbox.conn.is_closed());
    // The process keeps writing while nobody is there to read.
    tokio::time::sleep(Duration::from_millis(700)).await;
    let back = taken_back(&sandbox.node.server, &sandbox.node.listener).await;
    assert_eq!(back.run(), "run");
    assert_eq!(sandbox.conn.connections(), 2);
    let all = reader.await.unwrap().unwrap();
    let expected: String = (0..300).map(|i| format!("line {i}\n")).collect();
    assert_eq!(String::from_utf8(all).unwrap(), expected);
    assert!(process.wait().await.unwrap().success());
    assert!(sandbox.finish().await.success());
}

#[tokio::test]
async fn stdin_carries_on_over_a_new_connection_without_repeats() {
    // Podman's carrier: the node's socket, which it keeps accepting on.
    let support::Sandbox {
        node,
        conn,
        mut child,
    } = start_with(Carrier::Unix, ServerOptions::default(), |_| {}).await;
    let support::Node {
        server,
        listener,
        dir: _dir,
        ..
    } = node;
    let _back = server.keep_accepting(listener, &conn).unwrap();
    let mut spec = SpawnSpec::new(["cat"]);
    spec.stderr = false;
    let process = conn.spawn(spec).await.unwrap();
    let mut stdin = process.stdin().await.unwrap();
    let mut stdout = process.stdout().await.unwrap();
    let data: Vec<u8> = (0..6 * 1024 * 1024u32)
        .map(|i| (i * 13 % 251) as u8)
        .collect();
    let expected = Sha256::digest(&data);
    let (half, go) = (
        tokio::sync::oneshot::channel(),
        tokio::sync::oneshot::channel(),
    );
    let (half_tx, half_rx) = half;
    let (go_tx, go_rx) = go;
    let writer = tokio::spawn(async move {
        let (first, second) = data.split_at(data.len() / 2);
        stdin.write_all(first).await.unwrap();
        half_tx.send(()).unwrap();
        go_rx.await.unwrap();
        stdin.write_all(second).await.unwrap();
        stdin.shutdown().await.unwrap();
    });
    let reader = tokio::spawn(async move {
        let mut echoed = Vec::new();
        stdout.read_to_end(&mut echoed).await.map(|_| echoed)
    });
    half_rx.await.unwrap();
    conn.sever();
    go_tx.send(()).unwrap();
    writer.await.unwrap();
    let echoed = reader.await.unwrap().unwrap();
    assert_eq!(echoed.len(), 6 * 1024 * 1024);
    assert_eq!(Sha256::digest(&echoed), expected);
    assert!(process.wait().await.unwrap().success());
    assert_eq!(conn.connections(), 2);
    conn.shutdown().await.unwrap();
    assert!(child.wait().await.unwrap().success());
}

#[tokio::test]
async fn a_process_blocks_rather_than_lose_output_while_the_node_is_away() {
    let sandbox = start().await;
    let dir = support::scratch();
    let marker = dir.path().join("done");
    const TOTAL: usize = 16 * 1024 * 1024;
    const { assert!(TOTAL > 2 * OUTPUT_AHEAD) };
    let process = sandbox
        .conn
        .spawn(sh(&format!(
            "head -c {TOTAL} /dev/zero; touch {}",
            marker.display()
        )))
        .await
        .unwrap();
    let mut stdout = process.stdout().await.unwrap();
    let mut first = vec![0u8; 1024 * 1024];
    stdout.read_exact(&mut first).await.unwrap();
    sandbox.conn.sever();
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(
        !marker.exists(),
        "the process ran on past what the sandbox may hold"
    );
    let _back = taken_back(&sandbox.node.server, &sandbox.node.listener).await;
    let mut rest = Vec::new();
    stdout.read_to_end(&mut rest).await.unwrap();
    assert_eq!(first.len() + rest.len(), TOTAL);
    assert!(rest.iter().all(|b| *b == 0));
    assert!(process.wait().await.unwrap().success());
    assert!(marker.exists());
    assert!(sandbox.finish().await.success());
}

#[tokio::test]
async fn an_exit_while_the_node_is_away_is_told_when_it_is_back() {
    let sandbox = start().await;
    let process = sandbox
        .conn
        .spawn(sh("sleep 0.3; echo finished; exit 7"))
        .await
        .unwrap();
    let mut stdout = process.stdout().await.unwrap();
    sandbox.conn.sever();
    tokio::time::sleep(Duration::from_millis(800)).await;
    let waiting = {
        let conn = sandbox.conn.clone();
        tokio::spawn(async move {
            // Asked while away: it waits for the sandbox to come back.
            let _ = conn.services().status().await;
        })
    };
    let _back = taken_back(&sandbox.node.server, &sandbox.node.listener).await;
    waiting.await.unwrap();
    let mut out = String::new();
    stdout.read_to_string(&mut out).await.unwrap();
    assert_eq!(out, "finished\n");
    let status = process.wait().await.unwrap();
    assert_eq!(status.code, Some(7));
    // Asked again, the sandbox still knows.
    assert_eq!(process.wait().await.unwrap().code, Some(7));
    assert!(sandbox.finish().await.success());
}

#[tokio::test]
async fn a_tunnel_listens_through_a_dropped_connection() {
    let sandbox = start().await;
    let echo = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let echo_addr = echo.local_addr().unwrap().to_string();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = echo.accept().await {
            tokio::spawn(async move {
                let (mut read, mut write) = stream.split();
                let _ = tokio::io::copy(&mut read, &mut write).await;
            });
        }
    });
    let tunnel = sandbox
        .conn
        .open_tunnel(
            "echo",
            ListenAddr::Tcp("127.0.0.1:0".into()),
            tracon_sandbox::node::Endpoint::Tcp(echo_addr),
        )
        .await
        .unwrap();
    let ListenAddr::Tcp(bound) = tunnel.bound().clone() else {
        panic!("a tcp tunnel")
    };
    sandbox.conn.sever();
    let _back = taken_back(&sandbox.node.server, &sandbox.node.listener).await;
    let mut client = tokio::net::TcpStream::connect(&bound).await.unwrap();
    client.write_all(b"still there").await.unwrap();
    let mut got = [0u8; 11];
    tokio::time::timeout(Duration::from_secs(10), client.read_exact(&mut got))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&got, b"still there");
    drop(tunnel);
    assert!(sandbox.finish().await.success());
}

#[tokio::test]
async fn a_listening_sandbox_listens_again_and_the_node_connects_in_again() {
    let node = support::Node::new(Carrier::Tcp, ServerOptions::default()).await;
    let token = node.server.tokens().issue("run");
    let socket = node.dir.path().join("sb.sock");
    let mut command = node.command(node.identity.pin(), &token);
    command
        .env_remove("TRACON_SANDBOX_ADDR")
        .env("TRACON_SANDBOX_LISTEN", &socket);
    let mut child = command.spawn().unwrap();
    let conn = node
        .server
        .connect_to(&socket, Duration::from_secs(10))
        .await
        .unwrap();
    let _again = node.server.keep_connecting(socket.clone(), &conn).unwrap();
    let process = conn.spawn(sh("sleep 0.5; echo after")).await.unwrap();
    let mut stdout = process.stdout().await.unwrap();
    conn.sever();
    let mut out = String::new();
    tokio::time::timeout(Duration::from_secs(15), stdout.read_to_string(&mut out))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(out, "after\n");
    assert_eq!(conn.connections(), 2);
    assert!(
        socket.exists(),
        "it listens on for the node's next connection"
    );
    conn.shutdown().await.unwrap();
    assert!(child.wait().await.unwrap().success());
}

#[tokio::test]
async fn a_node_with_another_certificate_is_refused_and_the_sandbox_ends() {
    let sandbox = start().await;
    let support::Sandbox {
        node,
        conn,
        mut child,
    } = sandbox;
    conn.sever();
    // What a node whose identity was rotated looks like to a sandbox: the
    // same address, another certificate. It fails closed at once rather
    // than wait out its window.
    let rotated = tracon_sandbox::tls::NodeIdentity::generate().unwrap();
    let impostor = SandboxServer::new(&rotated, ServerOptions::default()).unwrap();
    let io = node.listener.accept().await.unwrap();
    assert!(matches!(
        impostor.accept_any(io).await,
        Err(SandboxError::Tls(_))
    ));
    let status = tokio::time::timeout(Duration::from_secs(10), child.wait())
        .await
        .expect("the sandbox gave up at once")
        .unwrap();
    assert_eq!(status.code(), Some(3));
    drop(conn);
}

#[tokio::test]
async fn a_secret_is_good_only_on_its_own_runs_carrier() {
    let sandbox = start().await;
    sandbox.conn.sever();
    let io = sandbox.node.listener.accept().await.unwrap();
    assert!(matches!(
        sandbox.node.server.accept_for(io, "another-run").await,
        Err(SandboxError::BadToken)
    ));
    // Refused there, the sandbox gives up: a carrier bound to a run is only
    // ever reached by that run's sandbox, so this is not a case to wait out.
    let support::Sandbox { mut child, .. } = sandbox;
    let status = tokio::time::timeout(Duration::from_secs(10), child.wait())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(status.code(), Some(3));
}

#[tokio::test]
async fn a_run_the_node_ends_while_away_stops_waiting_at_once() {
    let sandbox = start().await;
    let process = sandbox.conn.spawn(sh("sleep 30")).await.unwrap();
    sandbox.conn.sever();
    let waiting = {
        let conn = sandbox.conn.clone();
        tokio::spawn(async move { conn.services().status().await })
    };
    // Its sandbox is known to be gone: nothing waits out the window.
    sandbox.node.server.end_run("run");
    assert!(sandbox.conn.is_closed());
    let asked = tokio::time::timeout(Duration::from_secs(2), waiting)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(asked, Err(SandboxError::Lost)), "{asked:?}");
    assert!(matches!(process.wait().await, Err(SandboxError::Lost)));
    // And its secret went with it.
    let io = sandbox.node.listener.accept().await.unwrap();
    assert!(matches!(
        sandbox.node.server.accept_any(io).await,
        Err(SandboxError::BadToken)
    ));
    let support::Sandbox { mut child, .. } = sandbox;
    assert_eq!(child.wait().await.unwrap().code(), Some(3));
}

/// A sandbox the node asks to shut down once its command has exited closes
/// its connection as it exits: that is the end of the run, with nothing left
/// waiting for a redial, while a connection cut mid-command still waits.
#[tokio::test]
async fn a_sandbox_that_shuts_down_ends_its_run_rather_than_being_awaited() {
    let sandbox = start().await;
    assert!(sandbox.conn.is_resumable());
    let process = sandbox.conn.spawn(sh("true")).await.unwrap();
    assert!(process.wait().await.unwrap().success());
    let conn = sandbox.conn.clone();
    assert!(sandbox.finish().await.success());
    tokio::time::timeout(Duration::from_secs(5), conn.closed())
        .await
        .expect("the run ended with its sandbox, not at the end of the resume window");
    assert!(!conn.is_connected());
    assert_eq!(conn.connections(), 1);

    // Cut while its command runs, the run waits for the sandbox.
    let sandbox = start().await;
    let process = sandbox.conn.spawn(sh("sleep 1")).await.unwrap();
    sandbox.conn.sever();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!sandbox.conn.is_connected());
    assert!(!sandbox.conn.is_closed());
    let _back = taken_back(&sandbox.node.server, &sandbox.node.listener).await;
    assert!(process.wait().await.unwrap().success());
    assert_eq!(sandbox.conn.connections(), 2);
    assert!(sandbox.finish().await.success());
}

/// A tree being sent when the connection drops is sent again, whole, once
/// the sandbox is back, rather than failing as an "inactive stream".
#[tokio::test]
async fn a_tree_cut_off_mid_send_is_sent_again_when_the_sandbox_is_back() {
    let sandbox = start().await;
    let work = support::scratch();
    let source = work.path().join("source");
    std::fs::create_dir_all(&source).unwrap();
    for i in 0..64 {
        std::fs::write(source.join(format!("f{i}")), vec![i as u8; 1024 * 1024]).unwrap();
    }
    let inside = work.path().join("inside");
    let importing = {
        let conn = sandbox.conn.clone();
        let (source, inside) = (source.clone(), inside.clone());
        tokio::spawn(async move {
            conn.import_dir(&source, &inside, tracon_sandbox::protocol::Exclusions::None)
                .await
        })
    };
    tokio::time::sleep(Duration::from_millis(20)).await;
    sandbox.conn.sever();
    let _back = taken_back(&sandbox.node.server, &sandbox.node.listener).await;
    let summary = tokio::time::timeout(Duration::from_secs(30), importing)
        .await
        .expect("the send finished")
        .unwrap()
        .unwrap();
    assert_eq!(summary.files, 64);
    for i in 0..64 {
        assert_eq!(
            std::fs::read(inside.join(format!("f{i}"))).unwrap(),
            vec![i as u8; 1024 * 1024]
        );
    }
    assert_eq!(sandbox.conn.connections(), 2);
    assert!(sandbox.finish().await.success());
}

#[tokio::test]
async fn a_held_run_waits_past_its_window_for_a_sandbox_frozen_on_purpose() {
    let window = Duration::from_millis(300);
    let sandbox = start_with(
        Carrier::Tcp,
        ServerOptions {
            resume_within: window,
            ..ServerOptions::default()
        },
        |_| {},
    )
    .await;
    let process = sandbox
        .conn
        .spawn(sh("sleep 2; echo still here"))
        .await
        .unwrap();
    sandbox.conn.hold(true);
    sandbox.conn.sever();
    // Past the node's window, inside the sandbox's own (twice as long).
    tokio::time::sleep(window + Duration::from_millis(150)).await;
    assert!(!sandbox.conn.is_closed(), "a held run is not lost");
    let back = taken_back(&sandbox.node.server, &sandbox.node.listener).await;
    assert_eq!(back.run(), "run");
    sandbox.conn.hold(false);
    let output = process.output().await.unwrap();
    assert_eq!(output.stdout, b"still here\n");
    assert!(sandbox.finish().await.success());
}

/// A listening sandbox under `node`, started with a token for "run".
fn listening(node: &support::Node, socket: &std::path::Path) -> tokio::process::Child {
    let token = node.server.tokens().issue("run");
    let mut command = node.command(node.identity.pin(), &token);
    command
        .env_remove("TRACON_SANDBOX_ADDR")
        .env("TRACON_SANDBOX_LISTEN", socket);
    command.spawn().unwrap()
}

/// What another process in the sandbox can do: connect to its socket and
/// answer as a TLS server with a certificate of its own.
async fn stranger(socket: &std::path::Path) {
    let identity = tracon_sandbox::tls::NodeIdentity::generate().unwrap();
    let impostor = SandboxServer::new(&identity, ServerOptions::default()).unwrap();
    let io = loop {
        match tokio::net::UnixStream::connect(socket).await {
            Ok(io) => break io,
            Err(_) => tokio::time::sleep(Duration::from_millis(10)).await,
        }
    };
    let refused = impostor.accept_any(io).await;
    assert!(
        matches!(refused, Err(SandboxError::Tls(_))),
        "{:?}",
        refused.err()
    );
}

/// Connects to a unix socket and keeps a second handle on each connection,
/// as a remote session left running keeps its end open after the node's
/// side has gone: the sandbox sees nothing close.
struct Lingering {
    socket: std::path::PathBuf,
    kept: std::sync::Mutex<Vec<std::os::unix::net::UnixStream>>,
    ended: std::sync::atomic::AtomicUsize,
}

#[async_trait::async_trait]
impl Opener for Lingering {
    async fn open(&self) -> std::io::Result<BoxedIo> {
        let stream = std::os::unix::net::UnixStream::connect(&self.socket)?;
        self.kept.lock().unwrap().push(stream.try_clone()?);
        stream.set_nonblocking(true)?;
        Ok(Box::new(tokio::net::UnixStream::from_std(stream)?))
    }

    fn label(&self) -> String {
        "lingering".into()
    }

    fn ended(&self) {
        self.ended.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// The node's side of a connection dropping while the sandbox's side stays
/// open (a relay left running): the node connects in again and the sandbox
/// takes that connection at once, rather than when its keepalive gives up
/// on the old one, which it drops. A peer that holds a connection open and
/// says nothing, or one that is not the node, takes over nothing.
#[tokio::test]
async fn a_listening_sandbox_takes_the_nodes_next_connection_at_once() {
    let node = support::Node::new(Carrier::Tcp, ServerOptions::default()).await;
    let socket = node.dir.path().join("sb.sock");
    let mut child = listening(&node, &socket);
    let opener = std::sync::Arc::new(Lingering {
        socket: socket.clone(),
        kept: Default::default(),
        ended: Default::default(),
    });
    let conn = node
        .server
        .connect_with(opener.clone(), Duration::from_secs(10))
        .await
        .unwrap();
    let _again = node
        .server
        .keep_connecting_with(opener.clone(), &conn)
        .unwrap();
    let process = conn.spawn(sh("sleep 1; echo after")).await.unwrap();
    let mut stdout = process.stdout().await.unwrap();
    // Says nothing, and is never closed while the test runs.
    let _idle = tokio::net::UnixStream::connect(&socket).await.unwrap();

    let cut = std::time::Instant::now();
    conn.sever();
    tokio::time::timeout(Duration::from_secs(5), async {
        while !(conn.is_connected() && conn.connections() == 2) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the sandbox took the node's new connection at once");
    let took = cut.elapsed();
    assert_eq!(
        opener.ended.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "the opener was told its connection ended"
    );
    let mut out = String::new();
    tokio::time::timeout(Duration::from_secs(15), stdout.read_to_string(&mut out))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(out, "after\n");

    // The sandbox dropped the connection it had before.
    let old = opener.kept.lock().unwrap().remove(0);
    old.set_nonblocking(true).unwrap();
    let mut old = tokio::net::UnixStream::from_std(old).unwrap();
    let mut rest = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), old.read_to_end(&mut rest))
        .await
        .expect("the old connection was closed")
        .unwrap();

    // Not the node: refused, and the node's connection carries on.
    stranger(&socket).await;
    let output = conn
        .spawn(sh("echo still"))
        .await
        .unwrap()
        .output()
        .await
        .unwrap();
    assert_eq!(output.stdout, b"still\n");
    assert_eq!(conn.connections(), 2);
    assert!(took < Duration::from_secs(5), "{took:?}");
    conn.shutdown().await.unwrap();
    assert!(child.wait().await.unwrap().success());
}

/// Another process in the sandbox (the agent's own commands run as the
/// supervisor's user) connecting to its socket with a certificate of its
/// own is not the node: neither before the node first connects nor while it
/// is away does that end the run, and the node connects in afterwards.
/// (A dialling sandbox that reaches another certificate still gives up:
/// `a_node_with_another_certificate_is_refused_and_the_sandbox_ends`.)
#[tokio::test]
async fn a_stranger_on_a_listening_sandboxs_socket_does_not_end_its_run() {
    let node = support::Node::new(Carrier::Tcp, ServerOptions::default()).await;
    let socket = node.dir.path().join("sb.sock");
    let mut child = listening(&node, &socket);

    stranger(&socket).await;
    assert!(child.try_wait().unwrap().is_none(), "the sandbox gave up");
    let conn = node
        .server
        .connect_to(&socket, Duration::from_secs(10))
        .await
        .unwrap();
    let process = conn.spawn(sh("sleep 1; echo after")).await.unwrap();
    let mut stdout = process.stdout().await.unwrap();

    conn.sever();
    stranger(&socket).await;
    stranger(&socket).await;
    assert!(child.try_wait().unwrap().is_none(), "the sandbox gave up");
    let back = node
        .server
        .connect_to(&socket, Duration::from_secs(10))
        .await
        .unwrap();
    assert_eq!(back.run(), "run");
    let mut out = String::new();
    tokio::time::timeout(Duration::from_secs(15), stdout.read_to_string(&mut out))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(out, "after\n");
    assert_eq!(conn.connections(), 2);
    conn.shutdown().await.unwrap();
    assert!(child.wait().await.unwrap().success());
}

/// Every file under `root`, by its path relative to it, with its bytes.
fn tree(root: &std::path::Path) -> std::collections::BTreeMap<std::path::PathBuf, Vec<u8>> {
    fn walk(
        root: &std::path::Path,
        dir: &std::path::Path,
        into: &mut std::collections::BTreeMap<std::path::PathBuf, Vec<u8>>,
    ) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(root, &path, into);
            } else {
                let bytes = std::fs::read(&path).unwrap();
                into.insert(path.strip_prefix(root).unwrap().to_path_buf(), bytes);
            }
        }
    }
    let mut files = Default::default();
    walk(root, root, &mut files);
    files
}

/// A tree being exported when the connection drops is asked for again once
/// the sandbox is back and arrives whole; nothing of the cut-off attempt is
/// left beside it.
#[tokio::test]
async fn an_export_cut_off_mid_stream_is_asked_for_again_and_arrives_whole() {
    let sandbox = start().await;
    let work = support::scratch();
    let inside = work.path().join("inside");
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    for d in 0..4 {
        let dir = inside.join(format!("d{d}"));
        std::fs::create_dir_all(&dir).unwrap();
        for f in 0..24 {
            let bytes: Vec<u8> = (0..1024 * 1024)
                .map(|_| {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    seed as u8
                })
                .collect();
            std::fs::write(dir.join(format!("f{f}")), bytes).unwrap();
        }
    }
    let out = work.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    let dest = out.join("tree");
    let exporting = {
        let conn = sandbox.conn.clone();
        let (inside, dest) = (inside.clone(), dest.clone());
        tokio::spawn(async move {
            conn.export_tar(
                &inside,
                tracon_sandbox::protocol::Exclusions::None,
                &dest,
                tracon_sandbox::files::Limits::default(),
            )
            .await
        })
    };
    // Cut once the archive is arriving: the sandbox is stopped first, so
    // the export cannot finish before the cut.
    let staging = |out: &std::path::Path| {
        std::fs::read_dir(out)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| {
                p.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with(".sandbox-export-")
            })
            .collect::<Vec<_>>()
    };
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let arriving = staging(&out)
                .iter()
                .any(|s| std::fs::read_dir(s).is_ok_and(|mut d| d.next().is_some()));
            if arriving {
                break;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("the export began");
    let pid = sandbox.child.id().unwrap() as libc::pid_t;
    assert_eq!(unsafe { libc::kill(pid, libc::SIGSTOP) }, 0);
    sandbox.conn.sever();
    assert_eq!(unsafe { libc::kill(pid, libc::SIGCONT) }, 0);
    let _back = taken_back(&sandbox.node.server, &sandbox.node.listener).await;
    let summary = tokio::time::timeout(Duration::from_secs(60), exporting)
        .await
        .expect("the export finished")
        .unwrap()
        .unwrap();
    assert_eq!(summary.files, 96);
    assert!(
        tree(&dest) == tree(&inside),
        "the export differs from the tree"
    );
    assert!(staging(&out).is_empty(), "{:?}", staging(&out));
    assert_eq!(sandbox.conn.connections(), 2);
    assert!(sandbox.finish().await.success());
}
