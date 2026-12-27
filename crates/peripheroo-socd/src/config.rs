//! Persistent SOCD configuration (`%LOCALAPPDATA%\Peripheroo\socd.json`) and
//! opt-in Windows logon auto-start (`HKCU\...\Run\PeripherooSOCD`).

use crate::engine::SocdPairConfig;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CloseBehavior {
    /// Ask the user on close whether to minimize to the system tray or quit.
    Ask,
    /// Always minimize to the Windows notification tray on close.
    Tray,
    /// Always quit Peripheroo completely on close.
    Quit,
}

impl Default for CloseBehavior {
    fn default() -> Self {
        Self::Ask
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedSocdConfig {
    /// Keep Peripheroo running in the Windows notification tray when closing
    /// the window while SOCD is active (also synced with `close_behavior`).
    #[serde(default = "default_true")]
    pub keep_in_background: bool,
    /// First-time close prompt choice: `ask`, `tray`, or `quit`.
    #[serde(default)]
    pub close_behavior: CloseBehavior,
    /// Mirrors whether `HKCU\...\Run\PeripherooSOCD` auto-start is desired.
    #[serde(default)]
    pub start_with_windows: bool,
    /// Saved opposing key pairs (loaded by `--background` startup and UI).
    #[serde(default)]
    pub pairs: Vec<SocdPairConfig>,
}

impl Default for SavedSocdConfig {
    fn default() -> Self {
        Self {
            keep_in_background: true,
            close_behavior: CloseBehavior::Ask,
            start_with_windows: false,
            pairs: Vec::new(),
        }
    }
}

pub fn config_path() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("Peripheroo").join("socd.json"))
    }
    #[cfg(not(target_os = "windows"))]
    {
        std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".config/peripheroo/socd.json"))
    }
}

pub fn load_config() -> SavedSocdConfig {
    let Some(path) = config_path() else {
        return SavedSocdConfig::default();
    };
    let Ok(text) = std::fs::read_to_string(&path) else {
        return SavedSocdConfig::default();
    };
    serde_json::from_str(&text).unwrap_or_default()
}

pub fn save_config(cfg: &SavedSocdConfig) -> Result<()> {
    let path = config_path().context("could not determine config path")?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("create dir {}", parent.display()))?;
    }
    let body = serde_json::to_string_pretty(cfg).context("serialize socd.json")?;
    std::fs::write(&path, format!("{body}\n"))
        .with_context(|| format!("write {}", path.display()))?;
    Ok(())
}

/// Find `peripheroo.exe` either as the current executable or sibling binary
/// (so `eyooso-web.exe` can toggle desktop auto-start cleanly when placed next
/// to `peripheroo.exe` in `dist\`).
pub fn resolve_desktop_exe() -> Option<PathBuf> {
    let cur = std::env::current_exe().ok()?;
    let name = cur.file_name()?.to_string_lossy().to_ascii_lowercase();
    if name == "peripheroo.exe" {
        return Some(cur);
    }
    let sibling = cur.parent()?.join("peripheroo.exe");
    if sibling.is_file() {
        return Some(sibling);
    }
    None
}

#[cfg(target_os = "windows")]
mod win_reg {
    use anyhow::{bail, Result};
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    const HKEY_CURRENT_USER: isize = 0x8000_0001u32 as i32 as isize;
    const KEY_QUERY_VALUE: u32 = 0x0001;
    const KEY_SET_VALUE: u32 = 0x0002;
    const REG_SZ: u32 = 1;
    const ERROR_SUCCESS: i32 = 0;
    const ERROR_FILE_NOT_FOUND: i32 = 2;

    const RUN_SUBKEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
    const VALUE_NAME: &str = "PeripherooSOCD";

    #[link(name = "advapi32")]
    extern "system" {
        fn RegOpenKeyExW(
            hkey: isize,
            sub_key: *const u16,
            options: u32,
            sam_desired: u32,
            phk_result: *mut isize,
        ) -> i32;
        fn RegQueryValueExW(
            hkey: isize,
            value_name: *const u16,
            reserved: *mut u32,
            value_type: *mut u32,
            data: *mut u8,
            cb_data: *mut u32,
        ) -> i32;
        fn RegSetValueExW(
            hkey: isize,
            value_name: *const u16,
            reserved: u32,
            dw_type: u32,
            lp_data: *const u8,
            cb_data: u32,
        ) -> i32;
        fn RegDeleteValueW(hkey: isize, value_name: *const u16) -> i32;
        fn RegCloseKey(hkey: isize) -> i32;
    }

