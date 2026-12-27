//! Peripheroo web server binary (`127.0.0.1:3030`).

use anyhow::Context;
use std::net::SocketAddr;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let addr = SocketAddr::from(([127, 0, 0, 1], 3030));
    let listener = tokio::net::TcpListener::bind(addr).await.with_context(|| {
        format!("bind http://{addr} (is another Peripheroo web server already running?)")
    })?;
    println!("Peripheroo web server listening on http://{addr}");
    eyooso_web::serve_listener(listener).await
}
