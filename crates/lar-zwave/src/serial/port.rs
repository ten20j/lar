//! The serial port: raw, 115,200 baud 8N1, exclusive, driven through `AsyncFd` (D60, card PT).
//!
//! Facts used: POSIX `termios` (`cfmakeraw`, `VMIN`/`VTIME`, `CLOCAL`, `CREAD`); `TIOCEXCL` makes a
//! later unprivileged `open` fail with `EBUSY` (tty(4), rustix `termios::ioctl_tiocexcl`);
//! `flock(2)` is the second guard, for programs that open without regard to `TIOCEXCL`.

use std::io;
use std::os::fd::OwnedFd;
use std::path::Path;
use std::pin::Pin;
use std::task::{Context, Poll, ready};

use rustix::fs::{FlockOperation, Mode, OFlags};
use rustix::io::Errno;
use rustix::termios::{ControlModes, OptionalActions, QueueSelector, SpecialCodeIndex, Termios};
use tokio::io::unix::AsyncFd;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

use crate::Error;

/// An open serial port: raw, 115,200 8N1, exclusive (D60).
pub struct SerialPort {
    fd: AsyncFd<OwnedFd>,
}

impl SerialPort {
    /// Opens the port. `Error::Busy` if another program holds it.
    ///
    /// Must run inside a tokio runtime, because the descriptor is registered with its reactor.
    pub fn open(path: &Path) -> Result<SerialPort, Error> {
        let name = path.display().to_string();
        let open_err = |e: Errno| {
            // EWOULDBLOCK is what a non-blocking `flock` returns when someone else holds the lock.
            if e == Errno::BUSY || e == Errno::WOULDBLOCK {
                Error::Busy(name.clone())
            } else {
                Error::Open {
                    path: name.clone(),
                    reason: io::Error::from(e).to_string(),
                }
            }
        };

        // O_NOCTTY: the stick must never become our controlling terminal.
        let fd = rustix::fs::open(
            path,
            OFlags::RDWR | OFlags::NOCTTY | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(open_err)?;

        // Exclusive: a second `open` of the path now fails with EBUSY. `flock` additionally
        // catches a program that already holds the port without TIOCEXCL.
        rustix::termios::ioctl_tiocexcl(&fd).map_err(open_err)?;
        rustix::fs::flock(&fd, FlockOperation::NonBlockingLockExclusive).map_err(open_err)?;

        let mut tio = rustix::termios::tcgetattr(&fd).map_err(open_err)?;
        configure(&mut tio).map_err(open_err)?;
        rustix::termios::tcsetattr(&fd, OptionalActions::Flush, &tio).map_err(open_err)?;
        rustix::termios::tcflush(&fd, QueueSelector::IOFlush).map_err(open_err)?;

        // `AsyncFd::new` is deprecated in tokio 1.54 for I/O-safety reasons, but its replacement
        // `register` is `unsafe`, which the workspace forbids. Our `OwnedFd` owns a valid
        // descriptor that nothing else closes, which is the case the warning is not about.
        #[allow(deprecated)]
        let fd = AsyncFd::new(fd).map_err(|e| Error::Open {
            path: name.clone(),
            reason: e.to_string(),
        })?;
        Ok(SerialPort { fd })
    }
}

/// Raw mode, 115,200 baud, 8N1, no flow control, reads return at once (`VMIN` 0, `VTIME` 0).
fn configure(tio: &mut Termios) -> Result<(), Errno> {
    tio.make_raw();
    tio.control_modes.remove(
        ControlModes::PARENB | ControlModes::PARODD | ControlModes::CSTOPB | ControlModes::CSIZE,
    );
    #[cfg(not(any(target_os = "aix", target_os = "nto", target_os = "haiku")))]
    tio.control_modes.remove(ControlModes::CRTSCTS);
    tio.control_modes
        .insert(ControlModes::CS8 | ControlModes::CLOCAL | ControlModes::CREAD);
    tio.special_codes[SpecialCodeIndex::VMIN] = 0;
    tio.special_codes[SpecialCodeIndex::VTIME] = 0;
    tio.set_speed(115_200)?;
    Ok(())
}

/// `TIOCEXCL` is a property of the tty, not of this descriptor: it lasts until the tty's last
/// close. If another program keeps the tty open (a pty's other side, a monitoring tool), the
/// next `open` would get `EBUSY` after Lar has let go. So the flag is cleared when the port is
/// dropped. Found on Linux CI (2026-11-13): a restarted `lar` could not reopen the mock stick.
impl Drop for SerialPort {
    fn drop(&mut self) {
        // Nothing to do if it fails: the descriptor is about to close anyway.
        let _ = rustix::termios::ioctl_tiocnxcl(self.fd.get_ref());
    }
}

impl AsyncRead for SerialPort {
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
                // With VMIN 0 and VTIME 0, a tty read with no data waiting returns 0 bytes instead
                // of EAGAIN (macOS does this after the first read; POSIX allows both). So 0 bytes
                // means "nothing yet" unless the device hung up (unplugged stick, closed pty), which
                // a zero-timeout poll reports as HUP, ERR or NVAL. Without this check the link would
                // see every quiet moment as the end of the stream.
                Ok(Ok(0)) if buf.remaining() > 0 => {
                    if hung_up(self.fd.get_ref()) {
                        return Poll::Ready(Ok(()));
                    }
                    // Edge-triggered readiness: after clearing, the next poll waits for new data.
                    guard.clear_ready();
                    continue;
                }
                Ok(Ok(n)) => {
                    buf.advance(n);
                    return Poll::Ready(Ok(()));
                }
                Ok(Err(e)) => return Poll::Ready(Err(e)),
                Err(_would_block) => continue,
            }
        }
    }
}

impl AsyncWrite for SerialPort {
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
        // The kernel queue is the only buffer; `Link` waits for the stick's ACK, not for drain.
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        // Closing happens on drop, which also releases the flock and the exclusive flag.
        Poll::Ready(Ok(()))
    }
}

/// True if the device behind `fd` hung up or is gone. A poll with a zero timeout never blocks.
fn hung_up(fd: &OwnedFd) -> bool {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    let mut fds = [PollFd::new(fd, PollFlags::IN)];
    let zero = Timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    match poll(&mut fds, Some(&zero)) {
        Ok(_) => fds[0]
            .revents()
            .intersects(PollFlags::HUP | PollFlags::ERR | PollFlags::NVAL),
        // A poll that fails on this descriptor means it can't be used any more.
        Err(_) => true,
    }
}