    fn to_wide(s: &str) -> Vec<u16> {
        std::ffi::OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    pub fn is_autostart_enabled() -> bool {
        let sub = to_wide(RUN_SUBKEY);
        let val = to_wide(VALUE_NAME);
        let mut hkey: isize = 0;
        let rc = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, sub.as_ptr(), 0, KEY_QUERY_VALUE, &mut hkey) };
        if rc != ERROR_SUCCESS || hkey == 0 {
            return false;
        }
        let mut ty: u32 = 0;
        let mut cb: u32 = 0;
        let q = unsafe {
            RegQueryValueExW(
                hkey,
                val.as_ptr(),
                std::ptr::null_mut::<c_void>() as *mut u32,
                &mut ty,
                std::ptr::null_mut(),
                &mut cb,
            )
        };
        unsafe {
            RegCloseKey(hkey);
        }
        q == ERROR_SUCCESS && ty == REG_SZ && cb > 2
    }

    pub fn set_autostart(enabled: bool, exe_path: &Path) -> Result<()> {
        let sub = to_wide(RUN_SUBKEY);
        let val = to_wide(VALUE_NAME);
        let mut hkey: isize = 0;
        let rc = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, sub.as_ptr(), 0, KEY_SET_VALUE, &mut hkey) };
        if rc != ERROR_SUCCESS || hkey == 0 {
            bail!("RegOpenKeyExW(HKCU\\...\\Run) failed (code {rc})");
        }
        let res = if enabled {
            let cmd = format!("\"{}\" --background", exe_path.display());
            let wide = to_wide(&cmd);
            let bytes = (wide.len() * std::mem::size_of::<u16>()) as u32;
            let s = unsafe {
                RegSetValueExW(
                    hkey,
                    val.as_ptr(),
                    0,
                    REG_SZ,
                    wide.as_ptr() as *const u8,
                    bytes,
                )
            };
            if s != ERROR_SUCCESS {
                bail!("RegSetValueExW failed (code {s})");
            }
            Ok(())
        } else {
            let d = unsafe { RegDeleteValueW(hkey, val.as_ptr()) };
            if d != ERROR_SUCCESS && d != ERROR_FILE_NOT_FOUND {
                bail!("RegDeleteValueW failed (code {d})");
            }
            Ok(())
        };
        unsafe {
            RegCloseKey(hkey);
        }
        res
    }
}

pub fn is_autostart_enabled() -> bool {
    #[cfg(target_os = "windows")]
    {
        win_reg::is_autostart_enabled()
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

pub fn set_autostart(enabled: bool, exe_path: &Path) -> Result<()> {
    #[cfg(target_os = "windows")]
    {
        win_reg::set_autostart(enabled, exe_path)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (enabled, exe_path);
        anyhow::bail!("Start with Windows is only supported on Windows")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::SocdMode;

    #[test]
    fn saved_config_roundtrips_json() {
        let cfg = SavedSocdConfig {
            keep_in_background: true,
            close_behavior: CloseBehavior::Tray,
            start_with_windows: true,
            pairs: vec![SocdPairConfig {
                a: "A".into(),
                b: "D".into(),
                mode: SocdMode::Last,
                enabled: true,
            }],
        };
        let s = serde_json::to_string(&cfg).unwrap();
        let back: SavedSocdConfig = serde_json::from_str(&s).unwrap();
        assert_eq!(cfg, back);
    }

    #[test]
    fn saved_config_defaults_gracefully() {
        let back: SavedSocdConfig = serde_json::from_str("{}").unwrap();
        assert!(back.keep_in_background);
        assert_eq!(back.close_behavior, CloseBehavior::Ask);
        assert!(!back.start_with_windows);
        assert!(back.pairs.is_empty());
    }
}
