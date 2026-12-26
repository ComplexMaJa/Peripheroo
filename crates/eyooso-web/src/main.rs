//! eyooso-web — local driver console for E-YOOSO magnetic-axis keyboards.
//!
//! Serves the control page on 127.0.0.1:3030 and exposes a JSON API that
//! drives the device through the verified 6x22 matrix sequences in
//! `eyooso-protocol::session`.

use axum::{
    extract::State,
    response::{Html, Json},
    routing::{get, post},
    Router,
};
use eyooso_hid::{find_config_device, list_supported, OpenDevice, SUPPORTED_DEVICES};
use eyooso_protocol::session::{
    self, Trace, KEY_COUNT, MATRIX_COLS, MATRIX_ROWS, MM_MAX, MM_MIN, MM_SAFE_MAX, MM_SAFE_MIN,
};
use eyooso_protocol::{
    find_key_by_id, find_key_by_rc, DeviceSummary, KeyRecord, KEYS_7153_AUSXHERGB,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::sync::Mutex;

struct AppState {
    device: Mutex<Option<OpenDevice>>,
    path: Mutex<Option<String>>,
    device_info: Mutex<Option<DeviceSummary>>,
    session_ready: AtomicBool,
    busy: AtomicBool,
    op: Mutex<String>,
    log: Mutex<Vec<String>>,
}

impl AppState {
    async fn add_log(&self, msg: String) {
        let mut log = self.log.lock().await;
        log.push(msg);
        let len = log.len();
        if len > 300 {
            log.drain(0..len - 300);
        }
    }

    async fn try_start_op(&self, label: &str) -> bool {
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

    async fn end_op(&self) {
        *self.op.lock().await = "idle".into();
        self.busy.store(false, Ordering::SeqCst);
    }
}

fn busy_json(op: &str) -> Json<Value> {
    Json(json!({"ok": false, "busy": true, "error": format!("device busy: {op}")}))
}

fn trace_json(tr: &Trace) -> Value {
    let tail = |v: &Vec<String>| -> Vec<String> {
        let n = 160.min(v.len());
        v[v.len() - n..].to_vec()
    };
    json!({
        "notes": tr.notes,
        "sent": tail(&tr.sent),
        "recv": tail(&tr.recv),
    })
}

fn info_json(info: Option<&DeviceSummary>) -> Value {
    match info {
        Some(i) => json!({
            "identity": i.identity,
            "buildDate": i.build_date,
            "token": i.token,
            "maxTravelMm": i.max_travel_x10.map(|v| v as f32 / 10.0),
            "speed": i.speed,
            "rate": i.rate,
        }),
        None => Value::Null,
    }
}

fn rec_json(row: u8, col: u8, rec: KeyRecord, suspect: bool) -> Value {
    let def = find_key_by_rc(row, col);
    json!({
        "row": row,
        "col": col,
        "key": def.map(|d| d.id),
        "label": def.map(|d| d.label),
        "mode": rec.mode,
        "trigger": rec.trigger_x10 as f32 / 10.0,
        "reset": rec.reset_x10 as f32 / 10.0,
        "rapidTrigger": rec.rapid_trigger(),
        "qtPress": rec.qt_press_x10 as f32 / 10.0,
        "qtRelease": rec.qt_release_x10 as f32 / 10.0,
        "suspect": suspect,
    })
}

// --- Request types ---

#[derive(Deserialize, Clone, Copy)]
struct CellRef {
    row: u8,
    col: u8,
}

#[derive(Deserialize)]
struct ReadKeysReq {
    #[serde(default)]
    cells: Option<Vec<CellRef>>,
    #[serde(default)]
    keys: Option<Vec<u8>>,
    #[serde(default)]
    all: bool,
}

#[derive(Deserialize)]
struct SetKeyReq {
    #[serde(default)]
    row: Option<u8>,
    #[serde(default)]
    col: Option<u8>,
    #[serde(default)]
    key: Option<u8>,
    #[serde(default, alias = "trigger_mm")]
    mm: Option<f32>,
    #[serde(default)]
    reset_mm: Option<f32>,
    #[serde(default)]
    rapid_trigger: Option<bool>,
    #[serde(default)]
    qt_press_mm: Option<f32>,
    #[serde(default)]
    qt_release_mm: Option<f32>,
}

#[derive(Deserialize)]
struct SetKeysReq {
    cells: Vec<CellRef>,
    #[serde(default, alias = "trigger_mm")]
    mm: Option<f32>,
    #[serde(default)]
    reset_mm: Option<f32>,
    #[serde(default)]
    rapid_trigger: Option<bool>,
    #[serde(default)]
    qt_press_mm: Option<f32>,
    #[serde(default)]
    qt_release_mm: Option<f32>,
}

// --- Validation ---

fn valid_cell(row: u8, col: u8) -> Result<(), String> {
    if (row as usize) >= MATRIX_ROWS || (col as usize) >= MATRIX_COLS {
        Err(format!(
            "cell ({row}, {col}) out of range (rows 0..{MATRIX_ROWS}, cols 0..{MATRIX_COLS})"
        ))
    } else {
        Ok(())
    }
}

fn valid_mm(mm: f32, what: &str) -> Result<u8, String> {
    if !(MM_MIN..=MM_MAX).contains(&mm) {
        return Err(format!("{what} must be {MM_MIN}..={MM_MAX}mm (got {mm})"));
    }
    Ok(session::mm_to_x10(mm))
}

fn valid_qt_mm(mm: f32, what: &str) -> Result<u8, String> {
    if !(0.0..=MM_MAX).contains(&mm) {
        return Err(format!("{what} must be 0.0..={MM_MAX}mm (got {mm})"));
    }
    Ok(session::mm_to_x10(mm))
}

fn resolve_target_cell(row: Option<u8>, col: Option<u8>, key: Option<u8>) -> Result<(u8, u8), String> {
    if let (Some(r), Some(c)) = (row, col) {
        valid_cell(r, c)?;
        return Ok((r, c));
    }
    if let Some(id) = key {
        let def = find_key_by_id(id)
            .ok_or_else(|| format!("key id must be 1..={KEY_COUNT} (got {id})"))?;
        return Ok((def.row, def.col));
    }
    Err("provide (row, col) or key id".into())
}

// --- Handlers ---

async fn index() -> Html<&'static str> {
    Html(include_str!("../static/index.html"))
}

async fn layout() -> Json<Value> {
    let keys: Vec<Value> = KEYS_7153_AUSXHERGB
        .iter()
        .map(|k| {
            json!({
                "id": k.id,
                "row": k.row,
                "col": k.col,
                "label": k.label,
                "shift": k.shift,
                "u": k.width_x100 as f32 / 100.0,
                "hidCode": k.hid_code,
            })
        })
        .collect();
    Json(json!({
        "ok": true,
        "model": "7153_AUSXHERGB",
        "matrixRows": MATRIX_ROWS,
        "matrixCols": MATRIX_COLS,
        "keys": keys,
    }))
}

async fn filters() -> Json<Value> {
    Json(json!({
        "filters": SUPPORTED_DEVICES.iter().map(|(v, p, n)| {
            json!({"vendorId": v, "productId": p, "name": n})
        }).collect::<Vec<_>>(),
        "primary": {"vendorId": 0x0416, "productId": 0x7372, "usagePage": 0xff1b},
    }))
}

async fn commands() -> Json<Value> {
    Json(json!({
        "commands": [
            {"id": "0x21", "name": "magnetic axis 6x22 matrix (0x02 open, 0x05 read, 0x00/0x01/0x0c/0x0d write, 0x04/0x08/0x09/0x0a queries)"},
            {"id": "0x0D", "name": "identity / build date"},
            {"id": "0x15", "name": "token request"},
            {"id": "0x0F", "name": "LED stream"},
            {"id": "0x17", "name": "light sync (commit)"},
        ],
        "status": "Full 61-key 6x22 matrix read/write + Rapid Trigger verified against E-YOOSO.exe & live 7153_AUSXHERGB."
    }))
}

async fn status(State(state): State<Arc<AppState>>) -> Json<Value> {
    let connected = state.device.lock().await.is_some();
    let path = state.path.lock().await.clone();
    let info = state.device_info.lock().await.clone();
    let op = state.op.lock().await.clone();
    let log = state.log.lock().await;
    Json(json!({
        "ok": true,
        "connected": connected,
        "devicePath": path,
        "deviceInfo": info_json(info.as_ref()),
        "sessionReady": state.session_ready.load(Ordering::SeqCst),
        "busy": state.busy.load(Ordering::SeqCst),
        "op": op,
        "keyCount": KEY_COUNT,
        "matrixRows": MATRIX_ROWS,
        "matrixCols": MATRIX_COLS,
        "allWritable": true,
        "mmMin": MM_MIN,
        "mmMax": MM_MAX,
        "mmSafeMin": MM_SAFE_MIN,
        "mmSafeMax": MM_SAFE_MAX,
        "logCount": log.len(),
        "lastLog": log.last().cloned(),
    }))
}

async fn devices() -> Json<Value> {
    let result = tokio::task::spawn_blocking(|| {
        let devs = list_supported()?;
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
                    "product": d.product,
                    "isConfig": d.usage_page == 0xFF1B || d.interface == 2,
                })
            })
            .collect();
        Ok::<_, anyhow::Error>(out)
    })
    .await;

    match result {
        Ok(Ok(devs)) => {
            let found = !devs.is_empty();
            Json(json!({"ok": true, "found": found, "devices": devs}))
        }
        Ok(Err(e)) => Json(json!({"ok": false, "error": format!("{e:#}")})),
        Err(e) => Json(json!({"ok": false, "error": format!("task: {e}")})),
    }
}

