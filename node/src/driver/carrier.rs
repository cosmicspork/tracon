//! A sandbox connection carried on the stdio of a command the node runs:
//! whatever reaches the sandbox's socket and relays it (`tracon-sandbox
//! relay <socket>` behind a remote shell, say).

use std::ffi::OsString;
use std::io;
use std::path::PathBuf;
use std::pin::Pin;
use std::process::Stdio;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use async_trait::async_trait;
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, ReadBuf};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tracon_sandbox::carrier::BoxedIo;
use tracon_sandbox::node::Opener;

use crate::mcp::provider_cli::Redactor;

/// Reads secrets for a child's environment: called on each open, so a
/// rotated secret is picked up by the next connection.
pub type Secrets = Arc<dyn Fn() -> io::Result<Vec<(OsString, OsString)>> + Send + Sync>;

/// Opens each connection as a new child of `program`. No `Debug`: the
/// secrets it reads must not be printed.
pub struct CommandOpener {
    program: PathBuf,
    args: Vec<OsString>,
    env: Vec<(OsString, OsString)>,
    secrets: Option<Secrets>,
    handshake_within: Duration,
}

impl CommandOpener {
    /// `env` holds plain values, logged as they are; a secret goes through
    /// [`Self::with_secrets`].
    pub fn new(program: PathBuf, args: Vec<OsString>, env: Vec<(OsString, OsString)>) -> Self {
        CommandOpener {
            program,
            args,
            env,
            secrets: None,
            handshake_within: Duration::from_secs(30),
        }
    }

    /// Environment variables read by `secrets` on every open, whose values
    /// are hidden in what the child writes to the log. An error fails that
    /// open.
    pub fn with_secrets(
        mut self,
        secrets: impl Fn() -> io::Result<Vec<(OsString, OsString)>> + Send + Sync + 'static,
    ) -> Self {
        self.secrets = Some(Arc::new(secrets));
        self
    }

    /// How long the command may take to reach the sandbox and finish the
    /// handshake (30 s unless set).
    pub fn with_handshake_within(mut self, within: Duration) -> Self {
        self.handshake_within = within;
        self
    }
}

#[async_trait]
impl Opener for CommandOpener {
    async fn open(&self) -> io::Result<BoxedIo> {
        let program = self.program.display().to_string();
        let secrets = match &self.secrets {
            Some(read) => {
                read().map_err(|e| io::Error::new(e.kind(), format!("{program}: {e}")))?
            }
            None => Vec::new(),
        };
        let mut child = Command::new(&self.program)
            .args(&self.args)
            .envs(self.env.iter().map(|(k, v)| (k, v)))
            .envs(secrets.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| io::Error::new(e.kind(), format!("{program}: {e}")))?;
        let hidden: Vec<String> = secrets
            .iter()
            .map(|(_, value)| value.to_string_lossy().into_owned())
            .collect();
        if let Some(stderr) = child.stderr.take() {
            tokio::spawn(async move {
                scrubbed_lines(stderr, &hidden, |line| {
                    tracing::debug!(%program, %line, "sandbox carrier");
                })
                .await;
            });
        }
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        Ok(Box::new(ChildIo {
            _child: child,
            stdin: Some(stdin),
            stdout,
        }))
    }

    fn pacing(&self) -> (Duration, Duration) {
        (Duration::from_secs(1), Duration::from_secs(10))
    }

    fn label(&self) -> String {
        self.program.display().to_string()
    }

    fn handshake_within(&self) -> Option<Duration> {
        Some(self.handshake_within)
    }
}

/// The longest line logged whole: a child that never ends one is logged in
/// pieces of this size.
const LONGEST_LINE: usize = 16 * 1024;

