//! LEOBOG Gm3 (PAW3311 / `3311-2`) USB HID Feature-Report protocol driver.
//!
//! Reverse-engineered 2026-12-26 from `C:\Program Files (x86)\LEOBOG\Gm3\OemDrv.exe`
//! (`CDevG5MS`, `FillGeneral` @ `0x00497960`, `SyncCfg` @ `0x00495580`) and
//! confirmed via live Frida capture (`HidD_SetFeature` / `HidD_GetFeature`).
//!
//! Transport:
//! - VID/PID: `258A:0138` (wireless dongle) / `258A:0136` (wired)
//! - Interface: `MI_01&Col07` (vendor feature-report collection)
//! - Packet size: 520 bytes (`0x208`), Report ID `0x09` (`Fw = 25`)
//! - Header: `[0x09, checksum, cmd, flag, 0x01, seq_or_off, len_lo, len_hi, payload...]`
//! - Checksum: `buf[1] = sum(buf[2..520]) & 0xFF` (verified bit-exact on `GF#3`, `SF#5`).

use anyhow::{bail, Context, Result};
use eyooso_hid::{list_matching, DeviceInfo, OpenDevice};
use serde::{Deserialize, Serialize};
use std::thread::sleep;
use std::time::Duration;

pub const REPORT_ID: u8 = 0x09;
pub const REPORT_LEN: usize = 520;
pub const HEADER_LEN: usize = 8;
pub const CONFIG_LEN: usize = 400; // 0x0190

pub const SUPPORTED_MOUSE_DEVICES: &[(u16, u16, &str)] = &[
    (0x258A, 0x0138, "LEOBOG Gm3 Wireless"),
    (0x258A, 0x0136, "LEOBOG Gm3 Wired"),
];

pub const CMD_WRITE_KEYMAP: u8 = 0x01;
pub const CMD_WRITE_MACRO: u8 = 0x03;
pub const CMD_WRITE_CONFIG: u8 = 0x04;
pub const CMD_READ_PSD: u8 = 0x05;
pub const CMD_RESET: u8 = 0x06;
pub const CMD_PING: u8 = 0x07;
pub const CMD_READ_BATTERY: u8 = 0x09;
pub const CMD_WRITE_ONBOARD: u8 = 0x0A;
pub const CMD_SYNC_TIME: u8 = 0x0B;
pub const CMD_READ_KEYMAP: u8 = 0x41;
pub const CMD_READ_MACRO: u8 = 0x43;
pub const CMD_READ_CONFIG: u8 = 0x44;
pub const CMD_READ_ONBOARD: u8 = 0x4A;

pub const POLLING_RATES_HZ: &[u16] = &[125, 250, 500, 1000];
pub const DEBOUNCE_UI_MS: &[u8] = &[2, 4, 6, 8, 10, 12];
pub const DEBOUNCE_HW: &[u8] = &[1, 2, 3, 4, 5, 6];

pub const LED_MODE_NAMES: &[&str] = &[
    "Colorful Streaming",
    "Steady",
    "Breathing",
    "Colorful Tail",
    "Neon",
    "Colorful Steady",
    "Flicker",
    "Stars Twinkle",
    "Wave",
    "LED OFF",
];

/// Compute the Gm3 report checksum: `sum(buf[2..]) & 0xFF`.
pub fn checksum(buf: &[u8]) -> u8 {
    let mut sum: u32 = 0;
    for &b in buf.iter().skip(2) {
        sum = sum.wrapping_add(b as u32);
    }
    (sum & 0xFF) as u8
}

/// Build a 520-byte feature report packet with valid checksum.
pub fn build_packet(cmd: u8, flag: u8, seq: u8, total_len: u16, payload: &[u8]) -> [u8; REPORT_LEN] {
    let mut buf = [0u8; REPORT_LEN];
    buf[0] = REPORT_ID;
    buf[2] = cmd;
    buf[3] = flag;
    buf[4] = 0x01;
    buf[5] = seq;
    let le = total_len.to_le_bytes();
    buf[6] = le[0];
    buf[7] = le[1];
    let n = payload.len().min(REPORT_LEN - HEADER_LEN);
    buf[HEADER_LEN..HEADER_LEN + n].copy_from_slice(&payload[..n]);
    buf[1] = checksum(&buf);
    buf
}

