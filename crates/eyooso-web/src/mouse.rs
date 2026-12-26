//! Axum route handlers for the LEOBOG Gm3 mouse (`258A:0138` / `258A:0136`).

use axum::{
    extract::State,
    response::Json,
    routing::{get, post},
    Router,
};
use eyooso_hid::OpenDevice;
use leobog_gm3::{
    self as gm3, Gm3Config, Gm3ConfigPatch, Gm3DeviceSummary, DEBOUNCE_UI_MS, LED_MODE_NAMES,
    POLLING_RATES_HZ, SUPPORTED_MOUSE_DEVICES,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::sync::Mutex;

pub struct MouseState {
    device: Mutex<Option<OpenDevice>>,
    info: Mutex<Option<Gm3DeviceSummary>>,
    config: Mutex<Option<Gm3Config>>,
    keymap: Mutex<Option<Vec<u8>>>,
    busy: AtomicBool,
    op: Mutex<String>,
}

impl MouseState {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            device: Mutex::new(None),
            info: Mutex::new(None),
            config: Mutex::new(None),
            keymap: Mutex::new(None),
            busy: AtomicBool::new(false),
            op: Mutex::new("idle".into()),
        })
    }

    async fn try_start(&self, label: &str) -> bool {
        if self
            .busy
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return false;
        }
        *self.op.lock().await = label.to_string();
        true
    }

    async fn end(&self) {
        *self.op.lock().await = "idle".into();
        self.busy.store(false, Ordering::SeqCst);
    }
}

fn busy_json(op: &str) -> Json<Value> {
    Json(json!({"ok": false, "busy": true, "error": format!("mouse busy: {op}")}))
}

#[derive(Deserialize)]
struct ConfirmReq {
    #[serde(default)]
    confirm: bool,
}

#[derive(Deserialize)]
struct ButtonsReq {
    keymap: Vec<u8>,
}

fn keymap_to_buttons(raw: &[u8]) -> Vec<Value> {
    let mut out = Vec::new();
    for (idx, chunk) in raw.chunks(4).enumerate() {
        if chunk.len() < 4 {
            break;
        }
        out.push(json!({
            "index": idx + 1,
            "b0": chunk[0],
            "b1": chunk[1],
            "b2": chunk[2],
            "b3": chunk[3],
        }));
    }
    out
}

async fn status(State(state): State<Arc<MouseState>>) -> Json<Value> {
    let connected = state.device.lock().await.is_some();
    let info = state.info.lock().await.clone();
    let config = state.config.lock().await.clone();
    let keymap = state.keymap.lock().await.clone();
    let op = state.op.lock().await.clone();
    Json(json!({
        "ok": true,
        "connected": connected,
        "busy": state.busy.load(Ordering::SeqCst),
        "op": op,
        "deviceInfo": info,
        "config": config,
        "buttons": keymap.as_deref().map(keymap_to_buttons),
        "supportedDevices": SUPPORTED_MOUSE_DEVICES.iter().map(|(v, p, n)| {
            json!({"vid": format!("{v:04X}"), "pid": format!("{p:04X}"), "name": n})
        }).collect::<Vec<_>>(),
        "pollingRates": POLLING_RATES_HZ,
        "debounceOptions": DEBOUNCE_UI_MS,
        "ledModes": LED_MODE_NAMES,
    }))
}

async fn devices() -> Json<Value> {
    let res = tokio::task::spawn_blocking(|| {
        let devs = gm3::list_gm3_interfaces()?;
        let out: Vec<Value> = devs
            .iter()
            .map(|d| {
                json!({
                    "vid": format!("{:04X}", d.vid),
                    "pid": format!("{:04X}", d.pid),
                    "interface": d.interface,
                    "usagePage": format!("{:04X}", d.usage_page),
                    "usage": format!("{:04X}", d.usage),
                    "path": d.path,
                    "isConfig": d.path.to_ascii_lowercase().contains("col07"),
                })
            })
            .collect();
        Ok::<_, anyhow::Error>(out)
    })
    .await;

    match res {
        Ok(Ok(devs)) => Json(json!({"ok": true, "found": !devs.is_empty(), "devices": devs})),
        Ok(Err(e)) => Json(json!({"ok": false, "error": format!("{e:#}")})),
        Err(e) => Json(json!({"ok": false, "error": format!("task: {e}")})),
    }
}

