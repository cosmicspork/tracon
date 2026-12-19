//! `tracon-sandbox relay <socket>`: a unix socket as this process's stdio.
//!
//! A parent that can only start a command (an `ssh`-like client, a `kubectl
//! exec`) uses the command's stdin and stdout as a connection to whatever
//! listens on the socket inside the sandbox. The bytes are copied untouched.

use std::io;
use std::path::Path;
use std::pin::Pin;
use std::task::{Context, Poll};

use tokio::io::{copy, AsyncRead, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::UnixStream;

/// Connect to the unix socket at `path` and copy `input` to it and it to
/// `output`. Returns once the socket closes, or once `input` ends and the
/// socket has then closed its side too; whichever end finishes first has the
/// other's write half shut down. A listener that closes while input is still
/// on its way is an ordinary end: what it sent before closing is still
/// delivered, and `output` is flushed before this returns.
pub async fn relay(
    path: &Path,
    mut input: impl AsyncRead + Unpin,
    mut output: impl AsyncWrite + Unpin,
) -> io::Result<()> {
    let stream = UnixStream::connect(path).await?;
    let (mut from_socket, mut to_socket) = stream.into_split();
    let mut inbound = Box::pin(async {
        let copied = match copy(&mut input, &mut to_socket).await {
            Err(error) if peer_closed(&error) => return Ok(()),
            copied => copied.map(drop),
        };
        // Shut down even after copying failed, so the listener sees the end
        // and the reply can still be drained.
        let shut = match to_socket.shutdown().await {
            // macOS reports shutting down a socket whose listener has
            // already closed as `NotConnected`.
            Err(error) if error.kind() == io::ErrorKind::NotConnected || peer_closed(&error) => {
                Ok(())
            }
            shut => shut,
        };
        copied.and(shut)
    });
    let mut outbound = Box::pin(async {
        copy(&mut ResetIsEnd(&mut from_socket), &mut output).await?;
        output.shutdown().await
    });
    let result = tokio::select! {
        done = &mut outbound => done,
        done = &mut inbound => {
            // Input ended: the listener may still have a reply to send.
            let drained = (&mut outbound).await;
            done.and(drained)
        }
    };
    drop((inbound, outbound));
    let flushed = output.flush().await;
    result.and(flushed)
}

/// The listener closed while input was still being written to it.
fn peer_closed(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset
    )
}

/// Reads the socket, taking a reset as its end.
///
/// A listener that closes with input still unread resets the connection, and
/// the kernel reports that only after everything it sent has been read. It is
/// still an end, not a failure, and it must read as one: `copy` reads ahead
/// while a slow `output` holds the last of the reply in its buffer, and an
/// error from that read would drop what it holds.
struct ResetIsEnd<R>(R);

impl<R: AsyncRead + Unpin> AsyncRead for ResetIsEnd<R> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        match Pin::new(&mut self.0).poll_read(cx, buf) {
            Poll::Ready(Err(error)) if error.kind() == io::ErrorKind::ConnectionReset => {
                Poll::Ready(Ok(()))
            }
            read => read,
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
    async fn input_ending_half_closes_and_the_reply_still_arrives() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("relay.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let reply: Vec<u8> = (0..256 * 1024usize).map(|i| (i % 241) as u8).collect();
        let answer = tokio::spawn({
            let reply = reply.clone();
            async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut asked = Vec::new();
                stream.read_to_end(&mut asked).await.unwrap();
                stream.write_all(&reply).await.unwrap();
                asked
            }
        });

        let (mut client, relay_in) = duplex(64 * 1024);
        let (relay_out, mut client_read) = duplex(64 * 1024);
        let relayed = tokio::spawn(async move { relay(&path, relay_in, relay_out).await });
        client.write_all(b"question").await.unwrap();
        drop(client);

        let mut received = Vec::new();
        client_read.read_to_end(&mut received).await.unwrap();
        assert_eq!(answer.await.unwrap(), b"question");
        assert_eq!(received, reply);
        relayed.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn a_listener_closing_on_pending_input_still_delivers_its_reply() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("relay.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let (closed, was_closed) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            stream.write_all(b"bye\n").await.unwrap();
            // Closed with the relay's input unread.
            drop(stream);
            closed.send(()).unwrap();
        });

        let (mut client, relay_in) = duplex(64 * 1024);
        // One byte at a time out: the reply is still on its way when the
        // relay's writes to the closed listener fail.
        let (relay_out, mut client_read) = duplex(1);
        let relayed = tokio::spawn(async move { relay(&path, relay_in, relay_out).await });
        tokio::spawn(async move {
            let chunk = vec![7u8; 16 * 1024];
            while client.write_all(&chunk).await.is_ok() {}
        });

        was_closed.await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        let mut received = Vec::new();
        client_read.read_to_end(&mut received).await.unwrap();
        assert_eq!(received, b"bye\n");
        relayed.await.unwrap().unwrap();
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