async fn connect(State(state): State<Arc<AppState>>) -> Json<Value> {
    if !state.try_start_op("connecting").await {
        let op = state.op.lock().await.clone();
        return busy_json(&op);
    }
    let result = tokio::task::spawn_blocking(|| {
        let path = find_config_device()?;
        let dev = OpenDevice::open_path(&path)?;
        dev.set_nonblocking(false)?;
        Ok::<_, anyhow::Error>((path, dev))
    })
    .await;

    match result {
        Ok(Ok((path, dev))) => {
            *state.device.lock().await = Some(dev);
            *state.path.lock().await = Some(path.clone());
            *state.device_info.lock().await = None;
            state.session_ready.store(false, Ordering::SeqCst);
            state.add_log(format!("connected: {path}")).await;
            state.end_op().await;
            Json(json!({"ok": true, "path": path}))
        }
        Ok(Err(e)) => {
            state.add_log(format!("connect failed: {e:#}")).await;
            state.end_op().await;
            Json(json!({
                "ok": false,
                "error": format!("{e:#}"),
                "hint": "Close E-YOOSO first — this driver needs exclusive access to the config interface."
            }))
        }
        Err(e) => {
            state.end_op().await;
            Json(json!({"ok": false, "error": format!("task: {e}")}))
        }
    }
}