/// Each line `from` writes, with every secret in it, as written or in
/// base64, replaced: also one split over two reads or broken over lines,
/// since a command may echo its environment or a header it sent when it
/// fails.
async fn scrubbed_lines(
    mut from: impl AsyncRead + Unpin,
    secrets: &[String],
    mut line: impl FnMut(String),
) {
    let secrets: Vec<&str> = secrets.iter().map(String::as_str).collect();
    let mut redactor = Redactor::with_encodings(&secrets);
    let mut pending = Vec::new();
    let mut emit = |pending: &mut Vec<u8>, out: Vec<u8>, ended: bool| {
        pending.extend(out);
        while let Some(at) = pending.iter().position(|b| *b == b'\n') {
            let rest = pending.split_off(at + 1);
            pending.pop();
            line(String::from_utf8_lossy(pending).into_owned());
            *pending = rest;
        }
        if (ended && !pending.is_empty()) || pending.len() >= LONGEST_LINE {
            line(String::from_utf8_lossy(&std::mem::take(pending)).into_owned());
        }
    };
    let mut buf = vec![0u8; 8 * 1024];
    while let Ok(n @ 1..) = from.read(&mut buf).await {
        let out = redactor.feed(&buf[..n]);
        emit(&mut pending, out, false);
    }
    let out = redactor.finish();
    emit(&mut pending, out, true);
}

/// A child's stdout and stdin as one stream, which kills the child when
/// dropped.
struct ChildIo {
    _child: Child,
    /// `None` once shut down: closing it is the stream's half-close.
    stdin: Option<ChildStdin>,
    stdout: ChildStdout,
}

impl AsyncRead for ChildIo {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stdout).poll_read(cx, buf)
    }
}

impl AsyncWrite for ChildIo {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        match self.stdin.as_mut() {
            Some(stdin) => Pin::new(stdin).poll_write(cx, buf),
            None => Poll::Ready(Err(io::ErrorKind::BrokenPipe.into())),
        }
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.stdin.as_mut() {
            Some(stdin) => Pin::new(stdin).poll_flush(cx),
            None => Poll::Ready(Ok(())),
        }
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        if let Some(stdin) = self.stdin.as_mut() {
            std::task::ready!(Pin::new(stdin).poll_flush(cx))?;
        }
        self.stdin = None;
        Poll::Ready(Ok(()))
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use tracon_sandbox::node::{SandboxConn, SandboxServer, ServerOptions};
    use tracon_sandbox::protocol::SpawnSpec;
    use tracon_sandbox::tls::NodeIdentity;

    use super::*;
    use crate::mcp::provider_cli::REDACTED;

    /// The `tracon-sandbox` binary beside this test's own. A workspace
    /// build (CI's, `just check`) has put it there; another package's
    /// binary is not built for this one's tests alone, so it is built here
    /// then, once, into the same target directory and profile.
    fn sandbox_binary() -> PathBuf {
        static BUILT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
        BUILT
            .get_or_init(|| {
                // target/[<triple>/]<profile>/deps/<test>
                let exe = std::env::current_exe().unwrap();
                let profile_dir = exe.parent().and_then(Path::parent).unwrap();
                let built = profile_dir.join("tracon-sandbox");
                if built.is_file() {
                    return built;
                }
                let profile = match profile_dir.file_name().and_then(|n| n.to_str()) {
                    Some("debug") => "dev",
                    Some(name) => name,
                    None => panic!("no profile in {}", exe.display()),
                };
                let mut cargo = std::process::Command::new(env!("CARGO"));
                cargo.args([
                    "build",
                    "-p",
                    "tracon-sandbox",
                    "--bin",
                    "tracon-sandbox",
                    "--profile",
                    profile,
                ]);
                let mut target_dir = profile_dir.parent().unwrap();
                // A cross build's profile directory sits under its triple.
                if !target_dir.join("CACHEDIR.TAG").is_file() {
                    let triple = target_dir.file_name().unwrap().to_owned();
                    cargo.arg("--target").arg(triple);
                    target_dir = target_dir.parent().unwrap();
                }
                cargo.arg("--target-dir").arg(target_dir);
                let status = cargo
                    .current_dir(env!("CARGO_MANIFEST_DIR"))
                    .status()
                    .expect("run cargo to build tracon-sandbox");
                assert!(status.success(), "building tracon-sandbox failed");
                assert!(built.is_file(), "{} was not built", built.display());
                built
            })
            .clone()
    }

    struct Carried {
        dir: tempfile::TempDir,
        sandbox: Child,
        conn: SandboxConn,
        opener: Arc<CommandOpener>,
    }

