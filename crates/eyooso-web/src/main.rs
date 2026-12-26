//! Peripheroo web server binary (`127.0.0.1:3030`).

use std::net::SocketAddr;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let addr = SocketAddr::from(([127, 0, 0, 1], 3030));
    println!("Peripheroo web server listening on http://{addr}");
    let listener = tokio::net::TcpListener::bind(addr).await?;
    eyooso_web::serve_listener(listener).await
}
