//! A script a test writes and then runs.
//!
//! Written by a child process, never by the test's own. The tests share one
//! process, and a thread that forks while this one holds a script open for
//! writing hands its child that descriptor until the child's `exec`. Running
//! the script in that window fails with ETXTBSY ("Text file busy"), whatever
//! the test was about. A descriptor this process never held cannot be
//! inherited from it.

use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Stdio};

/// Write `body` to `path` and make it executable.
pub(crate) fn write(path: &Path, body: &str) {
    let mut writer = Command::new("/bin/sh")
        .args(["-c", r#"cat > "$1" && chmod 755 "$1""#, "sh"])
        .arg(path)
        .stdin(Stdio::piped())
        .spawn()
        .expect("sh to write a test script");
    writer
        .stdin
        .take()
        .unwrap()
        .write_all(body.as_bytes())
        .unwrap();
    let status = writer.wait().unwrap();
    assert!(status.success(), "writing {}: {status}", path.display());
}

#[test]
fn a_script_is_written_whole_and_runs() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("stub");
    let body = "#!/bin/sh\nprintf '%s' \"$1\"\n";
    write(&path, body);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), body);
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o755
    );
    let out = Command::new(&path).arg("ran").output().unwrap();
    assert_eq!(out.stdout, b"ran");
}
