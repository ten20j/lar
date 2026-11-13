//! Tests for `SerialPort` over a pseudo-terminal. No real stick is ever opened.

use std::os::fd::OwnedFd;
use std::path::PathBuf;
use std::time::Duration;

use lar_zwave::Error;
use lar_zwave::serial::port::SerialPort;
use rustix::fs::{OFlags, fcntl_setfl};
use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
use rustix::termios::{ControlModes, InputModes, LocalModes, OutputModes, tcgetattr};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Returns the master side (non-blocking) and the path of the slave side.
fn pty() -> (OwnedFd, PathBuf) {
    let master = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).unwrap();
    grantpt(&master).unwrap();
    unlockpt(&master).unwrap();
    let name = ptsname(&master, Vec::new()).unwrap();
    fcntl_setfl(&master, OFlags::NONBLOCK).unwrap();
    (master, PathBuf::from(name.to_str().unwrap()))
}

/// Reads at least `n` bytes from the master side, polling for up to 2 s.
async fn master_read(master: &OwnedFd, n: usize) -> Vec<u8> {
    let mut out = Vec::new();
    for _ in 0..200 {
        let mut b = [0u8; 64];
        if let Ok(k) = rustix::io::read(master, &mut b) {
            out.extend_from_slice(&b[..k]);
        }
        if out.len() >= n {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    out
}

#[tokio::test]
async fn bytes_flow_both_ways() {
    let (master, path) = pty();
    let mut port = SerialPort::open(&path).unwrap();

    rustix::io::write(&master, &[0x01, 0x03, 0x00, 0x15, 0xE9]).unwrap();
    let mut got = [0u8; 5];
    tokio::time::timeout(Duration::from_secs(2), port.read_exact(&mut got))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(got, [0x01, 0x03, 0x00, 0x15, 0xE9]);

    // 0x0A and 0x0D must pass untouched: that is what raw mode is for.
    port.write_all(&[0x06, 0x0A, 0x0D, 0xFF]).await.unwrap();
    port.flush().await.unwrap();
    assert_eq!(master_read(&master, 4).await, vec![0x06, 0x0A, 0x0D, 0xFF]);
}

#[tokio::test]
async fn second_open_is_busy() {
    let (_master, path) = pty();
    let _port = SerialPort::open(&path).unwrap();
    match SerialPort::open(&path) {
        Err(Error::Busy(p)) => assert!(p.contains(path.to_str().unwrap())),
        Err(e) => panic!("expected Busy, got {e:?}"),
        Ok(_) => panic!("expected Busy, got a port"),
    }
}

#[tokio::test]
async fn reopen_after_drop_works() {
    let (_master, path) = pty();
    drop(SerialPort::open(&path).unwrap());
    SerialPort::open(&path).unwrap();
}

#[tokio::test]
async fn missing_path_names_the_path() {
    let path = PathBuf::from("/dev/does-not-exist-lar-zwave");
    match SerialPort::open(&path) {
        Err(Error::Open { path: p, .. }) => assert_eq!(p, "/dev/does-not-exist-lar-zwave"),
        Err(e) => panic!("expected Open, got {e:?}"),
        Ok(_) => panic!("expected Open, got a port"),
    }
}

#[tokio::test]
async fn open_sets_raw_115200_8n1() {
    let (master, path) = pty();
    let _port = SerialPort::open(&path).unwrap();
    // A second descriptor on the slave is impossible (exclusive), so read the settings from the
    // master side: a pseudo-terminal pair shares one termios.
    let t = tcgetattr(&master).unwrap();
    assert_eq!(t.input_speed(), 115_200);
    assert_eq!(t.output_speed(), 115_200);
    assert!(t.control_modes.contains(ControlModes::CS8));
    assert!(!t.control_modes.contains(ControlModes::PARENB));
    assert!(!t.control_modes.contains(ControlModes::CSTOPB));
    assert!(
        t.control_modes
            .contains(ControlModes::CLOCAL | ControlModes::CREAD)
    );
    assert!(
        !t.local_modes
            .intersects(LocalModes::ICANON | LocalModes::ECHO | LocalModes::ISIG)
    );
    assert!(
        !t.input_modes
            .intersects(InputModes::ICRNL | InputModes::IXON | InputModes::INLCR)
    );
    assert!(!t.output_modes.contains(OutputModes::OPOST));
}

/// Opens the real stick named by `ZWAVE_PORT`. Run by hand only.
#[tokio::test]
#[ignore = "needs a real stick: set ZWAVE_PORT"]
async fn open_live() {
    let path = std::env::var("ZWAVE_PORT").expect("set ZWAVE_PORT");
    let port = SerialPort::open(&PathBuf::from(path)).unwrap();
    drop(port);
}

/// A quiet port is not the end of the stream: a read waits for the next byte (CL found that
/// macOS returns 0 bytes from a quiet tty, which the link took as "closed").
#[tokio::test]
async fn quiet_port_waits_instead_of_ending() {
    let (master, path) = pty();
    let mut port = SerialPort::open(&path).unwrap();

    rustix::io::write(&master, &[0x06]).unwrap();
    let mut one = [0u8; 1];
    tokio::time::timeout(Duration::from_secs(2), port.read_exact(&mut one))
        .await
        .unwrap()
        .unwrap();

    // Nothing more is sent: the read must still be waiting after 300 ms.
    let mut buf = [0u8; 8];
    let quiet = tokio::time::timeout(Duration::from_millis(300), port.read(&mut buf)).await;
    assert!(quiet.is_err(), "a quiet port returned {quiet:?}");

    // And the next byte still arrives.
    rustix::io::write(&master, &[0x15]).unwrap();
    let n = tokio::time::timeout(Duration::from_secs(2), port.read(&mut buf))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&buf[..n], &[0x15]);
}

/// When the other side goes away (here: the pty master closes), a read ends with 0 bytes.
#[tokio::test]
async fn hang_up_ends_the_stream() {
    let (master, path) = pty();
    let mut port = SerialPort::open(&path).unwrap();
    drop(master);
    let mut buf = [0u8; 8];
    let n = tokio::time::timeout(Duration::from_secs(1), port.read(&mut buf))
        .await
        .expect("a hung-up port must not wait forever")
        .unwrap_or(0);
    assert_eq!(n, 0);
}

/// Another program holding the tty open (here: a second plain descriptor on the pty's follower
/// side, like the mock stick's) must not keep the port "busy" after Lar drops it: `TIOCEXCL`
/// outlives the descriptor that set it until the tty's last close (Linux CI, 2026-11-13).
#[tokio::test]
async fn reopen_while_another_program_holds_the_tty() {
    let (_master, path) = pty();
    let other = rustix::fs::open(
        &path,
        OFlags::RDWR | OFlags::NOCTTY | OFlags::NONBLOCK,
        rustix::fs::Mode::empty(),
    )
    .unwrap();
    let first = SerialPort::open(&path).unwrap();
    drop(first);
    let again = SerialPort::open(&path);
    assert!(again.is_ok(), "{:?}", again.err());
    drop(other);
}