async fn connect(State(state): State<Arc<MouseState>>) -> Json<Value> {
    if !state.try_start("connecting mouse").await {
        return busy_json(&state.op.lock().await);
    }
    let res = tokio::task::spawn_blocking(|| {
        let (path, vid, pid) = gm3::find_gm3_config_path()?;
        let dev = OpenDevice::open_path(&path)?;
        let online = gm3::ping(&dev).unwrap_or(false);
        let psd = gm3::get_psd(&dev).unwrap_or_default();
        let battery_pct = gm3::get_battery(&dev).unwrap_or(0);
        let cfg = gm3::get_config(&dev)?;
        let keymap = gm3::get_keymap_raw(&dev, 40).ok();
        let summary = Gm3DeviceSummary {
            path,
            vid: format!("{vid:04X}"),
            pid: format!("{pid:04X}"),
            wireless: pid == 0x0138,
            online,
            psd,
            battery_pct,
        };
        Ok::<_, anyhow::Error>((dev, summary, cfg, keymap))
    })
    .await;

    let out = match res {
        Ok(Ok((dev, summary, cfg, keymap))) => {
            let btns = keymap.as_deref().map(keymap_to_buttons);
            *state.device.lock().await = Some(dev);
            *state.info.lock().await = Some(summary.clone());
            *state.config.lock().await = Some(cfg.clone());
            *state.keymap.lock().await = keymap;
            Json(json!({
                "ok": true,
                "deviceInfo": summary,
                "config": cfg,
                "buttons": btns,
            }))
        }
        Ok(Err(e)) => Json(json!({
            "ok": false,
            "error": format!("{e:#}"),
            "hint": "Wake the LEOBOG Gm3 mouse and close OemDrv.exe if it is actively writing."
        })),
        Err(e) => Json(json!({"ok": false, "error": format!("task: {e}")})),
    };
    state.end().await;
    out
}

async fn disconnect(State(state): State<Arc<MouseState>>) -> Json<Value> {
    *state.device.lock().await = None;
    *state.info.lock().await = None;
    *state.config.lock().await = None;
    *state.keymap.lock().await = None;
    Json(json!({"ok": true}))
}

async fn read(State(state): State<Arc<MouseState>>) -> Json<Value> {
    if !state.try_start("reading mouse").await {
        return busy_json(&state.op.lock().await);
    }
    let res = tokio::task::spawn_blocking({
        let state = state.clone();
        move || {
            let guard = state.device.blocking_lock();
            let dev = guard.as_ref().ok_or_else(|| anyhow::anyhow!("mouse not connected"))?;
            let online = gm3::ping(dev).unwrap_or(false);
            let battery_pct = gm3::get_battery(dev).unwrap_or(0);
            let cfg = gm3::get_config(dev)?;
            let keymap = gm3::get_keymap_raw(dev, 40).ok();
            Ok::<_, anyhow::Error>((online, battery_pct, cfg, keymap))
        }
    })
    .await;

    let out = match res {
        Ok(Ok((online, battery_pct, cfg, keymap))) => {
            if let Some(info) = state.info.lock().await.as_mut() {
                info.online = online;
                info.battery_pct = battery_pct;
            }
            let info = state.info.lock().await.clone();
            let btns = keymap.as_deref().map(keymap_to_buttons);
            *state.config.lock().await = Some(cfg.clone());
            *state.keymap.lock().await = keymap;
            Json(json!({
                "ok": true,
                "deviceInfo": info,
                "config": cfg,
                "buttons": btns,
            }))
        }
        Ok(Err(e)) => Json(json!({"ok": false, "error": format!("{e:#}")})),
        Err(e) => Json(json!({"ok": false, "error": format!("task: {e}")})),
    };
    state.end().await;
    out
}

async fn apply_config(
    State(state): State<Arc<MouseState>>,
    Json(patch): Json<Gm3ConfigPatch>,
) -> Json<Value> {
    if !state.try_start("applying mouse config").await {
        return busy_json(&state.op.lock().await);
    }
    let res = tokio::task::spawn_blocking({
        let state = state.clone();
        move || {
            let guard = state.device.blocking_lock();
            let dev = guard.as_ref().ok_or_else(|| anyhow::anyhow!("mouse not connected"))?;
            let cur = gm3::get_config(dev)?;
            let patched = cur.to_raw_patched(&patch)?;
            gm3::set_config_raw(dev, &patched)?;
            let back = gm3::get_config(dev)?;
            let mut verified = true;
            if let Some(hz) = patch.polling_hz {
                verified &= back.polling_hz == hz;
            }
            if let Some(ms) = patch.debounce_ms {
                verified &= back.debounce_ms == ms;
            }
            if let Some(act) = patch.active_stage {
                verified &= back.active_stage == act.min(back.stage_count.saturating_sub(1));
            }
            if let Some(stages) = &patch.stages {
                verified &= back.stage_count as usize == stages.len()
                    && back.stages.iter().zip(stages.iter()).all(|(a, b)| {
                        a.x == b.x && a.y == b.y && a.color.eq_ignore_ascii_case(&b.color)
                    });
            }
            if let Some(mode) = patch.led_mode {
                verified &= back.led_mode == mode;
            }
            if let Some(sl) = patch.sleep_min {
                verified &= back.sleep_min == sl;
            }
            Ok::<_, anyhow::Error>((back, verified))
        }
    })
    .await;

    let out = match res {
        Ok(Ok((back, verified))) => {
            *state.config.lock().await = Some(back.clone());
            Json(json!({"ok": true, "config": back, "verified": verified}))
        }
        Ok(Err(e)) => Json(json!({"ok": false, "error": format!("{e:#}")})),
        Err(e) => Json(json!({"ok": false, "error": format!("task: {e}")})),
    };
    state.end().await;
    out
}

