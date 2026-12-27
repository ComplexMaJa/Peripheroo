//! Axum route handlers for Universal SOCD / Null-Movement (`peripheroo-socd`).

use axum::{
    extract::State,
    response::Json,
    routing::{get, post},
    Router,
};
use peripheroo_socd::{
    generate_ahk_v2, supported_labels, CloseBehavior, SocdPairConfig, SocdService, SocdStatus,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;

#[derive(Deserialize)]
struct ApplyReq {
    enabled: bool,
    #[serde(default)]
    pairs: Vec<SocdPairConfig>,
}

#[derive(Deserialize)]
struct PrefsReq {
    #[serde(default, alias = "keep_in_background")]
    keep_in_background: Option<bool>,
    #[serde(default, alias = "start_with_windows")]
    start_with_windows: Option<bool>,
    #[serde(default, alias = "close_behavior")]
    close_behavior: Option<CloseBehavior>,
}

#[derive(Deserialize)]
struct ExportReq {
    #[serde(default)]
    pairs: Vec<SocdPairConfig>,
}

fn status_json(st: SocdStatus, include_keys: bool) -> Json<Value> {
    let mut v = json!({
        "ok": true,
        "supported": st.supported,
        "enabled": st.enabled,
        "killTriggered": st.kill_triggered,
        "killHotkey": st.kill_hotkey,
        "activePairs": st.active_pairs,
        "savedPairs": st.saved_pairs,
        "keepInBackground": st.keep_in_background,
        "closeBehavior": st.close_behavior,
        "startWithWindows": st.start_with_windows,
        "autostartAvailable": st.autostart_available,
        "configPath": st.config_path,
        "lastError": st.last_error,
    });
    if include_keys {
        v["keys"] = json!(supported_labels());
    }
    Json(v)
}

async fn status(State(svc): State<Arc<SocdService>>) -> Json<Value> {
    status_json(svc.status(), true)
}

async fn apply(State(svc): State<Arc<SocdService>>, Json(req): Json<ApplyReq>) -> Json<Value> {
    if req.pairs.len() > 16 {
        return Json(json!({"ok": false, "error": "maximum 16 SOCD pairs supported"}));
    }
    match svc.apply(req.enabled, req.pairs) {
        Ok(st) => status_json(st, false),
        Err(e) => Json(json!({"ok": false, "error": format!("{e:#}")})),
    }
}

async fn preferences(
    State(svc): State<Arc<SocdService>>,
    Json(req): Json<PrefsReq>,
) -> Json<Value> {
    match svc.set_preferences(req.keep_in_background, req.start_with_windows, req.close_behavior) {
        Ok(st) => status_json(st, false),
        Err(e) => Json(json!({"ok": false, "error": format!("{e:#}")})),
    }
}

async fn stop(State(svc): State<Arc<SocdService>>) -> Json<Value> {
    status_json(svc.stop(), false)
}

async fn export_ahk(Json(req): Json<ExportReq>) -> Json<Value> {
    if req.pairs.len() > 16 {
        return Json(json!({"ok": false, "error": "maximum 16 SOCD pairs supported"}));
    }
    match generate_ahk_v2(&req.pairs) {
        Ok(script) => Json(json!({"ok": true, "script": script})),
        Err(e) => Json(json!({"ok": false, "error": format!("{e:#}")})),
    }
}

pub fn routes(svc: Arc<SocdService>) -> Router {
    Router::new()
        .route("/api/socd/status", get(status))
        .route("/api/socd/apply", post(apply))
        .route("/api/socd/preferences", post(preferences))
        .route("/api/socd/stop", post(stop))
        .route("/api/socd/export-ahk", post(export_ahk))
        .with_state(svc)
}