    /// A sandbox listening on a socket, reached through `tracon-sandbox
    /// relay` run by a command, which writes its pid first.
    async fn carried() -> Carried {
        let bin = sandbox_binary();
        let identity = NodeIdentity::generate().unwrap();
        let server = SandboxServer::new(&identity, ServerOptions::default()).unwrap();
        let token = server.tokens().issue("run");
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("sb.sock");
        let sandbox = Command::new(&bin)
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("TRACON_SANDBOX_PIN", identity.pin().to_string())
            .env("TRACON_SANDBOX_TOKEN", &token)
            .env("TRACON_SANDBOX_LISTEN", &socket)
            .env("TRACON_SANDBOX_LOG", "warn")
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let opener = Arc::new(CommandOpener::new(
            "sh".into(),
            vec![
                "-c".into(),
                r#"echo $$ > "$PIDFILE"; exec "$BIN" relay "$SOCK""#.into(),
            ],
            vec![
                ("BIN".into(), OsString::from(&bin)),
                ("SOCK".into(), socket.into_os_string()),
                ("PIDFILE".into(), dir.path().join("pid").into_os_string()),
            ],
        ));
        let conn = server
            .connect_with(opener.clone(), Duration::from_secs(15))
            .await
            .unwrap();
        Carried {
            dir,
            sandbox,
            conn,
            opener,
        }
    }

    #[tokio::test]
    async fn a_command_opener_carries_a_sandbox() {
        let mut carried = carried().await;
        assert_eq!(carried.conn.run(), "run");
        let output = carried
            .conn
            .spawn(SpawnSpec::new(["sh", "-c", "echo over a command"]))
            .await
            .unwrap()
            .output()
            .await
            .unwrap();
        assert_eq!(output.stdout, b"over a command\n");
        carried.conn.shutdown().await.unwrap();
        let exited = tokio::time::timeout(Duration::from_secs(15), carried.sandbox.wait())
            .await
            .expect("the sandbox exited in time")
            .unwrap();
        assert!(exited.success());
    }

