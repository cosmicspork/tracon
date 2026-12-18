//! Running `container` itself.

use std::path::{Path, PathBuf};

use async_trait::async_trait;

use crate::provider::ProviderError;

/// How the node runs `container`. A trait so tests can stand in for it.
#[async_trait]
pub trait ContainerCli: Send + Sync {
    /// Run `container` with `args`; stdout, or stderr as the error.
    async fn run(&self, args: &[String]) -> Result<String, CliError>;

    /// `container image save <image>`: the OCI layout archive as it is
    /// written, read on a blocking thread. A save that fails says so as the
    /// read's error once its output ends.
    fn save(&self, image: &str) -> Result<Box<dyn std::io::Read + Send>, CliError> {
        Err(CliError::Failed(format!("cannot save {image} here")))
    }
}

#[derive(Debug, thiserror::Error)]
pub enum CliError {
    #[error("{0}")]
    Failed(String),
    #[error("run container: {0}")]
    Spawn(std::io::Error),
}

impl CliError {
    pub(super) fn not_found(&self) -> bool {
        matches!(self, CliError::Failed(text) if text.contains("not found"))
    }
}

impl From<CliError> for ProviderError {
    fn from(error: CliError) -> Self {
        ProviderError::Failed(error.to_string())
    }
}

/// The real `container`, at a path the path guard accepts.
#[derive(Default)]
pub struct SystemCli {
    pub bin: String,
}

impl SystemCli {
    fn bin(&self) -> Result<PathBuf, CliError> {
        let fallback = [Path::new("/usr/local/bin/container")];
        Ok(
            match crate::config::path_guard::resolve(
                "runtime.apple.container",
                &self.bin,
                &fallback,
            ) {
                Some(resolved) => resolved.map_err(|refusal| {
                    CliError::Spawn(std::io::Error::other(refusal.to_string()))
                })?,
                None if self.bin.is_empty() => PathBuf::from("container"),
                None => PathBuf::from(&self.bin),
            },
        )
    }
}

/// A child's stdout, read to its end, then its exit status: a failure is the
/// read's error, with what it wrote to stderr.
struct ChildOutput {
    child: std::process::Child,
    stdout: std::process::ChildStdout,
    done: bool,
}

impl std::io::Read for ChildOutput {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.stdout.read(buf)?;
        if n == 0 && !buf.is_empty() && !self.done {
            self.done = true;
            let status = self.child.wait()?;
            if !status.success() {
                let mut err = String::new();
                if let Some(stderr) = self.child.stderr.as_mut() {
                    let _ = stderr.read_to_string(&mut err);
                }
                return Err(std::io::Error::other(format!(
                    "container image save: {status}: {}",
                    err.trim()
                )));
            }
        }
        Ok(n)
    }
}

impl Drop for ChildOutput {
    fn drop(&mut self) {
        if !self.done {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

#[async_trait]
impl ContainerCli for SystemCli {
    fn save(&self, image: &str) -> Result<Box<dyn std::io::Read + Send>, CliError> {
        let mut child = std::process::Command::new(self.bin()?)
            .args(["image", "save", image])
            .env("PATH", crate::config::path_guard::child_path())
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .map_err(CliError::Spawn)?;
        let stdout = child.stdout.take().expect("piped");
        Ok(Box::new(ChildOutput {
            child,
            stdout,
            done: false,
        }))
    }

    async fn run(&self, args: &[String]) -> Result<String, CliError> {
        let bin = self.bin()?;
        let out = tokio::process::Command::new(&bin)
            .args(args)
            .env("PATH", crate::config::path_guard::child_path())
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true)
            .output()
            .await
            .map_err(CliError::Spawn)?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        } else {
            Err(CliError::Failed(crate::provider::failure_text(&out)))
        }
    }
}
