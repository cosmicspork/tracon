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
use tokio::io::{AsyncBufReadExt as _, AsyncRead, AsyncWrite, BufReader, ReadBuf};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tracon_sandbox::carrier::BoxedIo;
use tracon_sandbox::node::Opener;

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
                let mut lines = BufReader::new(stderr).split(b'\n');
                while let Ok(Some(line)) = lines.next_segment().await {
                    let line = redact(&String::from_utf8_lossy(&line), &hidden);
                    tracing::debug!(%program, %line, "sandbox carrier");
                }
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

/// `line` with every non-empty secret replaced by `***`: a command may echo
/// its environment when it fails.
fn redact(line: &str, secrets: &[String]) -> String {
    secrets
        .iter()
        .filter(|secret| !secret.is_empty())
        .fold(line.to_string(), |line, secret| {
            line.replace(secret.as_str(), "***")
        })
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

    /// The `tracon-sandbox` binary a workspace build put beside this test's
    /// own: another package's binary is not built for this one's tests.
    fn sandbox_binary() -> PathBuf {
        let exe = std::env::current_exe().unwrap();
        let built = exe
            .parent()
            .and_then(Path::parent)
            .unwrap()
            .join("tracon-sandbox");
        assert!(
            built.is_file(),
            "{} is missing: build it with `cargo build -p tracon-sandbox`",
            built.display()
        );
        built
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

    #[test]
    fn redact_hides_secret_values_only() {
        let secrets = vec!["s3cret".to_string(), String::new()];
        assert_eq!(
            redact("token s3cret, plain /usr/bin, again s3cret", &secrets),
            "token ***, plain /usr/bin, again ***"
        );
        assert_eq!(redact("nothing here", &secrets), "nothing here");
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
