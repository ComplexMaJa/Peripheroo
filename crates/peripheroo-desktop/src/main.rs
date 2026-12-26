#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Peripheroo — native Rust desktop shell wrapping the shared `eyooso-web`
//! backend and UI inside a system WebView2 window (via `tao` + `wry`).

use anyhow::{Context, Result};
use std::path::PathBuf;
use std::sync::mpsc;
use std::thread;
use tao::{
    dpi::LogicalSize,
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoop},
    window::{Icon, WindowBuilder},
};
use wry::{WebContext, WebViewBuilder};

const PREFERRED_PORTS: [u16; 5] = [3031, 3032, 3033, 3034, 3035];

/// Generate a crisp 32x32 sage-rounded Peripheroo taskbar/titlebar icon (RGBA).
fn build_app_icon() -> Option<Icon> {
    const N: usize = 32;
    let mut px = vec![0u8; N * N * 4];
    let bg = [0x5c, 0x6f, 0x50, 0xff]; // sage olive
    let fg = [0xf6, 0xf6, 0xf2, 0xff]; // warm ivory

    let put = |buf: &mut [u8], x: usize, y: usize, c: [u8; 4]| {
        if x < N && y < N {
            let i = (y * N + x) * 4;
            buf[i..i + 4].copy_from_slice(&c);
        }
    };

    // Rounded square (radius ~7px)
    let r = 7.0f32;
    for y in 0..N {
        for x in 0..N {
            let fx = (x as f32 + 0.5).max(r).min(N as f32 - r);
            let fy = (y as f32 + 0.5).max(r).min(N as f32 - r);
            let dx = x as f32 + 0.5 - fx;
            let dy = y as f32 + 0.5 - fy;
            if dx * dx + dy * dy <= r * r {
                put(&mut px, x, y, bg);
            }
        }
    }

    // Minimal keyboard glyph inside rounded badge
    for x in 6..26 {
        put(&mut px, x, 10, fg);
        put(&mut px, x, 11, fg);
        put(&mut px, x, 21, fg);
        put(&mut px, x, 22, fg);
    }
    for y in 10..=22 {
        put(&mut px, 6, y, fg);
        put(&mut px, 7, y, fg);
        put(&mut px, 24, y, fg);
        put(&mut px, 25, y, fg);
    }
    // Top key dots
    for kx in [10, 14, 18, 21] {
        put(&mut px, kx, 14, fg);
        put(&mut px, kx + 1, 14, fg);
        put(&mut px, kx, 15, fg);
        put(&mut px, kx + 1, 15, fg);
    }
    // Spacebar
    for x in 11..21 {
        put(&mut px, x, 18, fg);
        put(&mut px, x, 19, fg);
    }

    Icon::from_rgba(px, N as u32, N as u32).ok()
}

fn webview_data_dir() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("LOCALAPPDATA")
            .map(|p| PathBuf::from(p).join("Peripheroo").join("webview"))
    }
    #[cfg(not(target_os = "windows"))]
    {
        std::env::var_os("HOME")
            .map(|p| PathBuf::from(p).join(".local/share/peripheroo/webview"))
    }
}

fn start_embedded_server() -> Result<String> {
    let (tx, rx) = mpsc::channel::<Result<String>>();
    thread::Builder::new()
        .name("peripheroo-api".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    let _ = tx.send(Err(anyhow::anyhow!("tokio runtime: {e}")));
                    return;
                }
            };
            rt.block_on(async move {
                let mut bound = None;
                for port in PREFERRED_PORTS {
                    if let Ok(l) = tokio::net::TcpListener::bind(("127.0.0.1", port)).await {
                        bound = Some(l);
                        break;
                    }
                }
                let listener = match bound {
                    Some(l) => l,
                    None => match tokio::net::TcpListener::bind(("127.0.0.1", 0)).await {
                        Ok(l) => l,
                        Err(e) => {
                            let _ = tx.send(Err(anyhow::anyhow!("bind loopback: {e}")));
                            return;
                        }
                    },
                };
                let addr = match listener.local_addr() {
                    Ok(a) => a,
                    Err(e) => {
                        let _ = tx.send(Err(anyhow::anyhow!("local_addr: {e}")));
                        return;
                    }
                };
                let url = format!("http://{addr}/");
                let _ = tx.send(Ok(url));
                let _ = eyooso_web::serve_listener(listener).await;
            });
        })
        .context("spawn embedded api thread")?;

    rx.recv().context("embedded api startup channel closed")?
}

fn main() -> Result<()> {
    let url = start_embedded_server()?;

    let event_loop = EventLoop::new();
    let window = WindowBuilder::new()
        .with_title("Peripheroo — Peripheral Hub")
        .with_inner_size(LogicalSize::new(1360.0, 900.0))
        .with_min_inner_size(LogicalSize::new(920.0, 640.0))
        .with_window_icon(build_app_icon())
        .build(&event_loop)
        .context("create Peripheroo window")?;

    let mut web_context = WebContext::new(webview_data_dir());
    let _webview = WebViewBuilder::with_web_context(&mut web_context)
        .with_url(&url)
        .with_background_color((236, 236, 230, 255))
        .with_devtools(cfg!(debug_assertions))
        .build(&window)
        .context("create Peripheroo webview")?;

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        if let Event::WindowEvent {
            event: WindowEvent::CloseRequested,
            ..
        } = event
        {
            *control_flow = ControlFlow::Exit;
        }
    });
}
