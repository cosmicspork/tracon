//! `tracon-sandbox`: dial the node named in the environment and serve it.
//!
//! Configured entirely from its bootstrap environment, which it removes from
//! its own before anything is started, so no child ever inherits the token:
//!
//! | Variable | Meaning |
//! |---|---|
//! | `TRACON_SANDBOX_ADDR` | the node as `host:port` (TCP), or |
//! | `TRACON_SANDBOX_SOCKET` | the node's unix socket, or |
//! | `TRACON_SANDBOX_LISTEN` | a unix socket to listen on for the node to connect to, or |
//! | `TRACON_SANDBOX_RELAY_URL` | the hub relay's WebSocket (`wss://<hub>/v0/relay/connect`) |
//! | `HTTPS_PROXY`, `NO_PROXY` | with `TRACON_SANDBOX_RELAY_URL`: the HTTP proxy it is dialled through (`HTTP_PROXY` for `ws://`; lower case too), and the hosts it is not |
//! | `TRACON_SANDBOX_PROXY`, `TRACON_SANDBOX_NO_PROXY` | the same, ahead of those: a bootstrap's copy for a supervisor started without the provider's environment |
//! | `TRACON_SANDBOX_PIN` | SHA-256 of the node's certificate (`sha256:<hex>`) |
//! | `TRACON_SANDBOX_TOKEN` | this run's one-time token, or |
//! | `TRACON_SANDBOX_TOKEN_FILE` | a file holding it |
//! | `TRACON_SANDBOX_SERVER_NAME` | SNI to send (default `tracon-node`) |
//! | `TRACON_SANDBOX_KEEPALIVE_MS` | HTTP/2 ping interval (default 20000) |
//! | `TRACON_SANDBOX_CONNECT_TIMEOUT_MS` | how long to keep dialling, or to wait for the node (default 30000) |
//! | `TRACON_SANDBOX_LOG` | log filter (default `info`), to stderr |
//! | `TRACON_SANDBOX_USER` | `uid:gid` to run as, for a provider that starts it as root: it becomes that user once its token is read, before anything starts |
//! | `TRACON_SANDBOX_WORKDIR` | the directory to work in once it is that user |
//!
//! As PID 1 it is the namespace's init: it reaps every orphan and turns
//! SIGTERM, SIGINT and SIGQUIT into an orderly teardown. Under another init
//! it makes itself the subreaper of everything it starts and behaves the
//! same way.
//!
//! `tracon-sandbox relay <socket>` is a separate mode: it copies its stdin and
//! stdout to the unix socket at `<socket>`, so a command a parent can start
//! becomes a connection to a listener inside the sandbox. It exits once the
//! socket closes; when stdin ends first it shuts down its side of the socket
//! and waits for the listener to close. It reads no `TRACON_SANDBOX_*`
//! variable.

use std::process::ExitCode;
use std::time::Duration;

use tracon_sandbox::carrier::{Dial, RelayUrl};
use tracon_sandbox::inside::user::User;
use tracon_sandbox::inside::{self, Config, Ending};
use tracon_sandbox::tls::CertPin;

const USAGE_ERROR: u8 = 64;
const CONNECTION_LOST: u8 = 3;

fn var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

fn millis(name: &str, default: u64) -> Result<Duration, String> {
    match var(name) {
        None => Ok(Duration::from_millis(default)),
        Some(text) => text
            .parse::<u64>()
            .ok()
            .filter(|ms| *ms > 0)
            .map(Duration::from_millis)
            .ok_or_else(|| format!("{name} must be a positive number of milliseconds")),
    }
}

fn config_from_env() -> Result<Config, String> {
    let dial = match (
        var("TRACON_SANDBOX_ADDR"),
        var("TRACON_SANDBOX_SOCKET"),
        var("TRACON_SANDBOX_LISTEN"),
        var("TRACON_SANDBOX_RELAY_URL"),
    ) {
        (Some(addr), None, None, None) => Dial::Tcp(addr),
        (None, Some(path), None, None) => Dial::Unix(path.into()),
        (None, None, Some(path), None) => Dial::Listen(path.into()),
        (None, None, None, Some(url)) => Dial::WebSocket(
            RelayUrl::from_env(&url, var).map_err(|e| format!("TRACON_SANDBOX_RELAY_URL: {e}"))?,
        ),
        _ => {
            return Err(
                "set exactly one of TRACON_SANDBOX_ADDR, TRACON_SANDBOX_SOCKET, TRACON_SANDBOX_LISTEN and TRACON_SANDBOX_RELAY_URL"
                    .into(),
            )
        }
    };
    let pin = CertPin::parse(&var("TRACON_SANDBOX_PIN").ok_or("TRACON_SANDBOX_PIN is not set")?)
        .map_err(|e| format!("TRACON_SANDBOX_PIN: {e}"))?;
    let token = match (
        var("TRACON_SANDBOX_TOKEN"),
        var("TRACON_SANDBOX_TOKEN_FILE"),
    ) {
        (Some(token), None) => token,
        (None, Some(path)) => {
            let token = std::fs::read_to_string(&path)
                .map_err(|e| format!("TRACON_SANDBOX_TOKEN_FILE: {e}"))?;
            // Spent once read; a read-only mount keeps it, which is harmless
            // once the node has redeemed it.
            let _ = std::fs::remove_file(&path);
            token.trim().to_string()
        }
        _ => {
            return Err(
                "set exactly one of TRACON_SANDBOX_TOKEN and TRACON_SANDBOX_TOKEN_FILE".into(),
            )
        }
    };
    let mut config = Config::new(dial, pin, token);
    if let Some(name) = var("TRACON_SANDBOX_SERVER_NAME") {
        config.server_name = name;
    }
    config.keepalive = millis("TRACON_SANDBOX_KEEPALIVE_MS", 20_000)?;
    config.connect_timeout = millis("TRACON_SANDBOX_CONNECT_TIMEOUT_MS", 30_000)?;
    Ok(config)
}