/// Verify checksum and command echo of a received 520-byte feature report.
pub fn verify_response(buf: &[u8], expected_cmd: u8) -> Result<&[u8]> {
    if buf.len() < HEADER_LEN {
        bail!("Gm3 response too short: {} bytes", buf.len());
    }
    if buf[0] != REPORT_ID {
        bail!("Gm3 unexpected report id 0x{:02x}", buf[0]);
    }
    if buf[2] != expected_cmd {
        bail!(
            "Gm3 command mismatch: expected 0x{expected_cmd:02x}, got 0x{:02x}",
            buf[2]
        );
    }
    let full_sum = checksum(buf);
    let hdr_sum = checksum(&buf[..HEADER_LEN]);
    if buf[1] != full_sum && buf[1] != hdr_sum {
        bail!(
            "Gm3 checksum mismatch on cmd 0x{expected_cmd:02x}: hdr=0x{:02x} full=0x{full_sum:02x} hsum=0x{hdr_sum:02x}",
            buf[1]
        );
    }
    Ok(&buf[HEADER_LEN..])
}

/// Convert raw PAW3311 DPI register value to DPI (`(raw + 1) * 100`).
pub fn raw_to_dpi(raw: u16) -> u16 {
    raw.saturating_add(1).saturating_mul(100)
}

/// Convert DPI (100..=12000, step 100) to raw PAW3311 value.
pub fn dpi_to_raw(dpi: u16) -> u16 {
    let clamped = dpi.clamp(100, 12000);
    (clamped / 100).saturating_sub(1)
}

pub fn polling_code_to_hz(code: u8) -> u16 {
    match code & 0x0F {
        1 => 125,
        2 => 250,
        3 => 500,
        4 => 1000,
        _ => 1000,
    }
}

pub fn hz_to_polling_code(hz: u16) -> Result<u8> {
    match hz {
        125 => Ok(1),
        250 => Ok(2),
        500 => Ok(3),
        1000 => Ok(4),
        _ => bail!("unsupported Gm3 polling rate {hz} Hz (expected 125, 250, 500, or 1000)"),
    }
}

pub fn debounce_hw_to_ms(hw: u8) -> u8 {
    for (i, &h) in DEBOUNCE_HW.iter().enumerate() {
        if h == (hw & 0x0F) {
            return DEBOUNCE_UI_MS[i];
        }
    }
    (hw & 0x0F).saturating_mul(2).max(2)
}