async fn disconnect(State(state): State<Arc<AppState>>) -> Json<Value> {
    *state.device.lock().await = None;
    *state.path.lock().await = None;
    *state.device_info.lock().await = None;
    state.session_ready.store(false, Ordering::SeqCst);
    state.add_log("disconnected".into()).await;
    Json(json!({"ok": true}))
}

async fn init_session(State(state): State<Arc<AppState>>) -> Json<Value> {
    if !state.try_start_op("initializing session").await {
        let op = state.op.lock().await.clone();
        return busy_json(&op);
    }
    let result = tokio::task::spawn_blocking({
        let state = state.clone();
        move || {
            let guard = state.device.blocking_lock();
            let dev = guard.as_ref().ok_or_else(|| anyhow::anyhow!("not connected"))?;
            let mut tr = Trace::default();
            let info = session::init_session_info(dev, &mut tr)?;
            Ok::<_, anyhow::Error>((info, trace_json(&tr)))
        }
    })
    .await;

    let out = match result {
        Ok(Ok((info, tr))) => {
            let ij = info_json(Some(&info));
            *state.device_info.lock().await = Some(info);
            state.session_ready.store(true, Ordering::SeqCst);
            state.add_log("session initialized".into()).await;
            Json(json!({"ok": true, "deviceInfo": ij, "trace": tr}))
        }
        Ok(Err(e)) => {
            state.add_log(format!("init error: {e:#}")).await;
            Json(json!({"ok": false, "error": format!("{e:#}")}))
        }
        Err(e) => Json(json!({"ok": false, "error": format!("task: {e}")})),
    };
    state.end_op().await;
    out
}

