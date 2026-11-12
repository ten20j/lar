//! The serial port: raw, 115,200 baud 8N1, exclusive, driven through `AsyncFd` (D60, card PT).

#![allow(unused_variables)] // bodies are `todo!()` until card PT

use std::io;
use std::os::fd::OwnedFd;
use std::path::Path;
use std::pin::Pin;
use std::task::{Context, Poll};

use tokio::io::unix::AsyncFd;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

use crate::Error;

/// An open serial port: raw, 115,200 8N1, exclusive (D60).
pub struct SerialPort {
    #[allow(dead_code)] // read once card PT fills the bodies
    fd: AsyncFd<OwnedFd>,
}

impl SerialPort {
    /// Opens the port. `Error::Busy` if another program holds it.
    pub fn open(path: &Path) -> Result<SerialPort, Error> {
        todo!("card PT")
    }
}

impl AsyncRead for SerialPort {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        todo!("card PT")
    }
}

impl AsyncWrite for SerialPort {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        todo!("card PT")
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        todo!("card PT")
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        todo!("card PT")
    }
}
