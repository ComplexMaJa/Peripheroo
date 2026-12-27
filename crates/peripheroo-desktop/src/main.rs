#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Peripheroo — native Rust desktop shell wrapping the shared `eyooso-web`
//! backend and UI inside a system WebView2 window (via `tao` + `wry`).

use anyhow::{Context, Result};
use eyooso_web::SocdService;
use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tao::{
    dpi::LogicalSize,
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder},
    window::{Icon, WindowBuilder},
};
use tokio::sync::oneshot;
use wry::{WebContext, WebViewBuilder};

mod tray;

const PREFERRED_PORTS: [u16; 5] = [3031, 3032, 3033, 3034, 3035];
const APP_TITLE: &str = "Peripheroo v1.1.0 — Peripheral Hub";

/// Runs before any page script so the UI immediately detects the native host
/// and applies the saved dark theme before first paint (avoiding light flash).
const NATIVE_INIT_SCRIPT: &str = r#"
window.__PERIPHEROO_NATIVE__ = true;
(function () {
  try {
    var pref = localStorage.getItem("pr_theme");
    if (pref) {
      try { pref = JSON.parse(pref); } catch (_) {}
      var dark = pref === "dark" || (
        pref === "system" &&
        window.matchMedia &&
        window.matchMedia("(prefers-color-scheme: dark)").matches
      );
      if (dark && document.documentElement) {
        document.documentElement.setAttribute("data-theme", "dark");
      }
    }
  } catch (_) {}
})();
"#;

#[cfg(target_os = "windows")]
mod win32 {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;

    const MB_OK: u32 = 0x0000_0000;
    const MB_ICONERROR: u32 = 0x0000_0010;
    const MB_ICONINFORMATION: u32 = 0x0000_0040;
    const ERROR_ALREADY_EXISTS: u32 = 183;

    extern "system" {
        fn CreateMutexW(
            attrs: *const c_void,
            initial_owner: i32,
            name: *const u16,
        ) -> *mut c_void;
        fn GetLastError() -> u32;
        fn CloseHandle(handle: *mut c_void) -> i32;
        fn MessageBoxW(
            hwnd: *mut c_void,
            text: *const u16,
            caption: *const u16,
            utype: u32,
        ) -> i32;
    }

    fn to_wide(s: &str) -> Vec<u16> {
        std::ffi::OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    pub struct SingleInstance(*mut c_void);

    impl Drop for SingleInstance {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }

    pub fn acquire_single_instance() -> Option<SingleInstance> {
        let name = to_wide("Local\\Peripheroo.Desktop.SingleInstance");
        unsafe {
            let handle = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
            if handle.is_null() {
                // Fail open if mutex creation fails unexpectedly.
                return Some(SingleInstance(std::ptr::null_mut()));
            }
            if GetLastError() == ERROR_ALREADY_EXISTS {
                CloseHandle(handle);
                return None;
            }
            Some(SingleInstance(handle))
        }
    }

    pub fn message_box(title: &str, text: &str, is_error: bool) {
        let t = to_wide(title);
        let m = to_wide(text);
        let flags = MB_OK
            | if is_error {
                MB_ICONERROR
            } else {
                MB_ICONINFORMATION
            };
        unsafe {
            MessageBoxW(std::ptr::null_mut(), m.as_ptr(), t.as_ptr(), flags);
        }
    }

    /// Returns `Some(true)` = Tray, `Some(false)` = Quit, `None` = Cancel.
    pub fn ask_close_behavior() -> Option<bool> {
        const MB_YESNOCANCEL: u32 = 0x0000_0003;
        const MB_ICONQUESTION: u32 = 0x0000_0020;
        const IDYES: i32 = 6;
        const IDNO: i32 = 7;
        let t = to_wide("Peripheroo — Close Window");
        let m = to_wide(
            "Keep Peripheroo running in the background (system tray) when you close the window?\n\n\
             • Yes — Minimize to system tray\n\
             • No — Quit Peripheroo completely\n\
             • Cancel — Keep window open\n\n\
             You can change this choice anytime in Settings.",
        );
        let rc = unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                m.as_ptr(),
                t.as_ptr(),
                MB_YESNOCANCEL | MB_ICONQUESTION,
            )
        };
        match rc {
            IDYES => Some(true),
            IDNO => Some(false),
            _ => None,
        }
    }
}

fn app_data_dir() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("Peripheroo"))
    }
    #[cfg(not(target_os = "windows"))]
    {
        std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".local/share/peripheroo"))
    }
}

fn webview_data_dir() -> Option<PathBuf> {
    let dir = app_data_dir().map(|p| p.join("webview"));
    if let Some(ref p) = dir {
        let _ = std::fs::create_dir_all(p);
    }
    dir
}

fn log_error(msg: &str) {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if let Some(dir) = app_data_dir() {
        if std::fs::create_dir_all(&dir).is_ok() {
            let path = dir.join("error.log");
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
            {
                let _ = writeln!(f, "[{ts}] {msg}");
            }
        }
    }
    #[cfg(not(target_os = "windows"))]
    eprintln!("peripheroo: {msg}");
}