pub fn debounce_ms_to_hw(ms: u8) -> Result<u8> {
    for (i, &ui) in DEBOUNCE_UI_MS.iter().enumerate() {
        if ui == ms {
            return Ok(DEBOUNCE_HW[i]);
        }
    }
    bail!("unsupported Gm3 debounce {ms} ms (expected 2, 4, 6, 8, 10, or 12)")
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Gm3DpiStage {
    pub x: u16,
    pub y: u16,
    /// Hex RGB string like `#ff0000`.
    pub color: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Gm3LedOption {
    pub mode_id: u8,
    pub name: String,
    pub brightness: u8,
    pub speed: u8,
    pub colorful: bool,
    pub flags: u8,
    pub colors: Vec<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Gm3Config {
    pub magic: u8,
    pub sensor_id: u8,
    pub polling_hz: u16,
    /// 0-based active DPI stage index (`0..stage_count`).
    pub active_stage: u8,
    pub stage_count: u8,
    pub lod_code: u8,
    pub debounce_ms: u8,
    pub sleep_min: u8,
    pub led_mode: u8,
    pub stages: Vec<Gm3DpiStage>,
    pub led_options: Vec<Gm3LedOption>,
    /// Preserved raw 400-byte config block for lossless round-trip writes.
    #[serde(skip)]
    pub raw: [u8; CONFIG_LEN],
}

fn rgb_to_hex(r: u8, g: u8, b: u8) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

fn parse_hex_rgb(s: &str) -> Result<[u8; 3]> {
    let t = s.trim().trim_start_matches('#');
    if t.len() != 6 {
        bail!("color must be #RRGGBB (got {s:?})");
    }
    let r = u8::from_str_radix(&t[0..2], 16).context("red hex")?;
    let g = u8::from_str_radix(&t[2..4], 16).context("green hex")?;
    let b = u8::from_str_radix(&t[4..6], 16).context("blue hex")?;
    Ok([r, g, b])
}

impl Gm3Config {
    /// Parse a raw 400-byte `0x44` config payload (short payloads are zero-padded).
    pub fn from_raw(slice: &[u8]) -> Result<Self> {
        let mut raw = [0u8; CONFIG_LEN];
        let n = slice.len().min(CONFIG_LEN);
        raw[..n].copy_from_slice(&slice[..n]);
        if raw[0] != 0x64 {
            bail!("unexpected Gm3 config magic 0x{:02x} (expected 0x64)", raw[0]);
        }
        let sensor_id = raw[1] & 0x1F;
        let polling_hz = polling_code_to_hz(raw[2]);
        let stage_count = (raw[3] & 0x0F).clamp(1, 9);
        let active_1based = (raw[3] >> 4).clamp(1, stage_count);
        let active_stage = active_1based - 1;
        let lod_code = raw[4] & 0x0F;
        let debounce_ms = debounce_hw_to_ms(raw[5]);
        let sleep_min = raw[74];
        let led_mode = raw[77];

        let mut stages = Vec::with_capacity(stage_count as usize);
        for i in 0..stage_count as usize {
            let x_raw = u16::from_le_bytes([raw[7 + i * 2], raw[8 + i * 2]]);
            let y_raw = u16::from_le_bytes([raw[27 + i * 2], raw[28 + i * 2]]);
            let c_off = 47 + i * 3;
            let color = rgb_to_hex(raw[c_off], raw[c_off + 1], raw[c_off + 2]);
            stages.push(Gm3DpiStage {
                x: raw_to_dpi(x_raw),
                y: raw_to_dpi(y_raw),
                color,
            });
        }

        let mut led_options = Vec::new();
        for idx in 0..LED_MODE_NAMES.len() {
            let off = 78 + idx * 26;
            if off + 26 > CONFIG_LEN {
                break;
            }
            let b0 = raw[off];
            let b1 = raw[off + 1];
            let mut colors = Vec::with_capacity(7);
            for c in 0..7 {
                let co = off + 2 + c * 3;
                colors.push(rgb_to_hex(raw[co], raw[co + 1], raw[co + 2]));
            }
            led_options.push(Gm3LedOption {
                mode_id: idx as u8,
                name: LED_MODE_NAMES[idx].to_string(),
                brightness: (b0 >> 4) & 0x0F,
                speed: b0 & 0x0F,
                colorful: (b1 & 0x80) != 0,
                flags: b1 & 0x7F,
                colors,
            });
        }

        Ok(Self {
            magic: raw[0],
            sensor_id,
            polling_hz,
            active_stage,
            stage_count,
            lod_code,
            debounce_ms,
            sleep_min,
            led_mode,
            stages,
            led_options,
            raw,
        })
    }

    /// Encode edited fields back into a 400-byte config block, preserving all
    /// unknown/reserved bytes verbatim from `raw`.
    pub fn to_raw_patched(&self, patch: &Gm3ConfigPatch) -> Result<[u8; CONFIG_LEN]> {
        let mut out = self.raw;
        out[0] = 0x64;

        if let Some(hz) = patch.polling_hz {
            let code = hz_to_polling_code(hz)?;
            out[2] = (out[2] & 0xF0) | (code & 0x0F);
        }
        if let Some(ms) = patch.debounce_ms {
            let hw = debounce_ms_to_hw(ms)?;
            out[5] = (out[5] & 0xF0) | (hw & 0x0F);
        }
        if let Some(lod) = patch.lod_code {
            out[4] = (out[4] & 0xF0) | (lod & 0x0F);
        }
        if let Some(sleep_min) = patch.sleep_min {
            out[74] = sleep_min.clamp(1, 60);
        }
        if let Some(mode) = patch.led_mode {
            out[77] = mode;
        }

        let mut count = self.stage_count.clamp(1, 9);
        if let Some(stages) = &patch.stages {
            if stages.is_empty() || stages.len() > 6 {
                bail!("Gm3 supports 1..=6 DPI stages (got {})", stages.len());
            }
            count = stages.len() as u8;
            // Clear slots 0..9 X/Y/color cleanly first.
            for i in 0..10 {
                out[7 + i * 2] = 0;
                out[8 + i * 2] = 0;
                out[27 + i * 2] = 0;
                out[28 + i * 2] = 0;
            }
            for i in 0..9 {
                out[47 + i * 3] = 0;
                out[48 + i * 3] = 0;
                out[49 + i * 3] = 0;
            }
            for (i, st) in stages.iter().enumerate() {
                let rx = dpi_to_raw(st.x).to_le_bytes();
                let ry = dpi_to_raw(st.y).to_le_bytes();
                out[7 + i * 2] = rx[0];
                out[8 + i * 2] = rx[1];
                out[27 + i * 2] = ry[0];
                out[28 + i * 2] = ry[1];
                let rgb = parse_hex_rgb(&st.color)?;
                out[47 + i * 3] = rgb[0];
                out[48 + i * 3] = rgb[1];
                out[49 + i * 3] = rgb[2];
            }
        }

        let active_0based = patch
            .active_stage
            .unwrap_or(self.active_stage)
            .min(count.saturating_sub(1));
        out[3] = ((active_0based + 1) << 4) | (count & 0x0F);

        if let Some(opts) = &patch.led_options {
            for opt in opts {
                if (opt.mode_id as usize) >= LED_MODE_NAMES.len() {
                    continue;
                }
                let off = 78 + (opt.mode_id as usize) * 26;
                if off + 26 > CONFIG_LEN {
                    continue;
                }
                let bri = opt.brightness.min(15);
                let spd = opt.speed.min(15);
                out[off] = (bri << 4) | spd;
                let keep_flags = out[off + 1] & 0x7F;
                out[off + 1] = (if opt.colorful { 0x80 } else { 0x00 }) | (opt.flags & 0x7F).max(keep_flags);
                for (c, hex) in opt.colors.iter().take(7).enumerate() {
                    let rgb = parse_hex_rgb(hex)?;
                    let co = off + 2 + c * 3;
                    out[co] = rgb[0];
                    out[co + 1] = rgb[1];
                    out[co + 2] = rgb[2];
                }
            }
        }
        Ok(out)
    }
}

#[derive(Debug, Default, Clone, Deserialize)]
pub struct Gm3ConfigPatch {
    pub polling_hz: Option<u16>,
    pub active_stage: Option<u8>,
    pub debounce_ms: Option<u8>,
    pub lod_code: Option<u8>,
    pub sleep_min: Option<u8>,
    pub led_mode: Option<u8>,
    pub stages: Option<Vec<Gm3DpiStage>>,
    pub led_options: Option<Vec<Gm3LedOption>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Gm3DeviceSummary {
    pub path: String,
    pub vid: String,
    pub pid: String,
    pub wireless: bool,
    pub online: bool,
    pub psd: Vec<u8>,
    pub battery_pct: u8,
}

/// Enumerate all HID interfaces belonging to a connected LEOBOG Gm3.
pub fn list_gm3_interfaces() -> Result<Vec<DeviceInfo>> {
    list_matching(SUPPORTED_MOUSE_DEVICES)
}

/// Find the Gm3 vendor config interface (`MI_01&Col07`).
pub fn find_gm3_config_path() -> Result<(String, u16, u16)> {
    let devs = list_gm3_interfaces()?;
    if devs.is_empty() {
        bail!("no LEOBOG Gm3 mouse found (expected 258A:0138 wireless or 258A:0136 wired)");
    }
    if let Some(col7) = devs
        .iter()
        .find(|d| d.path.to_ascii_lowercase().contains("col07"))
    {
        return Ok((col7.path.clone(), col7.vid, col7.pid));
    }
    if let Some(vendor) = devs.iter().find(|d| d.usage_page >= 0xFF00) {
        return Ok((vendor.path.clone(), vendor.vid, vendor.pid));
    }
    bail!(
        "LEOBOG Gm3 found, but MI_01&Col07 config interface missing (interfaces: {})",
        devs.iter()
            .map(|d| format!("if={} up={:04X}:{:04X}", d.interface, d.usage_page, d.usage))
            .collect::<Vec<_>>()
            .join(", ")
    )
}

/// Transport abstraction for unit-testing Gm3 exchanges without hardware.
pub trait Gm3Transport {
    fn send_feature(&self, data: &[u8]) -> Result<()>;
    fn get_feature(&self, report_id: u8, len: usize) -> Result<Vec<u8>>;
}

impl Gm3Transport for OpenDevice {
    fn send_feature(&self, data: &[u8]) -> Result<()> {
        OpenDevice::send_feature_report(self, data)
    }
    fn get_feature(&self, report_id: u8, len: usize) -> Result<Vec<u8>> {
        OpenDevice::get_feature_report(self, report_id, len)
    }
}

fn xfer(t: &dyn Gm3Transport, cmd: u8, flag: u8, seq: u8, len: u16, payload: &[u8]) -> Result<Vec<u8>> {
    let req = build_packet(cmd, flag, seq, len, payload);
    t.send_feature(&req).with_context(|| format!("Gm3 SetFeature cmd=0x{cmd:02x}"))?;
    sleep(Duration::from_millis(25));
    let mut last_err = None;
    for _ in 0..3 {
        match t.get_feature(REPORT_ID, REPORT_LEN) {
            Ok(resp) => match verify_response(&resp, cmd) {
                Ok(p) => {
                    let take = (len as usize).min(p.len());
                    return Ok(p[..take].to_vec());
                }
                Err(e) => {
                    last_err = Some(e);
                    sleep(Duration::from_millis(30));
                }
            },
            Err(e) => {
                last_err = Some(e);
                sleep(Duration::from_millis(30));
            }
        }
    }
    Err(last_err.unwrap_or_else(|| anyhow::anyhow!("Gm3 GetFeature failed cmd=0x{cmd:02x}")))
}

/// Ping / online check (`0x07`). Returns `true` when mouse replies `0x01`.
pub fn ping(t: &dyn Gm3Transport) -> Result<bool> {
    let p = xfer(t, CMD_PING, 0, 0, 1, &[])?;
    Ok(p.first().copied().unwrap_or(0) != 0)
}

/// Query 6-byte hardware/model PSD (`0x05`, e.g. `[4, 0, 0, 0, 0, 0x23]` for `3311-2`).
pub fn get_psd(t: &dyn Gm3Transport) -> Result<Vec<u8>> {
    xfer(t, CMD_READ_PSD, 1, 0, 6, &[])
}

/// Query live battery percentage (`0x09`, `0..=100`).
pub fn get_battery(t: &dyn Gm3Transport) -> Result<u8> {
    let p = xfer(t, CMD_READ_BATTERY, 1, 0, 1, &[])?;
    Ok(p.first().copied().unwrap_or(0))
}

/// Read the full 400-byte configuration block (`0x44`).
pub fn get_config_raw(t: &dyn Gm3Transport) -> Result<[u8; CONFIG_LEN]> {
    let mut out = [0u8; CONFIG_LEN];
    let p = xfer(t, CMD_READ_CONFIG, 0, 0, CONFIG_LEN as u16, &[])?;
    let n = p.len().min(CONFIG_LEN);
    out[..n].copy_from_slice(&p[..n]);
    Ok(out)
}

/// Read and decode the full configuration block (`0x44`).
pub fn get_config(t: &dyn Gm3Transport) -> Result<Gm3Config> {
    let raw = get_config_raw(t)?;
    Gm3Config::from_raw(&raw)
}

/// Write a full 400-byte configuration block (`0x04`).
pub fn set_config_raw(t: &dyn Gm3Transport, raw: &[u8; CONFIG_LEN]) -> Result<()> {
    let req = build_packet(CMD_WRITE_CONFIG, 0, 0, CONFIG_LEN as u16, raw);
    t.send_feature(&req).context("Gm3 SetLED/Config (0x04)")?;
    sleep(Duration::from_millis(60));
    Ok(())
}

/// Read raw button keymap (`0x41`, 10 buttons × 4 bytes = 40 bytes default).
pub fn get_keymap_raw(t: &dyn Gm3Transport, len: u16) -> Result<Vec<u8>> {
    xfer(t, CMD_READ_KEYMAP, 1, 0, len, &[])
}

/// Write raw button keymap (`0x01`).
pub fn set_keymap_raw(t: &dyn Gm3Transport, payload: &[u8]) -> Result<()> {
    let req = build_packet(CMD_WRITE_KEYMAP, 1, 0, payload.len() as u16, payload);
    t.send_feature(&req).context("Gm3 SetKeymap (0x01)")?;
    sleep(Duration::from_millis(50));
    Ok(())
}

/// Read raw onboard macro blob (`0x43`).
pub fn get_macro_raw(t: &dyn Gm3Transport, len: u16) -> Result<Vec<u8>> {
    xfer(t, CMD_READ_MACRO, 0, 0, len, &[])
}

/// Write raw onboard macro blob (`0x03`).
pub fn set_macro_raw(t: &dyn Gm3Transport, payload: &[u8]) -> Result<()> {
    let req = build_packet(CMD_WRITE_MACRO, 0, 0, payload.len() as u16, payload);
    t.send_feature(&req).context("Gm3 SetMacro (0x03)")?;
    sleep(Duration::from_millis(60));
    Ok(())
}

/// Factory reset the mouse (`0x06`).
pub fn reset_device(t: &dyn Gm3Transport) -> Result<()> {
    let req = build_packet(CMD_RESET, 0, 0, 0, &[]);
    t.send_feature(&req).context("Gm3 Reset (0x06)")?;
    sleep(Duration::from_millis(120));
    Ok(())
}

/// Sync wall-clock time (`0x0B`), matching captured `SF#5` payload shape.
pub fn sync_time_payload(year: u16, month: u8, day: u8, hour: u8, min: u8, sec: u8, dow: u8) -> [u8; 14] {
    let yr = year.to_le_bytes();
    [0x3c, 0x00, 0x00, yr[0], yr[1], month, day, hour, min, sec, dow, 0x08, 0x80, 0x2e]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex_bytes(s: &str) -> Vec<u8> {
        let mut out = Vec::with_capacity(s.len() / 2);
        for i in (0..s.len()).step_by(2) {
            out.push(u8::from_str_radix(&s[i..i + 2], 16).unwrap());
        }
        out
    }

    #[test]
    fn checksum_matches_captured_frida_frames() {
        // SF#1 ping
        let sf1 = build_packet(CMD_PING, 0, 0, 1, &[]);
        assert_eq!(&sf1[..8], &[0x09, 0x09, 0x07, 0x00, 0x01, 0x00, 0x01, 0x00]);
        // SF#2 psd
        let sf2 = build_packet(CMD_READ_PSD, 1, 0, 6, &[]);
        assert_eq!(&sf2[..8], &[0x09, 0x0d, 0x05, 0x01, 0x01, 0x00, 0x06, 0x00]);
        // SF#3 read config 400B
        let sf3 = build_packet(CMD_READ_CONFIG, 0, 0, 400, &[]);
        assert_eq!(&sf3[..8], &[0x09, 0xd6, 0x44, 0x00, 0x01, 0x00, 0x90, 0x01]);
        // SF#4 battery
        let sf4 = build_packet(CMD_READ_BATTERY, 1, 0, 1, &[]);
        assert_eq!(&sf4[..8], &[0x09, 0x0c, 0x09, 0x01, 0x01, 0x00, 0x01, 0x00]);
        // SF#5 sync time (2026-12-26 18:57:23 dow=6)
        let pl = sync_time_payload(2026, 12, 26, 18, 57, 23, 6);
        let sf5 = build_packet(CMD_SYNC_TIME, 0, 0, 14, &pl);
        assert_eq!(sf5[1], 0x8b);
    }

    #[test]
    fn parse_live_gf3_config_and_patch_roundtrip() {
        let hex = "09994400010090016418041600010007000b0017002f0047007700000000000000000007000b0017002f00470077000000000000000000ff000000ff000000ffff00ffffff0000ffff00000000000000000005005b004401ff000000ff000000ffffff0000ffffff00ffffffffffffff4401ff000000ff000000ffffff0000ffffff00ffffffffffffff4401ff00ffff0000ff4000ffff0000ff0000ffffff00ffffffff44070000ffff0000ff400000ff00ffff0000ffffff00ffffffff4401ff0000ff4000ffff0000ff0000ffff0000ffff00ffffffff4401ff0000ff4000ffff0000ff0000ffff0000ffff00ffffffff44010000ffff000000ff0000ffffff00ffff4000ffff00ffffff4401ff0000ff4000ffff0000ff0000ffff0000ffff00ffffffff4401ff0000ff4000ffff0000ff0000ffff0000ffff00ffffffff4401ff0000ff4000ffff0000ff0000ffff0000ffff00ffffffff4401ff0000ff4000ffff0000ff0000ffff0000ffff00ffffffff00";
        let bytes = hex_bytes(hex);
        let payload = verify_response(&bytes, CMD_READ_CONFIG).unwrap();
        let cfg = Gm3Config::from_raw(payload).unwrap();
        assert_eq!(cfg.sensor_id, 0x18);
        assert_eq!(cfg.polling_hz, 1000);
        assert_eq!(cfg.active_stage, 0);
        assert_eq!(cfg.stage_count, 6);
        assert_eq!(cfg.debounce_ms, 2);
        assert_eq!(cfg.sleep_min, 5);
        assert_eq!(cfg.led_mode, 0);
        assert_eq!(cfg.stages.len(), 6);
        assert_eq!(cfg.stages[0].x, 800);
        assert_eq!(cfg.stages[1].x, 1200);
        assert_eq!(cfg.stages[5].x, 12000);
        assert_eq!(cfg.stages[0].color, "#ff0000");
        assert_eq!(cfg.stages[5].color, "#00ffff");

        // No-op patch preserves raw block byte-for-byte.
        let same = cfg.to_raw_patched(&Gm3ConfigPatch::default()).unwrap();
        assert_eq!(same, cfg.raw);

        // Patching stage 2 DPI & debounce leaves unknown byte 76 (0x5b) intact.
        let mut stages = cfg.stages.clone();
        stages[1].x = 1400;
        stages[1].y = 1400;
        let patched = cfg
            .to_raw_patched(&Gm3ConfigPatch {
                debounce_ms: Some(4),
                stages: Some(stages),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(patched[5], 2); // 4ms HW=2
        assert_eq!(patched[76], 0x5b); // preserved!
        let back = Gm3Config::from_raw(&patched).unwrap();
        assert_eq!(back.debounce_ms, 4);
        assert_eq!(back.stages[1].x, 1400);
    }

    #[test]
    fn parse_live_ping_psd_battery_gf1_gf2_gf4() {
        let gf1 = hex_bytes("09090700010001000100000000000000");
        assert_eq!(verify_response(&gf1, CMD_PING).unwrap()[0], 1);
        let gf2 = hex_bytes("090d0501010006000400000000230000");
        assert_eq!(&verify_response(&gf2, CMD_READ_PSD).unwrap()[..6], &[4, 0, 0, 0, 0, 0x23]);
        let gf4 = hex_bytes("090c0901010001004c00000000000000");
        assert_eq!(verify_response(&gf4, CMD_READ_BATTERY).unwrap()[0], 76);
    }
}