async fn calibrated(State(state): State<Arc<AppState>>) -> Json<Value> {
    if !state.try_start_op("querying calibration").await {
        let op = state.op.lock().await.clone();
        return busy_json(&op);
    }
    let result = tokio::task::spawn_blocking({
        let state = state.clone();
        move || {
            let guard = state.device.blocking_lock();
            let dev = guard.as_ref().ok_or_else(|| anyhow::anyhow!("not connected"))?;
            if !state.session_ready.load(Ordering::SeqCst) {
                anyhow::bail!("session not initialized — run Init first");
            }
            let mut tr = Trace::default();
            let (st, cells) = session::query_calibrated(dev, &mut tr)?;
            let out: Vec<Value> = cells
                .into_iter()
                .map(|(r, c)| json!({"row": r, "col": c, "label": find_key_by_rc(r, c).map(|k| k.label)}))
                .collect();
            Ok::<_, anyhow::Error>((st, out, trace_json(&tr)))
        }
    })
    .await;
    let out = match result {
        Ok(Ok((st, cells, tr))) => {
            let status_text = match st {
                0 => "calibration successful",
                1 => "calibration running",
                2 => "calibration failed",
                _ => "idle / unknown",
            };
            Json(json!({
                "ok": true,
                "status": st,
                "statusText": status_text,
                "cells": cells,
                "trace": tr
            }))
        }
        Ok(Err(e)) => Json(json!({"ok": false, "error": format!("{e:#}")})),
        Err(e) => Json(json!({"ok": false, "error": format!("task: {e}")})),
    };
    state.end_op().await;
    out
}

async fn read_keys(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ReadKeysReq>,
) -> Json<Value> {
    let targets: Vec<(u8, u8)> = if req.all {
        KEYS_7153_AUSXHERGB.iter().map(|k| (k.row, k.col)).collect()
    } else if let Some(cells) = req.cells {
        let mut v = Vec::with_capacity(cells.len());
        for c in cells {
            if let Err(e) = valid_cell(c.row, c.col) {
                return Json(json!({"ok": false, "error": e}));
            }
            v.push((c.row, c.col));
        }
        v
    } else if let Some(keys) = req.keys {
        let mut v = Vec::with_capacity(keys.len());
        for id in keys {
            let Some(def) = find_key_by_id(id) else {
                return Json(json!({"ok": false, "error": format!("key id must be 1..={KEY_COUNT} (got {id})")}));
            };
            v.push((def.row, def.col));
        }
        v
    } else {
        return Json(json!({"ok": false, "error": "no cells or keys requested"}));
    };

    if targets.is_empty() {
        return Json(json!({"ok": false, "error": "no keys requested"}));
    }
    if !state.try_start_op("reading keys").await {
        let op = state.op.lock().await.clone();
        return busy_json(&op);
    }
    let n = targets.len();
    let result = tokio::task::spawn_blocking({
        let state = state.clone();
        move || {
            let guard = state.device.blocking_lock();
            let dev = guard.as_ref().ok_or_else(|| anyhow::anyhow!("not connected"))?;
            if !state.session_ready.load(Ordering::SeqCst) {
                anyhow::bail!("session not initialized — run Init first");
            }
            let mut tr = Trace::default();
            let mut out = Vec::with_capacity(targets.len());
            let mut errors = 0usize;
            for (row, col) in targets {
                match session::read_cell_checked(dev, row, col, &mut tr) {
                    Ok((rec, suspect)) => out.push(rec_json(row, col, rec, suspect)),
                    Err(e) => {
                        errors += 1;
                        out.push(json!({"row": row, "col": col, "error": format!("{e}")}));
                    }
                }
            }
            Ok::<_, anyhow::Error>((out, errors, trace_json(&tr)))
        }
    })
    .await;

    let out = match result {
        Ok(Ok((keys, errors, tr))) => {
            state
                .add_log(format!("read {n} keys, {errors} error(s)"))
                .await;
            Json(json!({"ok": true, "keys": keys, "errors": errors, "trace": tr}))
        }
        Ok(Err(e)) => {
            state.add_log(format!("read error: {e:#}")).await;
            Json(json!({"ok": false, "error": format!("{e:#}")}))
        }
        Err(e) => Json(json!({"ok": false, "error": format!("task: {e}")})),
    };
    state.end_op().await;
    out
}