fn report_fatal_error(msg: &str) {
    log_error(msg);
    let log_hint = app_data_dir()
        .map(|d| format!("\n\nDetails logged to:\n{}", d.join("error.log").display()))
        .unwrap_or_default();
    let full = format!("{msg}{log_hint}");
    #[cfg(target_os = "windows")]
    win32::message_box("Peripheroo — Startup Error", &full, true);
    #[cfg(not(target_os = "windows"))]
    eprintln!("Peripheroo startup error: {full}");
}

fn is_same_origin_url(url: &str, origin: &str) -> bool {
    match url.strip_prefix(origin) {
        Some(rest) => {
            rest.is_empty()
                || rest.starts_with('/')
                || rest.starts_with('?')
                || rest.starts_with('#')
        }
        None => false,
    }
}

fn is_allowed_nav_url(url: &str, origin: &str) -> bool {
    url == "about:blank"
        || is_same_origin_url(url, origin)
        || url
            .strip_prefix("blob:")
            .is_some_and(|inner| is_same_origin_url(inner, origin))
        || url.starts_with("data:")
}

fn is_allowed_download_url(url: &str, origin: &str) -> bool {
    is_same_origin_url(url, origin)
        || url
            .strip_prefix("blob:")
            .is_some_and(|inner| is_same_origin_url(inner, origin))
        || url.starts_with("data:")
}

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

struct ServerHandle {
    origin: String,
    url: String,
    shutdown_tx: oneshot::Sender<()>,
    done_rx: mpsc::Receiver<()>,
}

fn start_embedded_server(socd_svc: Arc<SocdService>) -> Result<ServerHandle> {
    let (tx, rx) = mpsc::channel::<Result<(String, String)>>();
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let (done_tx, done_rx) = mpsc::channel::<()>();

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
                    let _ = done_tx.send(());
                    return;
                }
            };
            rt.block_on(async move {
                let mut bound = None;
                let mut attempts = Vec::new();
                for port in PREFERRED_PORTS {
                    match tokio::net::TcpListener::bind(("127.0.0.1", port)).await {
                        Ok(l) => {
                            bound = Some(l);
                            break;
                        }
                        Err(e) => attempts.push(format!("{port}: {e}")),
                    }
                }
                let listener = match bound {
                    Some(l) => l,
                    None => match tokio::net::TcpListener::bind(("127.0.0.1", 0)).await {
                        Ok(l) => l,
                        Err(e) => {
                            let _ = tx.send(Err(anyhow::anyhow!(
                                "failed to bind loopback API port (tried [{}], ephemeral: {e})",
                                attempts.join("; ")
                            )));
                            let _ = done_tx.send(());
                            return;
                        }
                    },
                };
                let addr = match listener.local_addr() {
                    Ok(a) => a,
                    Err(e) => {
                        let _ = tx.send(Err(anyhow::anyhow!("local_addr: {e}")));
                        let _ = done_tx.send(());
                        return;
                    }
                };
                let origin = format!("http://{addr}");
                let url = format!("{origin}/");
                let _ = tx.send(Ok((origin, url)));
                if let Err(e) = eyooso_web::serve_listener_with_socd(listener, socd_svc, async move {
                    let _ = shutdown_rx.await;
                })
                .await
                {
                    log_error(&format!("embedded api server error: {e:#}"));
                }
                let _ = done_tx.send(());
            });
        })
        .context("spawn embedded api thread")?;

    let (origin, url) = rx.recv().context("embedded api startup channel closed")??;
    Ok(ServerHandle {
        origin,
        url,
        shutdown_tx,
        done_rx,
    })
}

