//! Universal SOCD / Null-Movement engine for Peripheroo.
//!
//! Works on ANY connected keyboard (including E-YOOSO Hz-61 / `7153_AUSXHERGB`)
//! using a Windows `WH_KEYBOARD_LL` scan-code hook inspired by
//! `Qiasfah/Null-Movement-Script` (AutoHotkey v2), with zero external runtime
//! dependencies and an emergency kill switch (`Ctrl+Alt+Pause`).

pub mod config;
pub mod engine;
pub mod keys;

#[cfg(target_os = "windows")]
mod win_hook;

use anyhow::Result;
pub use config::{
    config_path, is_autostart_enabled, load_config, resolve_desktop_exe, save_config,
    set_autostart, CloseBehavior, SavedSocdConfig,
};
pub use engine::{resolve_pairs, ResolvedPair, SocdEngine, SocdMode, SocdPairConfig};
pub use keys::{resolve_key, supported_labels, ScanKey};
use serde::Serialize;
use std::sync::Mutex;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SocdStatus {
    pub supported: bool,
    pub enabled: bool,
    pub kill_triggered: bool,
    pub kill_hotkey: &'static str,
    pub active_pairs: Vec<SocdPairConfig>,
    pub saved_pairs: Vec<SocdPairConfig>,
    pub keep_in_background: bool,
    pub close_behavior: CloseBehavior,
    pub start_with_windows: bool,
    pub autostart_available: bool,
    pub config_path: Option<String>,
    pub last_error: Option<String>,
}

struct Inner {
    #[cfg(target_os = "windows")]
    hook: Option<win_hook::HookHandle>,
    active_pairs: Vec<SocdPairConfig>,
    prefs: SavedSocdConfig,
    kill_triggered: bool,
    last_error: Option<String>,
}

pub struct SocdService {
    inner: Mutex<Inner>,
}

impl Default for SocdService {
    fn default() -> Self {
        Self::new()
    }
}

impl SocdService {
    pub fn new() -> Self {
        let mut prefs = load_config();
        prefs.start_with_windows = is_autostart_enabled();
        Self {
            inner: Mutex::new(Inner {
                #[cfg(target_os = "windows")]
                hook: None,
                active_pairs: Vec::new(),
                prefs,
                kill_triggered: false,
                last_error: None,
            }),
        }
    }

