//! The node's open-file limit.
//!
//! launchd starts a LaunchAgent with a soft `RLIMIT_NOFILE` of 256, and a
//! systemd user unit commonly gets 1024. Every connection a sandbox makes
//! through the egress tunnel holds three of the node's descriptors (the
//! tunnel's end, the proxy's accepted end and the upstream socket), and one
//! `bun install` opens dozens at once, so 256 runs out mid-install and the
//! sandbox sees connections refused. The hard limit is what the operator
//! allows; the soft one is only a default, so the node raises it.

/// What [`raise`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Raised {
    /// The soft limit was already at its target.
    Already(u64),
    /// The soft limit went from the first to the second.
    To { from: u64, to: u64 },
}

/// Raise the soft open-file limit to the hard one, as far as the kernel lets
/// a process go.
#[cfg(unix)]
pub fn raise() -> std::io::Result<Raised> {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: `getrlimit` writes into the struct it is handed.
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    let from = limit.rlim_cur;
    let to = target(from, limit.rlim_max, per_process_max());
    if to <= from {
        return Ok(Raised::Already(from));
    }
    limit.rlim_cur = to;
    // SAFETY: `setrlimit` only reads the struct it is handed.
    if unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &limit) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(Raised::To { from, to })
}

/// The soft limit to ask for: the hard limit, but never past what the kernel
/// allows one process (macOS refuses `setrlimit` above `kern.maxfilesperproc`
/// even when the hard limit is unlimited), and never lower than it is.
fn target(soft: u64, hard: u64, per_process: Option<u64>) -> u64 {
    let ceiling = per_process.map_or(hard, |max| hard.min(max));
    ceiling.max(soft)
}

#[cfg(target_os = "macos")]
fn per_process_max() -> Option<u64> {
    let mut value: libc::c_int = 0;
    let mut size = std::mem::size_of::<libc::c_int>();
    // SAFETY: the name is NUL-terminated and `value` is as large as `size` says.
    let read = unsafe {
        libc::sysctlbyname(
            c"kern.maxfilesperproc".as_ptr(),
            (&mut value as *mut libc::c_int).cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    (read == 0 && value > 0).then_some(value as u64)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn per_process_max() -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_soft_limit_rises_to_the_hard_one() {
        assert_eq!(target(1024, 524_288, None), 524_288);
    }

    #[test]
    fn an_unlimited_hard_limit_stops_at_the_per_process_maximum() {
        assert_eq!(target(256, u64::MAX, Some(61_440)), 61_440);
    }

    #[test]
    fn a_soft_limit_already_higher_is_left_alone() {
        assert_eq!(target(100_000, 200_000, Some(61_440)), 100_000);
    }

    #[cfg(unix)]
    #[test]
    fn raising_leaves_the_soft_limit_at_the_target() {
        raise().unwrap();
        let mut limit = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        assert_eq!(
            unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) },
            0
        );
        let (soft, hard) = (limit.rlim_cur, limit.rlim_max);
        assert_eq!(soft, target(soft, hard, per_process_max()));
    }
}
