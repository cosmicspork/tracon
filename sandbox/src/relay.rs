//! `tracon-sandbox relay <socket>`: a unix socket as this process's stdio.
//!
//! A parent that can only start a command (an `ssh`-like client, a `kubectl
//! exec`) uses the command's stdin and stdout as a connection to whatever
//! listens on the socket inside the sandbox. The bytes are copied untouched.

use std::io;
use std::path::Path;

use tokio::io::{copy, AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::net::UnixStream;

/// Connect to the unix socket at `path` and copy `input` to it and it to
/// `output`. Returns once the socket closes, or once `input` ends and the
/// socket has then closed its side too; whichever end finishes first has the
/// other's write half shut down.
pub async fn relay(
    path: &Path,
    mut input: impl AsyncRead + Unpin,
    mut output: impl AsyncWrite + Unpin,
) -> io::Result<()> {
    let stream = UnixStream::connect(path).await?;
    let (mut from_socket, mut to_socket) = stream.into_split();
    let mut inbound = Box::pin(async {
        copy(&mut input, &mut to_socket).await?;
        // A listener that has already closed is the normal end, and macOS
        // reports shutting down its socket as `NotConnected`.
        match to_socket.shutdown().await {
            Err(error) if error.kind() == io::ErrorKind::NotConnected => Ok(()),
            done => done,
        }
    });
    let mut outbound = Box::pin(async {
        copy(&mut from_socket, &mut output).await?;
        output.shutdown().await
    });
    tokio::select! {
        done = &mut outbound => done,
        done = &mut inbound => {
            done?;
            // Input ended: the listener may still have a reply to send.
            outbound.await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{duplex, AsyncReadExt, AsyncWriteExt};
    use tokio::net::UnixListener;

    #[tokio::test]
    async fn relays_both_ways_until_the_listener_closes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("relay.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let echo = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let (mut read, mut write) = stream.split();
            let mut buf = vec![0u8; 1 << 20];
            read.read_exact(&mut buf).await.unwrap();
            write.write_all(&buf).await.unwrap();
            // Dropping the stream closes the listener's side.
        });

        let (mut client, relay_in) = duplex(64 * 1024);
        let (relay_out, mut client_read) = duplex(64 * 1024);
        let relayed = tokio::spawn({
            let path = path.clone();
            async move { relay(&path, relay_in, relay_out).await }
        });

        let sent: Vec<u8> = (0..1usize << 20).map(|i| (i % 251) as u8).collect();
        let writer = tokio::spawn({
            let sent = sent.clone();
            async move {
                client.write_all(&sent).await.unwrap();
                // The write half stays open: only the listener closes.
                client
            }
        });
        let mut received = Vec::new();
        client_read.read_to_end(&mut received).await.unwrap();
        assert_eq!(received, sent);
        echo.await.unwrap();
        relayed.await.unwrap().unwrap();
        drop(writer.await.unwrap());
    }

    #[tokio::test]
    async fn a_missing_socket_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let (_client, relay_in) = duplex(64);
        let (relay_out, _client_read) = duplex(64);
        let error = relay(&dir.path().join("nothing.sock"), relay_in, relay_out)
            .await
            .unwrap_err();
        assert!(
            matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ),
            "{error:?}"
        );
    }
}