async fn apply_buttons(
    State(state): State<Arc<MouseState>>,
    Json(req): Json<ButtonsReq>,
) -> Json<Value> {
    if req.keymap.len() < 20 || req.keymap.len() % 4 != 0 || req.keymap.len() > 40 {
        return Json(json!({"ok": false, "error": "keymap must be 20..=40 bytes (4 bytes per button)"}));
    }
    let has_left_click = req
        .keymap
        .chunks(4)
        .any(|c| c[0] == 0x01 && (c[1] == 0x01 || c[1] == 0x11));
    if !has_left_click {
        return Json(json!({
            "ok": false,
            "error": "At least one button must remain configured as Left Click."
        }));
    }
    if !state.try_start("applying mouse buttons").await {
        return busy_json(&state.op.lock().await);
    }
    let payload = req.keymap;
    let res = tokio::task::spawn_blocking({
        let state = state.clone();
        move || {
            let guard = state.device.blocking_lock();
            let dev = guard.as_ref().ok_or_else(|| anyhow::anyhow!("mouse not connected"))?;
            gm3::set_keymap_raw(dev, &payload)?;
            let back = gm3::get_keymap_raw(dev, payload.len() as u16)?;
            let verified = back == payload;
            Ok::<_, anyhow::Error>((back, verified))
        }
    })
    .await;

    let out = match res {
        Ok(Ok((back, verified))) => {
            let btns = keymap_to_buttons(&back);
            *state.keymap.lock().await = Some(back);
            Json(json!({"ok": true, "buttons": btns, "verified": verified}))
        }
        Ok(Err(e)) => Json(json!({"ok": false, "error": format!("{e:#}")})),
        Err(e) => Json(json!({"ok": false, "error": format!("task: {e}")})),
    };
    state.end().await;
    out
}

async fn reset(State(state): State<Arc<MouseState>>, Json(req): Json<ConfirmReq>) -> Json<Value> {
    if !req.confirm {
        return Json(json!({"ok": false, "error": "confirm: true required for factory reset"}));
    }
    if !state.try_start("resetting mouse").await {
        return busy_json(&state.op.lock().await);
    }
    let res = tokio::task::spawn_blocking({
        let state = state.clone();
        move || {
            let guard = state.device.blocking_lock();
            let dev = guard.as_ref().ok_or_else(|| anyhow::anyhow!("mouse not connected"))?;
            gm3::reset_device(dev)?;
            let battery_pct = gm3::get_battery(dev).unwrap_or(0);
            let cfg = gm3::get_config(dev)?;
            let keymap = gm3::get_keymap_raw(dev, 40).ok();
            Ok::<_, anyhow::Error>((battery_pct, cfg, keymap))
        }
    })
    .await;

    let out = match res {
        Ok(Ok((battery_pct, cfg, keymap))) => {
            if let Some(info) = state.info.lock().await.as_mut() {
                info.battery_pct = battery_pct;
            }
            let btns = keymap.as_deref().map(keymap_to_buttons);
            *state.config.lock().await = Some(cfg.clone());
            *state.keymap.lock().await = keymap;
            Json(json!({"ok": true, "config": cfg, "buttons": btns}))
        }
        Ok(Err(e)) => Json(json!({"ok": false, "error": format!("{e:#}")})),
        Err(e) => Json(json!({"ok": false, "error": format!("task: {e}")})),
    };
    state.end().await;
    out
}

pub fn routes() -> Router {
    let state = MouseState::new();
    Router::new()
        .route("/api/mouse/status", get(status))
        .route("/api/mouse/devices", get(devices))
        .route("/api/mouse/connect", post(connect))
        .route("/api/mouse/disconnect", post(disconnect))
        .route("/api/mouse/read", post(read))
        .route("/api/mouse/apply-config", post(apply_config))
        .route("/api/mouse/apply-buttons", post(apply_buttons))
        .route("/api/mouse/reset", post(reset))
        .with_state(state)
}
