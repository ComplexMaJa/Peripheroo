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

struct BusyGuard {
    state: Arc<MouseState>,
    active: bool,
}

impl BusyGuard {
    async fn acquire(state: Arc<MouseState>, label: &str) -> Option<Self> {
        if state
            .busy
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return None;
        }
        let guard = Self {
            state,
            active: true,
        };
        *guard.state.op.lock().await = label.to_string();
        Some(guard)
    }

    async fn release(mut self) {
        self.active = false;
        *self.state.op.lock().await = "idle".into();
        self.state.busy.store(false, Ordering::SeqCst);
    }
}

impl Drop for BusyGuard {
    fn drop(&mut self) {
        if self.active {
            if let Ok(mut op) = self.state.op.try_lock() {
                *op = "idle".into();
            }
            self.state.busy.store(false, Ordering::SeqCst);
        }
    }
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

const FULL_KEYMAP_LEN: usize = 40;

fn validate_keymap_req(keymap: &[u8]) -> Result<(), String> {
    if keymap.len() < 20 || keymap.len() % 4 != 0 || keymap.len() > FULL_KEYMAP_LEN {
        return Err("keymap must be 20..=40 bytes (4 bytes per button)".into());
    }
    let has_left_click = keymap
        .chunks_exact(4)
        .any(|c| c[0] == 0x01 && (c[1] == 0x01 || c[1] == 0x11));
    if !has_left_click {
        return Err("At least one button must remain configured as Left Click.".into());
    }
    Ok(())
}

fn merge_keymap_40(existing: &[u8], incoming: &[u8]) -> Result<Vec<u8>, String> {
    if existing.len() != FULL_KEYMAP_LEN {
        return Err(format!(
            "existing keymap must be {FULL_KEYMAP_LEN} bytes (got {})",
            existing.len()
        ));
    }
    validate_keymap_req(incoming)?;
    let mut full = existing.to_vec();
    full[..incoming.len()].copy_from_slice(incoming);
    Ok(full)
}

fn verify_config_patch(
    back: &Gm3Config,
    patched: &[u8; gm3::CONFIG_LEN],
    patch: &Gm3ConfigPatch,
) -> bool {
    if patch.polling_hz.is_some() && (back.raw[2] & 0x0F) != (patched[2] & 0x0F) {
        return false;
    }
    if patch.debounce_ms.is_some() && (back.raw[5] & 0x0F) != (patched[5] & 0x0F) {
        return false;
    }
    if patch.lod_code.is_some() && (back.raw[4] & 0x0F) != (patched[4] & 0x0F) {
        return false;
    }
    if patch.sleep_min.is_some() && back.sleep_min != patched[74] {
        return false;
    }
    if patch.led_mode.is_some() && back.led_mode != patched[77] {
        return false;
    }
    if patch.active_stage.is_some() && (back.raw[3] >> 4) != (patched[3] >> 4) {
        return false;
    }
    if patch.stages.is_some() {
        if back.raw[3] != patched[3] {
            return false;
        }
        let count = (patched[3] & 0x0F) as usize;
        for i in 0..count {
            let xy_off_x = 7 + i * 2;
            let xy_off_y = 27 + i * 2;
            let c_off = 47 + i * 3;
            if back.raw[xy_off_x..xy_off_x + 2] != patched[xy_off_x..xy_off_x + 2]
                || back.raw[xy_off_y..xy_off_y + 2] != patched[xy_off_y..xy_off_y + 2]
                || back.raw[c_off..c_off + 3] != patched[c_off..c_off + 3]
            {
                return false;
            }
        }
    }
    if let Some(opts) = &patch.led_options {
        for opt in opts {
            let off = 78 + (opt.mode_id as usize) * 26;
            if off + 23 > gm3::CONFIG_LEN {
                return false;
            }
            if opt.brightness.is_some() && (back.raw[off] >> 4) != (patched[off] >> 4) {
                return false;
            }
            if opt.speed.is_some() && (back.raw[off] & 0x0F) != (patched[off] & 0x0F) {
                return false;
            }
            if opt.colorful.is_some() && (back.raw[off + 1] & 0x80) != (patched[off + 1] & 0x80) {
                return false;
            }
            if opt.flags.is_some() && (back.raw[off + 1] & 0x7F) != (patched[off + 1] & 0x7F) {
                return false;
            }
            if let Some(colors) = &opt.colors {
                let end = off + 2 + colors.len() * 3;
                if end > off + 23 || back.raw[off + 2..end] != patched[off + 2..end] {
                    return false;
                }
            }
        }
    }
    true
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
    let Some(guard) = BusyGuard::acquire(state.clone(), "connecting mouse").await else {
        let op = state.op.lock().await.clone();
        return busy_json(&op);
    };
    // Drop any previous handle and cached metadata so a failed reconnect leaves no stale state.
    *state.device.lock().await = None;
    *state.info.lock().await = None;
    *state.config.lock().await = None;
    *state.keymap.lock().await = None;

    let res = tokio::task::spawn_blocking(|| {
        let (path, vid, pid) = gm3::find_gm3_config_path()?;
        let dev = OpenDevice::open_path(&path)?;
        let mut warnings = Vec::new();
        let online = match gm3::ping(&dev) {
            Ok(v) => v,
            Err(e) => {
                warnings.push(format!("ping: {e:#}"));
                false
            }
        };
        let psd = match gm3::get_psd(&dev) {
            Ok(v) => v,
            Err(e) => {
                warnings.push(format!("psd: {e:#}"));
                Vec::new()
            }
        };
        let battery_pct = match gm3::get_battery(&dev) {
            Ok(v) => v,
            Err(e) => {
                warnings.push(format!("battery: {e:#}"));
                0
            }
        };
        let cfg = gm3::get_config(&dev)?;
        let keymap = match gm3::get_keymap_raw(&dev, FULL_KEYMAP_LEN as u16) {
            Ok(v) => Some(v),
            Err(e) => {
                warnings.push(format!("keymap: {e:#}"));
                None
            }
        };
        let summary = Gm3DeviceSummary {
            path,
            vid: format!("{vid:04X}"),
            pid: format!("{pid:04X}"),
            wireless: pid == 0x0138,
            online,
            psd,
            battery_pct,
        };
        Ok::<_, anyhow::Error>((dev, summary, cfg, keymap, warnings))
    })
    .await;

    let out = match res {
        Ok(Ok((dev, summary, cfg, keymap, warnings))) => {
            let btns = keymap.as_deref().map(keymap_to_buttons);
            // Publish metadata before the device handle so status() never sees connected=true with empty metadata.
            *state.info.lock().await = Some(summary.clone());
            *state.config.lock().await = Some(cfg.clone());
            *state.keymap.lock().await = keymap;
            *state.device.lock().await = Some(dev);
            Json(json!({
                "ok": true,
                "deviceInfo": summary,
                "config": cfg,
                "buttons": btns,
                "warnings": warnings,
            }))
        }
        Ok(Err(e)) => Json(json!({
            "ok": false,
            "error": format!("{e:#}"),
            "hint": "Wake the LEOBOG Gm3 mouse and close OemDrv.exe if it is actively writing."
        })),
        Err(e) => Json(json!({"ok": false, "error": format!("task: {e}")})),
    };
    guard.release().await;
    out
}

async fn disconnect(State(state): State<Arc<MouseState>>) -> Json<Value> {
    let Some(guard) = BusyGuard::acquire(state.clone(), "disconnecting mouse").await else {
        let op = state.op.lock().await.clone();
        return busy_json(&op);
    };
    *state.device.lock().await = None;
    *state.info.lock().await = None;
    *state.config.lock().await = None;
    *state.keymap.lock().await = None;
    guard.release().await;
    Json(json!({"ok": true}))
}

async fn read(State(state): State<Arc<MouseState>>) -> Json<Value> {
    let Some(guard) = BusyGuard::acquire(state.clone(), "reading mouse").await else {
        let op = state.op.lock().await.clone();
        return busy_json(&op);
    };
    let res = tokio::task::spawn_blocking({
        let state = state.clone();
        move || {
            let guard = state.device.blocking_lock();
            let dev = guard.as_ref().ok_or_else(|| anyhow::anyhow!("mouse not connected"))?;
            let mut warnings = Vec::new();
            let online = match gm3::ping(dev) {
                Ok(v) => Some(v),
                Err(e) => {
                    warnings.push(format!("ping: {e:#}"));
                    None
                }
            };
            let battery_pct = match gm3::get_battery(dev) {
                Ok(v) => Some(v),
                Err(e) => {
                    warnings.push(format!("battery: {e:#}"));
                    None
                }
            };
            let cfg = gm3::get_config(dev)?;
            let keymap = match gm3::get_keymap_raw(dev, FULL_KEYMAP_LEN as u16) {
                Ok(v) => Some(v),
                Err(e) => {
                    warnings.push(format!("keymap: {e:#}"));
                    None
                }
            };
            Ok::<_, anyhow::Error>((online, battery_pct, cfg, keymap, warnings))
        }
    })
    .await;

    let out = match res {
        Ok(Ok((online, battery_pct, cfg, keymap, warnings))) => {
            if let Some(info) = state.info.lock().await.as_mut() {
                if let Some(v) = online {
                    info.online = v;
                }
                if let Some(v) = battery_pct {
                    info.battery_pct = v;
                }
            }
            let info = state.info.lock().await.clone();
            *state.config.lock().await = Some(cfg.clone());
            // Keep previously cached keymap if the auxiliary keymap read transiently failed.
            if let Some(km) = keymap {
                *state.keymap.lock().await = Some(km);
            }
            let btns = state.keymap.lock().await.as_deref().map(keymap_to_buttons);
            Json(json!({
                "ok": true,
                "deviceInfo": info,
                "config": cfg,
                "buttons": btns,
                "warnings": warnings,
            }))
        }
        Ok(Err(e)) => Json(json!({"ok": false, "error": format!("{e:#}")})),
        Err(e) => Json(json!({"ok": false, "error": format!("task: {e}")})),
    };
    guard.release().await;
    out
}

async fn apply_config(
    State(state): State<Arc<MouseState>>,
    Json(patch): Json<Gm3ConfigPatch>,
) -> Json<Value> {
    let Some(guard) = BusyGuard::acquire(state.clone(), "applying mouse config").await else {
        let op = state.op.lock().await.clone();
        return busy_json(&op);
    };
    let res = tokio::task::spawn_blocking({
        let state = state.clone();
        move || {
            let guard = state.device.blocking_lock();
            let dev = guard.as_ref().ok_or_else(|| anyhow::anyhow!("mouse not connected"))?;
            let cur = gm3::get_config(dev)?;
            let patched = cur.to_raw_patched(&patch)?;
            gm3::set_config_raw(dev, &patched)?;
            let back = match gm3::get_config(dev) {
                Ok(b) => b,
                Err(e) => return Ok((None, false, Some(format!("config written, read-back failed: {e:#}")))),
            };
            let verified = verify_config_patch(&back, &patched, &patch);
            Ok::<_, anyhow::Error>((Some(back), verified, None))
        }
    })
    .await;

    let out = match res {
        Ok(Ok((Some(back), verified, None))) => {
            *state.config.lock().await = Some(back.clone());
            Json(json!({"ok": true, "config": back, "verified": verified}))
        }
        Ok(Ok((None, _, Some(err)))) => {
            *state.config.lock().await = None;
            Json(json!({"ok": false, "applied": true, "error": err}))
        }
        Ok(Ok(_)) => Json(json!({"ok": false, "error": "unexpected apply-config state"})),
        Ok(Err(e)) => Json(json!({"ok": false, "error": format!("{e:#}")})),
        Err(e) => Json(json!({"ok": false, "error": format!("task: {e}")})),
    };
    guard.release().await;
    out
}

async fn apply_buttons(
    State(state): State<Arc<MouseState>>,
    Json(req): Json<ButtonsReq>,
) -> Json<Value> {
    if let Err(err) = validate_keymap_req(&req.keymap) {
        return Json(json!({"ok": false, "error": err}));
    }
    let Some(guard) = BusyGuard::acquire(state.clone(), "applying mouse buttons").await else {
        let op = state.op.lock().await.clone();
        return busy_json(&op);
    };
    let incoming = req.keymap;
    let res = tokio::task::spawn_blocking({
        let state = state.clone();
        move || {
            let guard = state.device.blocking_lock();
            let dev = guard.as_ref().ok_or_else(|| anyhow::anyhow!("mouse not connected"))?;
            let payload = if incoming.len() < FULL_KEYMAP_LEN {
                let existing = gm3::get_keymap_raw(dev, FULL_KEYMAP_LEN as u16)?;
                merge_keymap_40(&existing, &incoming).map_err(|e| anyhow::anyhow!(e))?
            } else {
                incoming
            };
            gm3::set_keymap_raw(dev, &payload)?;
            let back = match gm3::get_keymap_raw(dev, FULL_KEYMAP_LEN as u16) {
                Ok(b) => b,
                Err(e) => return Ok((None, false, Some(format!("keymap written, read-back failed: {e:#}")))),
            };
            let verified = back == payload;
            Ok::<_, anyhow::Error>((Some(back), verified, None))
        }
    })
    .await;

    let out = match res {
        Ok(Ok((Some(back), verified, None))) => {
            let btns = keymap_to_buttons(&back);
            *state.keymap.lock().await = Some(back);
            Json(json!({"ok": true, "buttons": btns, "verified": verified}))
        }
        Ok(Ok((None, _, Some(err)))) => {
            *state.keymap.lock().await = None;
            Json(json!({"ok": false, "applied": true, "error": err}))
        }
        Ok(Ok(_)) => Json(json!({"ok": false, "error": "unexpected apply-buttons state"})),
        Ok(Err(e)) => Json(json!({"ok": false, "error": format!("{e:#}")})),
        Err(e) => Json(json!({"ok": false, "error": format!("task: {e}")})),
    };
    guard.release().await;
    out
}

async fn reset(State(state): State<Arc<MouseState>>, Json(req): Json<ConfirmReq>) -> Json<Value> {
    if !req.confirm {
        return Json(json!({"ok": false, "error": "confirm: true required for factory reset"}));
    }
    let Some(guard) = BusyGuard::acquire(state.clone(), "resetting mouse").await else {
        let op = state.op.lock().await.clone();
        return busy_json(&op);
    };
    let res = tokio::task::spawn_blocking({
        let state = state.clone();
        move || {
            let guard = state.device.blocking_lock();
            let dev = guard.as_ref().ok_or_else(|| anyhow::anyhow!("mouse not connected"))?;
            gm3::reset_device(dev)?;
            let mut warnings = Vec::new();
            let battery_pct = match gm3::get_battery(dev) {
                Ok(v) => Some(v),
                Err(e) => {
                    warnings.push(format!("battery: {e:#}"));
                    None
                }
            };
            let cfg = match gm3::get_config(dev) {
                Ok(c) => c,
                Err(e) => {
                    return Ok((None, None, None, warnings, Some(format!("reset sent, read-back failed: {e:#}"))));
                }
            };
            let keymap = match gm3::get_keymap_raw(dev, FULL_KEYMAP_LEN as u16) {
                Ok(v) => Some(v),
                Err(e) => {
                    warnings.push(format!("keymap: {e:#}"));
                    None
                }
            };
            Ok::<_, anyhow::Error>((battery_pct, Some(cfg), keymap, warnings, None))
        }
    })
    .await;

    let out = match res {
        Ok(Ok((battery_pct, Some(cfg), keymap, warnings, None))) => {
            if let Some(info) = state.info.lock().await.as_mut() {
                if let Some(v) = battery_pct {
                    info.battery_pct = v;
                }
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
                "warnings": warnings,
            }))
        }
        Ok(Ok((_, None, _, warnings, Some(err)))) => {
            *state.config.lock().await = None;
            *state.keymap.lock().await = None;
            Json(json!({
                "ok": false,
                "reset": true,
                "error": err,
                "warnings": warnings,
            }))
        }
        Ok(Ok(_)) => Json(json!({"ok": false, "error": "unexpected reset state"})),
        Ok(Err(e)) => Json(json!({"ok": false, "error": format!("{e:#}")})),
        Err(e) => Json(json!({"ok": false, "error": format!("task: {e}")})),
    };
    guard.release().await;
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

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_config() -> Gm3Config {
        let mut raw = [0u8; gm3::CONFIG_LEN];
        raw[0] = 0x64;
        raw[2] = 4; // 1000 Hz
        raw[3] = 0x16; // active=1 (0-based 0), count=6
        raw[4] = 0; // lod 0
        raw[5] = 1; // debounce 2 ms
        raw[74] = 5; // sleep 5 min
        raw[77] = 3; // led mode 3
        for (i, raw_dpi) in [7u16, 11, 23, 47, 71, 119].into_iter().enumerate() {
            let le = raw_dpi.to_le_bytes();
            raw[7 + i * 2] = le[0];
            raw[8 + i * 2] = le[1];
            raw[27 + i * 2] = le[0];
            raw[28 + i * 2] = le[1];
            raw[47 + i * 3] = 0xFF;
        }
        let m3 = 78 + 3 * 26;
        raw[m3] = 0x44;
        raw[m3 + 1] = 0x07;
        for c in 0..7 {
            raw[m3 + 2 + c * 3] = (c as u8) * 16;
            raw[m3 + 3 + c * 3] = 0x20;
            raw[m3 + 4 + c * 3] = 0x40;
        }
        Gm3Config::from_raw(&raw).unwrap()
    }

    #[tokio::test]
    async fn busy_guard_releases_on_drop_and_explicit_release() {
        let state = MouseState::new();
        {
            let g1 = BusyGuard::acquire(state.clone(), "op1").await.unwrap();
            assert!(state.busy.load(Ordering::SeqCst));
            assert!(BusyGuard::acquire(state.clone(), "op2").await.is_none());
            drop(g1);
        }
        assert!(!state.busy.load(Ordering::SeqCst));
        assert_eq!(*state.op.lock().await, "idle");

        let g2 = BusyGuard::acquire(state.clone(), "op3").await.unwrap();
        g2.release().await;
        assert!(!state.busy.load(Ordering::SeqCst));
        assert_eq!(*state.op.lock().await, "idle");
    }

    #[test]
    fn keymap_validation_and_partial_merge_preserve_bytes_20_to_40() {
        let mut km20 = vec![
            0x01, 0x01, 0x01, 0x00,
            0x01, 0x02, 0x01, 0x00,
            0x01, 0x03, 0x01, 0x00,
            0x01, 0x04, 0x01, 0x00,
            0x01, 0x05, 0x01, 0x00,
        ];
        assert!(validate_keymap_req(&km20).is_ok());

        // Alternate Left Click encoding (b1 == 0x11) is accepted.
        km20[1] = 0x11;
        assert!(validate_keymap_req(&km20).is_ok());

        // Missing Left Click rejected.
        km20[0] = 0x08;
        km20[1] = 0xaa;
        assert!(validate_keymap_req(&km20).is_err());

        // Bounds & alignment checks.
        assert!(validate_keymap_req(&vec![0x01; 16]).is_err());
        assert!(validate_keymap_req(&vec![0x01; 22]).is_err());
        assert!(validate_keymap_req(&vec![0x01; 44]).is_err());

        // Merge 20B incoming into 40B existing preserves bytes 20..40 verbatim.
        let mut existing: Vec<u8> = (0..40u8).collect();
        existing[0] = 0x01;
        existing[1] = 0x01;
        let incoming = vec![
            0x01, 0x02, 0x01, 0x00,
            0x01, 0x11, 0x01, 0x00,
            0x01, 0x03, 0x01, 0x00,
            0x01, 0x04, 0x01, 0x00,
            0x01, 0x05, 0x01, 0x00,
        ];
        let merged = merge_keymap_40(&existing, &incoming).unwrap();
        assert_eq!(&merged[..20], incoming.as_slice());
        assert_eq!(&merged[20..40], &existing[20..40]);
        assert!(merge_keymap_40(&[0u8; 20], &incoming).is_err());

        let btns = keymap_to_buttons(&[1, 2, 3, 4, 5, 6, 7]);
        assert_eq!(btns.len(), 1);
        assert_eq!(btns[0]["index"], 1);
    }

    #[test]
    fn led_option_patch_deserializes_without_flags_and_verifies_losslessly() {
        let cfg = sample_config();
        let patch: Gm3ConfigPatch = serde_json::from_value(json!({
            "lod_code": 2,
            "stages": [
                {"x": 800, "y": 800, "color": "FF0000"},
                {"x": 1600, "y": 1600, "color": "#00ff00"}
            ],
            "led_options": [{
                "mode_id": 3,
                "name": "Colorful Tail",
                "brightness": 7,
                "colorful": true,
                "colors": ["#112233"]
            }]
        }))
        .unwrap();
        let patched = cfg.to_raw_patched(&patch).unwrap();
        let mut back_raw = patched;
        // Simulate firmware leaving unrelated unused stage slot 5 untouched.
        back_raw[7 + 5 * 2] = 0x77;
        let back = Gm3Config::from_raw(&back_raw).unwrap();
        assert!(verify_config_patch(&back, &patched, &patch));

        // Verify untouched flags (0x07) and colors[1..7] stayed intact.
        let m3 = 78 + 3 * 26;
        assert_eq!(patched[m3], 0x74);
        assert_eq!(patched[m3 + 1], 0x87);
        assert_eq!(&patched[m3 + 5..m3 + 23], &cfg.raw[m3 + 5..m3 + 23]);

        // Mismatch in LOD, led_options color, or flags is detected.
        let mut bad_lod = back_raw;
        bad_lod[4] = 1;
        assert!(!verify_config_patch(&Gm3Config::from_raw(&bad_lod).unwrap(), &patched, &patch));

        let mut bad_color = back_raw;
        bad_color[m3 + 2] ^= 0x01;
        assert!(!verify_config_patch(&Gm3Config::from_raw(&bad_color).unwrap(), &patched, &patch));

        // Duplicate mode_id checks against final patched value.
        let dup_patch: Gm3ConfigPatch = serde_json::from_value(json!({
            "led_options": [
                {"mode_id": 3, "brightness": 2},
                {"mode_id": 3, "brightness": 8}
            ]
        }))
        .unwrap();
        let dup_patched = cfg.to_raw_patched(&dup_patch).unwrap();
        let dup_back = Gm3Config::from_raw(&dup_patched).unwrap();
        assert!(verify_config_patch(&dup_back, &dup_patched, &dup_patch));
    }
}