async fn set_key(State(state): State<Arc<AppState>>, Json(req): Json<SetKeyReq>) -> Json<Value> {
    let (row, col) = match resolve_target_cell(req.row, req.col, req.key) {
        Ok(rc) => rc,
        Err(e) => return Json(json!({"ok": false, "error": e})),
    };
    let mm = match req.mm {
        Some(v) => v,
        None => return Json(json!({"ok": false, "error": "missing trigger mm"})),
    };
    let trigger = match valid_mm(mm, "trigger") {
        Ok(v) => v,
        Err(e) => return Json(json!({"ok": false, "error": e})),
    };
    let reset = match req.reset_mm {
        Some(rm) => match valid_mm(rm, "reset") {
            Ok(v) => v,
            Err(e) => return Json(json!({"ok": false, "error": e})),
        },
        None => trigger,
    };
    let qt_press_opt = match req.qt_press_mm {
        Some(v) => match valid_qt_mm(v, "qt_press_mm") {
            Ok(x) => Some(x),
            Err(e) => return Json(json!({"ok": false, "error": e})),
        },
        None => None,
    };
    let qt_release_opt = match req.qt_release_mm {
        Some(v) => match valid_qt_mm(v, "qt_release_mm") {
            Ok(x) => Some(x),
            Err(e) => return Json(json!({"ok": false, "error": e})),
        },
        None => None,
    };

    if !state.try_start_op("writing key").await {
        let op = state.op.lock().await.clone();
        return busy_json(&op);
    }
    let req_rt = req.rapid_trigger;
    let result = tokio::task::spawn_blocking({
        let state = state.clone();
        move || {
            let guard = state.device.blocking_lock();
            let dev = guard.as_ref().ok_or_else(|| anyhow::anyhow!("not connected"))?;
            if !state.session_ready.load(Ordering::SeqCst) {
                anyhow::bail!("session not initialized — run Init first");
            }
            let mut tr = Trace::default();
            let cur = session::read_cell(dev, row, col, &mut tr)?;
            let rapid = req_rt.unwrap_or_else(|| cur.rapid_trigger());
            let (qp, qr) = if rapid {
                let p = qt_press_opt.unwrap_or(cur.qt_press_x10);
                let r = qt_release_opt.unwrap_or(if qt_press_opt.is_some() { p } else { cur.qt_release_x10 });
                (p, r)
            } else {
                (0, 0)
            };
            let want = KeyRecord::new(trigger, reset, rapid, qp, qr);
            session::set_cell(dev, row, col, want, &mut tr)?;

            let verified = match session::read_cell_checked(dev, row, col, &mut tr) {
                Ok((back, suspect)) => {
                    let ok = back == want;
                    let mut v = rec_json(row, col, back, suspect);
                    v["verified"] = json!(ok);
                    if !ok {
                        v["expected"] = rec_json(row, col, want, false);
                    }
                    v
                }
                Err(e) => json!({"verified": false, "row": row, "col": col, "error": format!("verification read: {e}")}),
            };
            Ok::<_, anyhow::Error>((verified, trace_json(&tr)))
        }
    })
    .await;

    let out = match result {
        Ok(Ok((v, tr))) => {
            let ok = v.get("verified").and_then(|b| b.as_bool()).unwrap_or(false);
            let label = find_key_by_rc(row, col).map(|k| k.label).unwrap_or("?");
            state
                .add_log(format!(
                    "{label} ({row},{col}) <- {:.1}/{:.1}mm -> verified={ok}",
                    trigger as f32 / 10.0,
                    reset as f32 / 10.0
                ))
                .await;
            Json(json!({"ok": true, "result": v, "trace": tr}))
        }
        Ok(Err(e)) => {
            state.add_log(format!("write error: {e:#}")).await;
            Json(json!({"ok": false, "error": format!("{e:#}")}))
        }
        Err(e) => Json(json!({"ok": false, "error": format!("task: {e}")})),
    };
    state.end_op().await;
    out
}

