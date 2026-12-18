//! A sandbox connection carried on the stdio of a command the node runs:
//! whatever reaches the sandbox's socket and relays it (`tracon-sandbox
//! relay <socket>` behind a remote shell, say).

use std::ffi::OsString;
use std::io;
use std::path::PathBuf;
use std::pin::Pin;
use std::process::Stdio;
use std::task::{Context, Poll};
use std::time::Duration;

use async_trait::async_trait;
use tokio::io::{AsyncBufReadExt as _, AsyncRead, AsyncWrite, BufReader, ReadBuf};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tracon_sandbox::carrier::BoxedIo;
use tracon_sandbox::node::Opener;

/// Opens each connection as a new child of `program`. No `Debug`: `env`
/// may carry a secret.
pub struct CommandOpener {
    program: PathBuf,
    args: Vec<OsString>,
    env: Vec<(OsString, OsString)>,
}

impl CommandOpener {
    pub fn new(program: PathBuf, args: Vec<OsString>, env: Vec<(OsString, OsString)>) -> Self {
        CommandOpener { program, args, env }
    }
}

#[async_trait]
impl Opener for CommandOpener {
    async fn open(&self) -> io::Result<BoxedIo> {
        let mut child = Command::new(&self.program)
            .args(&self.args)
            .envs(self.env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let program = self.program.display().to_string();
        // A command may echo its environment when it fails.
        let hidden: Vec<String> = self
            .env
            .iter()
            .filter(|(_, value)| !value.is_empty())
            .map(|(_, value)| value.to_string_lossy().into_owned())
            .collect();
        if let Some(stderr) = child.stderr.take() {
            tokio::spawn(async move {
                let mut lines = BufReader::new(stderr).split(b'\n');
                while let Ok(Some(line)) = lines.next_segment().await {
                    let line = hidden.iter().fold(
                        String::from_utf8_lossy(&line).into_owned(),
                        |line, value| line.replace(value.as_str(), "***"),
                    );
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
    use std::sync::Arc;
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
        let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
        while unsafe { libc::kill(pid, 0) } == 0 {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the relay outlived its connection"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}