fn run() -> Result<()> {
    let start_in_background = std::env::args().any(|a| a == "--background");

    #[cfg(target_os = "windows")]
    let _instance = match win32::acquire_single_instance() {
        Some(guard) => guard,
        None => {
            if !start_in_background && !tray::imp::notify_existing_instance() {
                win32::message_box(
                    "Peripheroo",
                    "Peripheroo is already running.\nCheck the system tray or taskbar.",
                    false,
                );
            }
            return Ok(());
        }
    };

    let socd_svc = Arc::new(SocdService::new());
    if start_in_background {
        if let Err(e) = socd_svc.enable_saved() {
            log_error(&format!("background SOCD startup failed: {e:#}"));
        }
    }

    let server = start_embedded_server(Arc::clone(&socd_svc))?;

    #[cfg(target_os = "windows")]
    let event_loop = EventLoopBuilder::<tray::imp::TrayEvent>::with_user_event().build();
    #[cfg(not(target_os = "windows"))]
    let event_loop = EventLoopBuilder::<()>::with_user_event().build();

    let window = WindowBuilder::new()
        .with_title(APP_TITLE)
        .with_inner_size(LogicalSize::new(1380.0, 860.0))
        .with_min_inner_size(LogicalSize::new(920.0, 640.0))
        .with_visible(!start_in_background)
        .with_window_icon(build_app_icon())
        .build(&event_loop)
        .context("create Peripheroo window")?;

    #[cfg(target_os = "windows")]
    let tray = tray::imp::TrayHandle::start(event_loop.create_proxy(), Arc::clone(&socd_svc));

    let nav_origin = server.origin.clone();
    let dl_origin = server.origin.clone();

    let mut web_context = WebContext::new(webview_data_dir());
    let _webview = WebViewBuilder::with_web_context(&mut web_context)
        .with_initialization_script(NATIVE_INIT_SCRIPT)
        .with_url(&server.url)
        .with_background_color((236, 236, 230, 255))
        .with_clipboard(true)
        .with_devtools(cfg!(debug_assertions))
        .with_navigation_handler(move |nav_url| is_allowed_nav_url(&nav_url, &nav_origin))
        .with_download_started_handler(move |dl_url, path| {
            if !is_allowed_download_url(&dl_url, &dl_origin) {
                log_error(&format!("blocked unexpected download url: {dl_url}"));
                return false;
            }
            if let Some(parent) = path.parent() {
                if !parent.as_os_str().is_empty() {
                    let _ = std::fs::create_dir_all(parent);
                }
            }
            true
        })
        .with_download_completed_handler(|dl_url, path, success| {
            if !success {
                log_error(&format!(
                    "download failed: url={dl_url} path={}",
                    path.map(|p| p.display().to_string())
                        .unwrap_or_else(|| "<none>".into())
                ));
            }
        })
        .build(&window)
        .context("create Peripheroo WebView2 host (ensure Microsoft Edge WebView2 Runtime is installed)")?;

    let mut shutdown_tx = Some(server.shutdown_tx);
    let mut done_rx = Some(server.done_rx);
    #[cfg(target_os = "windows")]
    let mut tray = tray;
    let mut shown_tray_tip = false;

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                #[cfg(target_os = "windows")]
                {
                    use eyooso_web::CloseBehavior;
                    if tray.is_some() {
                        let hide_to_tray = match socd_svc.close_behavior() {
                            CloseBehavior::Tray => true,
                            CloseBehavior::Quit => false,
                            CloseBehavior::Ask => match win32::ask_close_behavior() {
                                Some(true) => {
                                    let _ = socd_svc.set_preferences(
                                        Some(true),
                                        None,
                                        Some(CloseBehavior::Tray),
                                    );
                                    true
                                }
                                Some(false) => {
                                    let _ = socd_svc.set_preferences(
                                        Some(false),
                                        None,
                                        Some(CloseBehavior::Quit),
                                    );
                                    false
                                }
                                None => return,
                            },
                        };
                        if hide_to_tray {
                            window.set_visible(false);
                            if let Some(t) = tray.as_ref() {
                                if !shown_tray_tip {
                                    shown_tray_tip = true;
                                    let msg = if socd_svc.status().enabled {
                                        "Minimized to system tray — Snap Tap (SOCD) stays active. Right-click the tray icon to toggle or quit."
                                    } else {
                                        "Minimized to system tray. Click the tray icon to reopen or right-click to quit."
                                    };
                                    t.show_balloon("Peripheroo", msg);
                                } else {
                                    t.update_tooltip();
                                }
                            }
                            return;
                        }
                    }
                }
                let _ = socd_svc.stop();
                #[cfg(target_os = "windows")]
                drop(tray.take());
                if let Some(tx) = shutdown_tx.take() {
                    let _ = tx.send(());
                }
                if let Some(rx) = done_rx.take() {
                    let _ = rx.recv_timeout(Duration::from_millis(500));
                }
                *control_flow = ControlFlow::Exit;
            }
            #[cfg(target_os = "windows")]
            Event::UserEvent(tray_ev) => match tray_ev {
                tray::imp::TrayEvent::ShowWindow => {
                    window.set_visible(true);
                    window.set_minimized(false);
                    window.set_focus();
                }
                tray::imp::TrayEvent::ToggleSocd => {
                    if let Err(e) = socd_svc.toggle_saved() {
                        if let Some(t) = tray.as_ref() {
                            t.show_balloon("Peripheroo SOCD", &format!("{e:#}"));
                        }
                    } else if let Some(t) = tray.as_ref() {
                        t.update_tooltip();
                    }
                }
                tray::imp::TrayEvent::Quit => {
                    let _ = socd_svc.stop();
                    drop(tray.take());
                    if let Some(tx) = shutdown_tx.take() {
                        let _ = tx.send(());
                    }
                    if let Some(rx) = done_rx.take() {
                        let _ = rx.recv_timeout(Duration::from_millis(500));
                    }
                    *control_flow = ControlFlow::Exit;
                }
            },
            _ => {}
        }
    });
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            report_fatal_error(&format!("{e:#}"));
            ExitCode::FAILURE
        }
    }
}