async fn set_keys(State(state): State<Arc<AppState>>, Json(req): Json<SetKeysReq>) -> Json<Value> {
    if req.cells.is_empty() {
        return Json(json!({"ok": false, "error": "no cells requested"}));
    }
    let mut cells = Vec::with_capacity(req.cells.len());
    for c in &req.cells {
        if let Err(e) = valid_cell(c.row, c.col) {
            return Json(json!({"ok": false, "error": e}));
        }
        cells.push((c.row, c.col));
    }
    let mm = match req.mm {
        Some(v) => v,
        None => return Json(json!({"ok": false, "error": "missing trigger mm"})),
    };
    let trigger = match valid_mm(mm, "trigger") {
        Ok(v) => v,
        Err(e) => return Json(json!({"ok": false, "error": e})),
    };
    let reset = match req.reset_mm {
        Some(rm) => match valid_mm(rm, "reset") {
            Ok(v) => v,
            Err(e) => return Json(json!({"ok": false, "error": e})),
        },
        None => trigger,
    };
    let rapid = req.rapid_trigger.unwrap_or(false);
    let qp = match (rapid, req.qt_press_mm) {
        (true, Some(v)) => match valid_qt_mm(v, "qt_press_mm") {
            Ok(x) => x,
            Err(e) => return Json(json!({"ok": false, "error": e})),
        },
        (true, None) => 1,
        (false, _) => 0,
    };
    let qr = match (rapid, req.qt_release_mm) {
        (true, Some(v)) => match valid_qt_mm(v, "qt_release_mm") {
            Ok(x) => x,
            Err(e) => return Json(json!({"ok": false, "error": e})),
        },
        (true, None) => qp,
        (false, _) => 0,
    };
    let want = KeyRecord::new(trigger, reset, rapid, qp, qr);

    if !state.try_start_op("batch writing keys").await {
        let op = state.op.lock().await.clone();
        return busy_json(&op);
    }
    let result = tokio::task::spawn_blocking({
        let state = state.clone();
        move || {
            let guard = state.device.blocking_lock();
            let dev = guard.as_ref().ok_or_else(|| anyhow::anyhow!("not connected"))?;
            if !state.session_ready.load(Ordering::SeqCst) {
                anyhow::bail!("session not initialized — run Init first");
            }
            let mut tr = Trace::default();
            session::set_cells(dev, &cells, want, &mut tr)?;
            let mut results = Vec::with_capacity(cells.len());
            let mut verified_count = 0usize;
            for (r, c) in &cells {
                match session::read_cell_checked(dev, *r, *c, &mut tr) {
                    Ok((back, suspect)) => {
                        let ok = back == want;
                        if ok {
                            verified_count += 1;
                        }
                        let mut v = rec_json(*r, *c, back, suspect);
                        v["verified"] = json!(ok);
                        results.push(v);
                    }
                    Err(e) => results.push(json!({"row": r, "col": c, "verified": false, "error": format!("{e}")})),
                }
            }
            Ok::<_, anyhow::Error>((results, verified_count, trace_json(&tr)))
        }
    })
    .await;

    let out = match result {
        Ok(Ok((results, verified_count, tr))) => {
            state
                .add_log(format!(
                    "batch write {} keys -> {verified_count} verified",
                    results.len()
                ))
                .await;
            Json(json!({
                "ok": true,
                "verified": verified_count,
                "total": results.len(),
                "results": results,
                "trace": tr,
            }))
        }
        Ok(Err(e)) => {
            state.add_log(format!("batch write error: {e:#}")).await;
            Json(json!({"ok": false, "error": format!("{e:#}")}))
        }
        Err(e) => Json(json!({"ok": false, "error": format!("task: {e}")})),
    };
    state.end_op().await;
    out
}

async fn profile_example() -> Json<Value> {
    let p = eyooso_profile::MagneticProfile::example();
    Json(json!({ "xml": eyooso_profile::to_xml(&p).unwrap_or_default() }))
}

async fn get_log(State(state): State<Arc<AppState>>) -> Json<Value> {
    let log = state.log.lock().await;
    Json(json!({"log": log.clone()}))
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let state = Arc::new(AppState {
        device: Mutex::new(None),
        path: Mutex::new(None),
        device_info: Mutex::new(None),
        session_ready: AtomicBool::new(false),
        busy: AtomicBool::new(false),
        op: Mutex::new("idle".into()),
        log: Mutex::new(Vec::new()),
    });

    let app = Router::new()
        .route("/", get(index))
        .route("/api/layout", get(layout))
        .route("/api/filters", get(filters))
        .route("/api/commands", get(commands))
        .route("/api/status", get(status))
        .route("/api/devices", get(devices))
        .route("/api/log", get(get_log))
        .route("/api/profile-example", get(profile_example))
        .route("/api/connect", post(connect))
        .route("/api/disconnect", post(disconnect))
        .route("/api/init", post(init_session))
        .route("/api/calibrated", get(calibrated))
        .route("/api/read-keys", post(read_keys))
        .route("/api/set-key", post(set_key))
        .route("/api/set-keys", post(set_keys))
        .with_state(state);

    let addr = SocketAddr::from(([127, 0, 0, 1], 3030));
    println!("eyooso-web listening on http://{addr}");
    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, app).await?;
    Ok(())
}
