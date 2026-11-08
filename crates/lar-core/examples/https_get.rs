//! Fetches a URL with Lar's HTTP client. Usage: `https_get [URL] [platform|webpki]`.
//! The `webpki` choice needs `--features webpki-roots`.

use lar_core::http::{HttpOptions, Roots, client};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let url = args
        .next()
        .unwrap_or_else(|| "https://ntfy.sh/v1/health".to_string());
    let roots = match args.next().as_deref() {
        None | Some("platform") => Roots::Platform,
        #[cfg(feature = "webpki-roots")]
        Some("webpki") => Roots::Webpki,
        Some(other) => return Err(format!("unknown or unavailable roots: {other}").into()),
    };
    let http = client(&HttpOptions {
        roots,
        ..HttpOptions::default()
    })?;
    let resp = http.get(&url).send().await?;
    println!("{}", resp.status());
    println!("{}", resp.text().await?);
    Ok(())
}