    #[tokio::test]
    async fn the_child_dies_with_its_connection() {
        let carried = carried().await;
        let pid: libc::pid_t = std::fs::read_to_string(carried.dir.path().join("pid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert_eq!(unsafe { libc::kill(pid, 0) }, 0, "the relay is running");
        // Stopped, the sandbox cannot close its end and let the relay exit
        // on its own: only killing it ends it.
        let sandbox = carried.sandbox.id().unwrap() as libc::pid_t;
        assert_eq!(unsafe { libc::kill(sandbox, libc::SIGSTOP) }, 0);
        drop(carried.conn);
        drop(carried.opener);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while unsafe { libc::kill(pid, 0) } == 0 {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the relay outlived its connection"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// A reader that hands out at most `chunk` bytes a read.
    fn chunked(bytes: &[u8], chunk: usize) -> impl AsyncRead + Unpin {
        struct Chunked(std::io::Cursor<Vec<u8>>, usize);
        impl AsyncRead for Chunked {
            fn poll_read(
                mut self: Pin<&mut Self>,
                cx: &mut Context<'_>,
                buf: &mut ReadBuf<'_>,
            ) -> Poll<io::Result<()>> {
                let room = buf.remaining().min(self.1);
                let mut part = buf.take(room);
                std::task::ready!(Pin::new(&mut self.0).poll_read(cx, &mut part))?;
                let filled = part.filled().len();
                buf.advance(filled);
                Poll::Ready(Ok(()))
            }
        }
        Chunked(std::io::Cursor::new(bytes.to_vec()), chunk)
    }

    async fn scrubbed(text: &str, secrets: &[&str], chunk: usize) -> Vec<String> {
        let secrets: Vec<String> = secrets.iter().map(|s| s.to_string()).collect();
        let mut lines = Vec::new();
        scrubbed_lines(chunked(text.as_bytes(), chunk), &secrets, |l| lines.push(l)).await;
        lines
    }

    #[tokio::test]
    async fn stderr_is_scrubbed_of_secret_values_only() {
        let lines = scrubbed(
            "token s3cret-value, plain /usr/bin\nlast",
            &["s3cret-value", ""],
            64,
        )
        .await;
        assert_eq!(
            lines,
            [
                format!("token {REDACTED}, plain /usr/bin"),
                "last".to_string()
            ]
        );
    }

    #[tokio::test]
    async fn a_secret_split_over_reads_or_lines_is_scrubbed() {
        let secret = "ghp_0123456789abcdefSECRET";
        let text = format!("a {secret} b\nwrapped ghp_0123456789\nabcdefSECRET end\n");
        // A byte a read, so every boundary falls inside the secret once.
        for chunk in [1, 3, 7, 4096] {
            let lines = scrubbed(&text, &[secret], chunk).await;
            let all = lines.join("\n");
            assert!(!all.contains("0123456789"), "chunk {chunk}: {all}");
            assert!(!all.contains("abcdef"), "chunk {chunk}: {all}");
            assert_eq!(
                lines,
                [format!("a {REDACTED} b"), format!("wrapped {REDACTED} end")],
                "chunk {chunk}"
            );
        }
    }

    #[tokio::test]
    async fn an_encoded_secret_is_scrubbed() {
        use base64::engine::general_purpose::{STANDARD, URL_SAFE, URL_SAFE_NO_PAD};
        use base64::Engine as _;
        // Bytes that differ between the two alphabets, and a length that pads.
        let secret = "tok>>>en??-1";
        // What is printed, and how many bytes come before the secret in what
        // was encoded: at each of the three places in a group it can start.
        let cases = [
            (STANDARD.encode(secret), 0usize),
            (URL_SAFE_NO_PAD.encode(secret), 0),
            (STANDARD.encode(format!("x:{secret}")), 2),
            (URL_SAFE.encode(format!("user:{secret}")), 5),
            (STANDARD.encode(format!("x-access:{secret}")), 9),
        ];
        for (encoded, before) in cases {
            // The characters that carry the secret's bits alone.
            let carried = &encoded[(8 * before).div_ceil(6)..8 * (before + secret.len()) / 6];
            let printed = format!("Authorization: Basic {encoded}\n");
            for chunk in [1, 5, 4096] {
                let lines = scrubbed(&printed, &[secret], chunk).await;
                let line = &lines[0];
                assert!(line.contains(REDACTED), "{encoded} by {chunk}: {line}");
                for window in carried.as_bytes().windows(4) {
                    let window = std::str::from_utf8(window).unwrap();
                    assert!(
                        !line.contains(window),
                        "{encoded} by {chunk}: {line} has {window}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_command_opener_paces_at_one_then_ten_seconds() {
        let opener = CommandOpener::new("true".into(), vec![], vec![]);
        assert_eq!(
            opener.pacing(),
            (Duration::from_secs(1), Duration::from_secs(10))
        );
        assert_eq!(opener.label(), "true");
        assert_eq!(opener.handshake_within(), Some(Duration::from_secs(30)));
        let opener = opener.with_handshake_within(Duration::from_secs(90));
        assert_eq!(opener.handshake_within(), Some(Duration::from_secs(90)));
    }

    #[tokio::test]
    async fn secrets_are_read_on_every_open() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("seen");
        let reads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let opener = CommandOpener::new(
            "sh".into(),
            vec!["-c".into(), r#"printf %s "$TOKEN" > "$OUT""#.into()],
            vec![("OUT".into(), out.clone().into_os_string())],
        )
        .with_secrets({
            let reads = reads.clone();
            move || {
                let n = reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Ok(vec![("TOKEN".into(), format!("token-{n}").into())])
            }
        });
        for n in 0..2 {
            let mut io = opener.open().await.unwrap();
            let mut rest = Vec::new();
            tokio::io::AsyncReadExt::read_to_end(&mut io, &mut rest)
                .await
                .unwrap();
            assert_eq!(std::fs::read_to_string(&out).unwrap(), format!("token-{n}"));
        }
        assert_eq!(reads.load(std::sync::atomic::Ordering::SeqCst), 2);

        let failing = CommandOpener::new("true".into(), vec![], vec![])
            .with_secrets(|| Err(io::Error::other("token file unreadable")));
        assert!(failing.open().await.is_err());
    }

    #[tokio::test]
    async fn a_spawn_failure_names_the_program() {
        let opener = CommandOpener::new("/nonexistent/carrier".into(), vec![], vec![]);
        let error = match opener.open().await {
            Err(error) => error,
            Ok(_) => panic!("a missing program spawned"),
        };
        assert!(
            error.to_string().starts_with("/nonexistent/carrier: "),
            "{error}"
        );
    }
}