/// Who to become and where to work, read before the environment is
/// scrubbed.
struct Identity {
    user: Option<User>,
    workdir: Option<std::path::PathBuf>,
}

fn identity_from_env() -> Result<Identity, String> {
    let user = var("TRACON_SANDBOX_USER")
        .map(|text| {
            text.parse::<User>()
                .map_err(|e| format!("TRACON_SANDBOX_USER: {e}"))
        })
        .transpose()?;
    Ok(Identity {
        user,
        workdir: var("TRACON_SANDBOX_WORKDIR").map(Into::into),
    })
}

/// Become the bootstrap's user, once what only root may read is read, and
/// move to its working directory. Whatever the user, nothing it starts may
/// gain privileges by an exec (a setuid binary, a file capability): set on
/// every provider, under Podman's `no-new-privileges` or an init that sets
/// nothing (another init) alike.
fn assume(identity: &Identity) -> Result<(), String> {
    if let Some(user) = identity.user {
        inside::user::become_user(user).map_err(|e| format!("TRACON_SANDBOX_USER {user}: {e}"))?;
    }
    if let Some(dir) = &identity.workdir {
        std::env::set_current_dir(dir)
            .map_err(|e| format!("TRACON_SANDBOX_WORKDIR {}: {e}", dir.display()))?;
    }
    inside::user::no_new_privileges().map_err(|e| e.to_string())
}

fn run_relay(path: &str) -> ExitCode {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("tracon-sandbox: start runtime: {error}");
            return ExitCode::FAILURE;
        }
    };
    let result = runtime.block_on(tracon_sandbox::relay::relay(
        std::path::Path::new(path),
        tokio::io::stdin(),
        tokio::io::stdout(),
    ));
    // A blocked stdin read cannot be cancelled and must not hold the exit.
    runtime.shutdown_background();
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("tracon-sandbox: relay {path}: {error}");
            ExitCode::FAILURE
        }
    }
}

fn main() -> ExitCode {
    if std::env::args().nth(1).as_deref() == Some("--version") {
        println!("tracon-sandbox {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    if std::env::args().nth(1).as_deref() == Some("relay") {
        return match (std::env::args().nth(2), std::env::args().nth(3)) {
            (Some(path), None) => run_relay(&path),
            _ => {
                eprintln!("usage: tracon-sandbox relay <socket>");
                ExitCode::from(USAGE_ERROR)
            }
        };
    }
    let filter = var("TRACON_SANDBOX_LOG").unwrap_or_else(|| "info".into());
    let identity = identity_from_env();
    // The token first, while the process may still read a file only root
    // can; then root is given up, before any thread or child exists.
    let config = config_from_env();
    let assumed = match (&identity, &config) {
        (Ok(identity), Ok(_)) => assume(identity),
        (Err(error), _) => Err(error.clone()),
        (_, Err(_)) => Ok(()),
    };
    // Before the runtime starts any thread: nothing started from here on
    // may inherit the token.
    inside::spawner::scrub_environment();
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::new(filter))
        .with_writer(std::io::stderr)
        .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stderr()))
        .init();
    let config = match config.and_then(|config| assumed.map(|()| config)) {
        Ok(config) => config,
        Err(error) => {
            eprintln!("tracon-sandbox: {error}");
            return ExitCode::from(USAGE_ERROR);
        }
    };
    if !inside::is_init() {
        inside::become_subreaper();
    }
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("tracon-sandbox: start runtime: {error}");
            return ExitCode::FAILURE;
        }
    };
    let ending = runtime.block_on(inside::run(config));
    // Whatever is left (a stuck blocking task) must not hold the exit.
    runtime.shutdown_timeout(Duration::from_secs(1));
    match ending {
        Ok(Ending::Shutdown) | Ok(Ending::Signal(_)) => ExitCode::SUCCESS,
        Ok(Ending::Lost) => ExitCode::from(CONNECTION_LOST),
        Err(error) => {
            eprintln!("tracon-sandbox: {error}");
            ExitCode::FAILURE
        }
    }
}