    pub fn keep_in_background(&self) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .prefs
            .keep_in_background
    }

    pub fn close_behavior(&self) -> CloseBehavior {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .prefs
            .close_behavior
    }

    /// Enable saved pairs from `%LOCALAPPDATA%\Peripheroo\socd.json` (used by
    /// `peripheroo.exe --background`). Falls back cleanly if no pairs exist.
    pub fn enable_saved(&self) -> Result<SocdStatus> {
        let pairs = self
            .inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .prefs
            .pairs
            .clone();
        if pairs.iter().any(|p| p.enabled) {
            self.apply(true, pairs)
        } else {
            Ok(self.status())
        }
    }

    /// Toggle SOCD on/off using active or saved pairs (for the system tray menu).
    pub fn toggle_saved(&self) -> Result<SocdStatus> {
        let (is_on, pairs) = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            #[cfg(target_os = "windows")]
            let is_on = inner.hook.as_ref().is_some_and(|h| h.is_alive());
            #[cfg(not(target_os = "windows"))]
            let is_on = false;
            (is_on, inner.prefs.pairs.clone())
        };
        if is_on {
            Ok(self.stop())
        } else {
            if !pairs.iter().any(|p| p.enabled) {
                anyhow::bail!("no saved SOCD pairs configured yet — open Peripheroo to add pairs");
            }
            self.apply(true, pairs)
        }
    }

    pub fn set_preferences(
        &self,
        keep_in_background: Option<bool>,
        start_with_windows: Option<bool>,
        close_behavior: Option<CloseBehavior>,
    ) -> Result<SocdStatus> {
        if let Some(auto) = start_with_windows {
            if auto {
                let exe = resolve_desktop_exe().ok_or_else(|| {
                    anyhow::anyhow!(
                        "peripheroo.exe not found next to this server — use Peripheroo desktop app or Export AHK v2"
                    )
                })?;
                set_autostart(true, &exe)?;
            } else {
                // Best-effort delete even if exe moved.
                let fallback = std::env::current_exe().unwrap_or_default();
                set_autostart(false, &fallback)?;
            }
        }
        {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(cb) = close_behavior {
                inner.prefs.close_behavior = cb;
                inner.prefs.keep_in_background = cb != CloseBehavior::Quit;
            }
            if let Some(k) = keep_in_background {
                inner.prefs.keep_in_background = k;
                if close_behavior.is_none() {
                    inner.prefs.close_behavior = if k {
                        CloseBehavior::Tray
                    } else {
                        CloseBehavior::Quit
                    };
                }
            }
            if let Some(auto) = start_with_windows {
                inner.prefs.start_with_windows = auto;
            }
            let _ = save_config(&inner.prefs);
        }
        Ok(self.status())
    }

    pub fn status(&self) -> SocdStatus {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let autostart_available = resolve_desktop_exe().is_some();
        let cfg_path = config_path().map(|p| p.display().to_string());
        #[cfg(target_os = "windows")]
        {
            let dead_killed = match inner.hook.as_mut() {
                Some(h) if !h.is_alive() => {
                    let killed = h.was_killed();
                    h.stop();
                    Some(killed)
                }
                _ => None,
            };
            if let Some(killed) = dead_killed {
                if killed {
                    inner.kill_triggered = true;
                }
                inner.hook = None;
            }
            let enabled = inner.hook.is_some();
            SocdStatus {
                supported: true,
                enabled,
                kill_triggered: inner.kill_triggered,
                kill_hotkey: "Ctrl+Alt+Pause",
                active_pairs: if enabled {
                    inner.active_pairs.clone()
                } else {
                    Vec::new()
                },
                saved_pairs: inner.prefs.pairs.clone(),
                keep_in_background: inner.prefs.keep_in_background,
                close_behavior: inner.prefs.close_behavior,
                start_with_windows: is_autostart_enabled(),
                autostart_available,
                config_path: cfg_path,
                last_error: inner.last_error.clone(),
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = &mut inner;
            SocdStatus {
                supported: false,
                enabled: false,
                kill_triggered: false,
                kill_hotkey: "Ctrl+Alt+Pause",
                active_pairs: Vec::new(),
                saved_pairs: inner.prefs.pairs.clone(),
                keep_in_background: inner.prefs.keep_in_background,
                close_behavior: inner.prefs.close_behavior,
                start_with_windows: false,
                autostart_available: false,
                config_path: cfg_path,
                last_error: Some("Universal SOCD OS hook is Windows-only".into()),
            }
        }
    }

    pub fn apply(&self, enabled: bool, pairs: Vec<SocdPairConfig>) -> Result<SocdStatus> {
        let resolved = resolve_pairs(&pairs)?;
        let active_cfgs: Vec<SocdPairConfig> = resolved
            .iter()
            .map(|r| SocdPairConfig {
                a: r.a_label.into(),
                b: r.b_label.into(),
                mode: r.mode,
                enabled: true,
            })
            .collect();

        // Persist the user's configured pairs (including disabled ones) so
        // `--background` and the tray toggle work even after restarting.
        {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.prefs.pairs = pairs.clone();
            let _ = save_config(&inner.prefs);
        }

        #[cfg(target_os = "windows")]
        {
            {
                let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(mut old) = inner.hook.take() {
                    old.stop();
                }
                win_hook::reset_kill_flag();
                inner.kill_triggered = false;

                if !enabled || resolved.is_empty() {
                    inner.active_pairs.clear();
                    inner.last_error = None;
                } else {
                    match win_hook::HookHandle::start(&resolved) {
                        Ok(h) => {
                            inner.hook = Some(h);
                            inner.active_pairs = active_cfgs;
                            inner.last_error = None;
                        }
                        Err(e) => {
                            inner.active_pairs.clear();
                            inner.last_error = Some(format!("{e:#}"));
                            return Err(e);
                        }
                    }
                }
            }
            Ok(self.status())
        }

        #[cfg(not(target_os = "windows"))]
        {
            let _ = (enabled, active_cfgs);
            anyhow::bail!("Universal SOCD OS hook is Windows-only")
        }
    }

    pub fn stop(&self) -> SocdStatus {
        {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            #[cfg(target_os = "windows")]
            {
                if let Some(mut old) = inner.hook.take() {
                    old.stop();
                }
                win_hook::reset_kill_flag();
            }
            inner.active_pairs.clear();
            inner.kill_triggered = false;
            inner.last_error = None;
        }
        self.status()
    }
}

