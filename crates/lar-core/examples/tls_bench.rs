//! TLS handshake benchmark for experiment X1: 20 full handshakes (no resumption) between a
//! rustls client and an in-process rustls server on loopback, both using the ring provider.
//! Usage: `cargo run -p lar-core --example tls_bench --profile <P>`.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::time::Instant;

use rustls::pki_types::{PrivateKeyDer, ServerName};
use rustls::{ClientConfig, ClientConnection, RootCertStore, ServerConfig, ServerConnection};

const HANDSHAKES: usize = 20;
const PAYLOAD: usize = 1024;

fn percentile(sorted: &[f64], p: f64) -> f64 {
    let idx = ((sorted.len() as f64 - 1.0) * p).round() as usize;
    sorted[idx]
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());

    let certified = rcgen::generate_simple_self_signed(vec!["localhost".to_string()])?;
    let cert_der = certified.cert.der().clone();
    let key_der = PrivateKeyDer::try_from(certified.signing_key.serialize_der())
        .map_err(|e| format!("bad key: {e}"))?;

    let server_cfg = Arc::new(
        ServerConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()?
            .with_no_client_auth()
            .with_single_cert(vec![cert_der.clone()], key_der)?,
    );

    let mut roots = RootCertStore::empty();
    roots.add(cert_der)?;
    let mut client_cfg = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
    // Every handshake must be a full one.
    client_cfg.resumption = rustls::client::Resumption::disabled();
    let client_cfg = Arc::new(client_cfg);

    let listener = TcpListener::bind("127.0.0.1:0")?;
    let addr = listener.local_addr()?;

    let server = std::thread::spawn(move || -> Result<(), String> {
        for _ in 0..HANDSHAKES {
            let (sock, _) = listener.accept().map_err(|e| e.to_string())?;
            let conn = ServerConnection::new(server_cfg.clone()).map_err(|e| e.to_string())?;
            let mut tls = rustls::StreamOwned::new(conn, sock);
            let mut buf = vec![0u8; PAYLOAD];
            tls.read_exact(&mut buf).map_err(|e| e.to_string())?;
            tls.write_all(&buf).map_err(|e| e.to_string())?;
            tls.flush().map_err(|e| e.to_string())?;
        }
        Ok(())
    });

    let mut times_ms = Vec::with_capacity(HANDSHAKES);
    for _ in 0..HANDSHAKES {
        let sock = TcpStream::connect(addr)?;
        sock.set_nodelay(true)?;
        let name = ServerName::try_from("localhost")?;
        let conn = ClientConnection::new(client_cfg.clone(), name)?;
        let mut tls = rustls::StreamOwned::new(conn, sock);

        // Time the connect-to-handshake-complete part only; the 1 KB exchange follows.
        let start = Instant::now();
        while tls.conn.is_handshaking() {
            tls.conn.complete_io(&mut tls.sock)?;
        }
        times_ms.push(start.elapsed().as_secs_f64() * 1000.0);

        let out = vec![0xA5u8; PAYLOAD];
        tls.write_all(&out)?;
        tls.flush()?;
        let mut back = vec![0u8; PAYLOAD];
        tls.read_exact(&mut back)?;
        if back != out {
            return Err("echo mismatch".into());
        }
    }
    server.join().map_err(|_| "server thread panicked")??;

    times_ms.sort_by(|a, b| a.total_cmp(b));
    println!(
        "tls_bench: {HANDSHAKES} full handshakes, p50 = {:.3} ms, p95 = {:.3} ms",
        percentile(&times_ms, 0.50),
        percentile(&times_ms, 0.95)
    );
    Ok(())
}
