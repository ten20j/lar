//! The pseudo-terminal side of the fake stick: a non-blocking master wrapped in `AsyncFd`.
//!
//! The mock keeps one follower descriptor open for its whole life. Without it, Linux reports a
//! hang-up on the master whenever the host closes the port, and the mock would spin or quit
//! between two driver runs.

use std::io;
use std::os::fd::OwnedFd;
use std::path::PathBuf;
use std::pin::Pin;
use std::task::{Context, Poll, ready};

use anyhow::Context as _;
use rustix::fs::{Mode, OFlags, fcntl_setfl};
use rustix::io::Errno;
use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
use rustix::termios::{OptionalActions, tcgetattr, tcsetattr};
use tokio::io::unix::AsyncFd;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

/// The master side of a pseudo-terminal, usable as an async byte stream.
pub(crate) struct PtyMaster {
    fd: AsyncFd<OwnedFd>,
    /// Held open so the master never sees a hang-up (see the module comment).
    _follower: OwnedFd,
}

/// Opens a pseudo-terminal; returns the master and the path of the follower side.
///
/// Must run inside a tokio runtime, because the master is registered with its reactor.
pub(crate) fn open() -> anyhow::Result<(PtyMaster, PathBuf)> {
    let master = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).context("opening a pty")?;
    rustix::io::fcntl_setfd(&master, rustix::io::FdFlags::CLOEXEC).context("close-on-exec")?;
    grantpt(&master).context("grantpt")?;
    unlockpt(&master).context("unlockpt")?;
    let name = ptsname(&master, Vec::new()).context("ptsname")?;
    let path = PathBuf::from(
        name.to_str()
            .context("the pty path is not valid text")?
            .to_string(),
    );
    fcntl_setfl(&master, OFlags::NONBLOCK).context("making the pty non-blocking")?;

    let follower = rustix::fs::open(
        &path,
        OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .with_context(|| format!("opening {}", path.display()))?;
    // Both descriptors are close-on-exec: a program the test starts (the real `lar`) must not
    // inherit them, or the pty never sees a hang-up when the mock closes.
    // Raw from the start, so bytes written before the host sets its own modes are not cooked.
    let mut tio = tcgetattr(&follower).context("tcgetattr")?;
    tio.make_raw();
    tcsetattr(&follower, OptionalActions::Now, &tio).context("tcsetattr")?;

    // `AsyncFd::new` is deprecated in tokio 1.54 for I/O-safety reasons, but its replacement
    // `register` is `unsafe`, which the workspace forbids. Our `OwnedFd` owns a valid
    // descriptor that nothing else closes, which is the case the warning is not about.
    #[allow(deprecated)]
    let fd = AsyncFd::new(master).context("registering the pty")?;
    Ok((
        PtyMaster {
            fd,
            _follower: follower,
        },
        path,
    ))
}

impl AsyncRead for PtyMaster {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        loop {
            let mut guard = ready!(self.fd.poll_read_ready(cx))?;
            let res = guard.try_io(|inner| {
                rustix::io::read(inner.get_ref(), buf.initialize_unfilled())
                    .map_err(io::Error::from)
            });
            match res {
                Ok(Ok(n)) => {
                    buf.advance(n);
                    return Poll::Ready(Ok(()));
                }
                // EIO is how a master reports "no follower": treat it as end of stream.
                Ok(Err(e)) if e.raw_os_error() == Some(Errno::IO.raw_os_error()) => {
                    return Poll::Ready(Ok(()));
                }
                Ok(Err(e)) => return Poll::Ready(Err(e)),
                Err(_would_block) => continue,
            }
        }
    }
}

impl AsyncWrite for PtyMaster {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        loop {
            let mut guard = ready!(self.fd.poll_write_ready(cx))?;
            match guard
                .try_io(|inner| rustix::io::write(inner.get_ref(), buf).map_err(io::Error::from))
            {
                Ok(res) => return Poll::Ready(res),
                Err(_would_block) => continue,
            }
        }
    }

    fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}