/// Generate a standalone AutoHotkey v2 script matching `Qiasfah/Null-Movement-Script`
/// using scan codes for multi-layout keyboard support.
pub fn generate_ahk_v2(pairs: &[SocdPairConfig]) -> Result<String> {
    let resolved = resolve_pairs(pairs)?;
    let mut s = String::new();
    s.push_str("; Peripheroo — Universal Null Movement / SOCD Script (AutoHotkey v2)\n");
    s.push_str("; Inspired by https://github.com/Qiasfah/Null-Movement-Script\n");
    s.push_str("; Emergency exit: Ctrl+Alt+Pause\n\n");
    s.push_str("#Requires AutoHotkey v2\n");
    s.push_str("#SingleInstance force\n");
    s.push_str("#MaxThreads 1\n");
    s.push_str("#MaxThreadsBuffer 1\n");
    s.push_str("Persistent true\n");
    s.push_str("ListLines False\n");
    s.push_str("KeyHistory 0\n");
    s.push_str("ProcessSetPriority \"High\"\n");
    s.push_str("A_MaxHotkeysPerInterval := 99000000\n");
    s.push_str("A_HotkeyInterval := 0\n\n");
    s.push_str("^!Pause::ExitApp\n\n");

    for (i, p) in resolved.iter().enumerate() {
        let a_sc = p.a_key.ahk_code();
        let b_sc = p.b_key.ahk_code();
        let va = format!("p{i}_a");
        let vb = format!("p{i}_b");
        s.push_str(&format!(
            "; Pair {}: {} ({a_sc}) <-> {} ({b_sc}) [mode: {}]\n",
            i + 1,
            p.a_label,
            p.b_label,
            p.mode.as_str()
        ));
        s.push_str(&format!(
            "global {va}_held := 0, {vb}_held := 0, {va}_out := 0, {vb}_out := 0\n"
        ));

        match p.mode {
            SocdMode::Last => {
                s.push_str(&format!(
                    "*${a_sc}::\n{{\n    global\n    {va}_held := 1\n    if {vb}_out\n    {{\n        {vb}_out := 0\n        SendInput \"{{Blind}}{{{b_sc} up}}\"\n    }}\n    {va}_out := 1\n    SendInput \"{{Blind}}{{{a_sc} down}}\"\n}}\n"
                ));
                s.push_str(&format!(
                    "*${a_sc} up::\n{{\n    global\n    {va}_held := 0\n    if {va}_out\n    {{\n        {va}_out := 0\n        SendInput \"{{Blind}}{{{a_sc} up}}\"\n    }}\n    if {vb}_held && !{vb}_out\n    {{\n        {vb}_out := 1\n        SendInput \"{{Blind}}{{{b_sc} down}}\"\n    }}\n}}\n"
                ));
                s.push_str(&format!(
                    "*${b_sc}::\n{{\n    global\n    {vb}_held := 1\n    if {va}_out\n    {{\n        {va}_out := 0\n        SendInput \"{{Blind}}{{{a_sc} up}}\"\n    }}\n    {vb}_out := 1\n    SendInput \"{{Blind}}{{{b_sc} down}}\"\n}}\n"
                ));
                s.push_str(&format!(
                    "*${b_sc} up::\n{{\n    global\n    {vb}_held := 0\n    if {vb}_out\n    {{\n        {vb}_out := 0\n        SendInput \"{{Blind}}{{{b_sc} up}}\"\n    }}\n    if {va}_held && !{va}_out\n    {{\n        {va}_out := 1\n        SendInput \"{{Blind}}{{{a_sc} down}}\"\n    }}\n}}\n\n"
                ));
            }
            SocdMode::Neutral => {
                s.push_str(&format!(
                    "*${a_sc}::\n{{\n    global\n    {va}_held := 1\n    if {vb}_held\n    {{\n        if {vb}_out\n        {{\n            {vb}_out := 0\n            SendInput \"{{Blind}}{{{b_sc} up}}\"\n        }}\n    }}\n    else if !{va}_out\n    {{\n        {va}_out := 1\n        SendInput \"{{Blind}}{{{a_sc} down}}\"\n    }}\n}}\n"
                ));
                s.push_str(&format!(
                    "*${a_sc} up::\n{{\n    global\n    {va}_held := 0\n    if {va}_out\n    {{\n        {va}_out := 0\n        SendInput \"{{Blind}}{{{a_sc} up}}\"\n    }}\n    if {vb}_held && !{vb}_out\n    {{\n        {vb}_out := 1\n        SendInput \"{{Blind}}{{{b_sc} down}}\"\n    }}\n}}\n"
                ));
                s.push_str(&format!(
                    "*${b_sc}::\n{{\n    global\n    {vb}_held := 1\n    if {va}_held\n    {{\n        if {va}_out\n        {{\n            {va}_out := 0\n            SendInput \"{{Blind}}{{{a_sc} up}}\"\n        }}\n    }}\n    else if !{vb}_out\n    {{\n        {vb}_out := 1\n        SendInput \"{{Blind}}{{{b_sc} down}}\"\n    }}\n}}\n"
                ));
                s.push_str(&format!(
                    "*${b_sc} up::\n{{\n    global\n    {vb}_held := 0\n    if {vb}_out\n    {{\n        {vb}_out := 0\n        SendInput \"{{Blind}}{{{b_sc} up}}\"\n    }}\n    if {va}_held && !{va}_out\n    {{\n        {va}_out := 1\n        SendInput \"{{Blind}}{{{a_sc} down}}\"\n    }}\n}}\n\n"
                ));
            }
            SocdMode::KeyA => {
                s.push_str(&format!(
                    "*${a_sc}::\n{{\n    global\n    {va}_held := 1\n    if {vb}_out\n    {{\n        {vb}_out := 0\n        SendInput \"{{Blind}}{{{b_sc} up}}\"\n    }}\n    {va}_out := 1\n    SendInput \"{{Blind}}{{{a_sc} down}}\"\n}}\n"
                ));
                s.push_str(&format!(
                    "*${a_sc} up::\n{{\n    global\n    {va}_held := 0\n    if {va}_out\n    {{\n        {va}_out := 0\n        SendInput \"{{Blind}}{{{a_sc} up}}\"\n    }}\n    if {vb}_held && !{vb}_out\n    {{\n        {vb}_out := 1\n        SendInput \"{{Blind}}{{{b_sc} down}}\"\n    }}\n}}\n"
                ));
                s.push_str(&format!(
                    "*${b_sc}::\n{{\n    global\n    {vb}_held := 1\n    if !{va}_held && !{vb}_out\n    {{\n        {vb}_out := 1\n        SendInput \"{{Blind}}{{{b_sc} down}}\"\n    }}\n}}\n"
                ));
                s.push_str(&format!(
                    "*${b_sc} up::\n{{\n    global\n    {vb}_held := 0\n    if {vb}_out\n    {{\n        {vb}_out := 0\n        SendInput \"{{Blind}}{{{b_sc} up}}\"\n    }}\n}}\n\n"
                ));
            }
            SocdMode::KeyB => {
                s.push_str(&format!(
                    "*${a_sc}::\n{{\n    global\n    {va}_held := 1\n    if !{vb}_held && !{va}_out\n    {{\n        {va}_out := 1\n        SendInput \"{{Blind}}{{{a_sc} down}}\"\n    }}\n}}\n"
                ));
                s.push_str(&format!(
                    "*${a_sc} up::\n{{\n    global\n    {va}_held := 0\n    if {va}_out\n    {{\n        {va}_out := 0\n        SendInput \"{{Blind}}{{{a_sc} up}}\"\n    }}\n}}\n"
                ));
                s.push_str(&format!(
                    "*${b_sc}::\n{{\n    global\n    {vb}_held := 1\n    if {va}_out\n    {{\n        {va}_out := 0\n        SendInput \"{{Blind}}{{{a_sc} up}}\"\n    }}\n    {vb}_out := 1\n    SendInput \"{{Blind}}{{{b_sc} down}}\"\n}}\n"
                ));
                s.push_str(&format!(
                    "*${b_sc} up::\n{{\n    global\n    {vb}_held := 0\n    if {vb}_out\n    {{\n        {vb}_out := 0\n        SendInput \"{{Blind}}{{{b_sc} up}}\"\n    }}\n    if {va}_held && !{va}_out\n    {{\n        {va}_out := 1\n        SendInput \"{{Blind}}{{{a_sc} down}}\"\n    }}\n}}\n\n"
                ));
            }
        }
    }

    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ahk_export_contains_scancodes_and_kill_hotkey() {
        let script = generate_ahk_v2(&[
            SocdPairConfig { a: "A".into(), b: "D".into(), mode: SocdMode::Last, enabled: true },
            SocdPairConfig { a: "W".into(), b: "S".into(), mode: SocdMode::Last, enabled: true },
        ])
        .unwrap();
        assert!(script.contains("#Requires AutoHotkey v2"));
        assert!(script.contains("SC01E"));
        assert!(script.contains("SC020"));
        assert!(script.contains("SC011"));
        assert!(script.contains("SC01F"));
        assert!(script.contains("^!Pause::ExitApp"));
        assert!(script.contains("SendInput"));
    }

    #[test]
    fn ahk_export_uses_extended_scancodes_for_arrows() {
        let script = generate_ahk_v2(&[SocdPairConfig {
            a: "LEFT".into(),
            b: "RIGHT".into(),
            mode: SocdMode::Neutral,
            enabled: true,
        }])
        .unwrap();
        assert!(script.contains("SC14B"));
        assert!(script.contains("SC14D"));
    }
}
