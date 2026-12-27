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
pub const MAX_PAYLOAD_LEN: usize = REPORT_LEN - HEADER_LEN; // 512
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

#[derive(Debug, Default, Clone, Deserialize, PartialEq, Eq)]
pub struct Gm3LedOptionPatch {
    pub mode_id: u8,
    #[serde(default)]
    pub brightness: Option<u8>,
    #[serde(default)]
    pub speed: Option<u8>,
    #[serde(default)]
    pub colorful: Option<bool>,
    #[serde(default)]
    pub flags: Option<u8>,
    /// Optional prefix of the 7 RGB color slots (`#RRGGBB`); omitted trailing slots stay untouched.
    #[serde(default)]
    pub colors: Option<Vec<String>>,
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
    let trimmed = s.trim();
    let t = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if t.len() != 6 || !t.bytes().all(|b| b.is_ascii_hexdigit()) {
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
    /// unknown/reserved bytes and untouched fields verbatim from `raw`.
    pub fn to_raw_patched(&self, patch: &Gm3ConfigPatch) -> Result<[u8; CONFIG_LEN]> {
        let mut out = self.raw;
        if out[0] != 0x64 {
            bail!("unexpected Gm3 config magic 0x{:02x} (expected 0x64)", out[0]);
        }

        if let Some(hz) = patch.polling_hz {
            let code = hz_to_polling_code(hz)?;
            out[2] = (out[2] & 0xF0) | (code & 0x0F);
        }
        if let Some(ms) = patch.debounce_ms {
            let hw = debounce_ms_to_hw(ms)?;
            out[5] = (out[5] & 0xF0) | (hw & 0x0F);
        }
        if let Some(lod) = patch.lod_code {
            if lod > 2 {
                bail!("unsupported Gm3 LOD code {lod} (expected 0, 1, or 2)");
            }
            out[4] = (out[4] & 0xF0) | (lod & 0x0F);
        }
        if let Some(sleep_min) = patch.sleep_min {
            if !(1..=60).contains(&sleep_min) {
                bail!("unsupported Gm3 sleep timeout {sleep_min} min (expected 1..=60)");
            }
            out[74] = sleep_min;
        }
        if let Some(mode) = patch.led_mode {
            if (mode as usize) >= LED_MODE_NAMES.len() {
                bail!(
                    "unsupported Gm3 LED mode {mode} (expected 0..={})",
                    LED_MODE_NAMES.len() - 1
                );
            }
            out[77] = mode;
        }

        let mut count = self.stage_count.clamp(1, 9);
        if let Some(stages) = &patch.stages {
            if stages.is_empty() || stages.len() > 6 {
                bail!("Gm3 supports 1..=6 DPI stages (got {})", stages.len());
            }
            let mut parsed = Vec::with_capacity(stages.len());
            for (i, st) in stages.iter().enumerate() {
                if !(100..=12000).contains(&st.x) || st.x % 100 != 0 {
                    bail!(
                        "Gm3 DPI stage {} X must be 100..=12000 in steps of 100 (got {})",
                        i + 1,
                        st.x
                    );
                }
                if !(100..=12000).contains(&st.y) || st.y % 100 != 0 {
                    bail!(
                        "Gm3 DPI stage {} Y must be 100..=12000 in steps of 100 (got {})",
                        i + 1,
                        st.y
                    );
                }
                parsed.push((st.x, st.y, parse_hex_rgb(&st.color)?));
            }
            count = parsed.len() as u8;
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
            for (i, (x, y, rgb)) in parsed.into_iter().enumerate() {
                let rx = dpi_to_raw(x).to_le_bytes();
                let ry = dpi_to_raw(y).to_le_bytes();
                out[7 + i * 2] = rx[0];
                out[8 + i * 2] = rx[1];
                out[27 + i * 2] = ry[0];
                out[28 + i * 2] = ry[1];
                out[47 + i * 3] = rgb[0];
                out[48 + i * 3] = rgb[1];
                out[49 + i * 3] = rgb[2];
            }
        }

        if patch.active_stage.is_some() || patch.stages.is_some() {
            let active_0based = match patch.active_stage {
                Some(act) => {
                    if act >= count {
                        bail!(
                            "Gm3 active_stage {act} out of range for {count} DPI stage(s) (expected 0..{count})"
                        );
                    }
                    act
                }
                None => self.active_stage.min(count.saturating_sub(1)),
            };
            out[3] = ((active_0based + 1) << 4) | (count & 0x0F);
        }

        if let Some(opts) = &patch.led_options {
            for opt in opts {
                if (opt.mode_id as usize) >= LED_MODE_NAMES.len() {
                    bail!(
                        "unsupported Gm3 LED option mode_id {} (expected 0..={})",
                        opt.mode_id,
                        LED_MODE_NAMES.len() - 1
                    );
                }
                let off = 78 + (opt.mode_id as usize) * 26;
                if off + 26 > CONFIG_LEN {
                    bail!("Gm3 LED option mode_id {} out of config bounds", opt.mode_id);
                }
                let cur_bri = (out[off] >> 4) & 0x0F;
                let cur_spd = out[off] & 0x0F;
                let bri = match opt.brightness {
                    Some(b) => {
                        if b > 15 {
                            bail!(
                                "Gm3 LED option mode {} brightness must be 0..=15 (got {b})",
                                opt.mode_id
                            );
                        }
                        b
                    }
                    None => cur_bri,
                };
                let spd = match opt.speed {
                    Some(s) => {
                        if s > 15 {
                            bail!(
                                "Gm3 LED option mode {} speed must be 0..=15 (got {s})",
                                opt.mode_id
                            );
                        }
                        s
                    }
                    None => cur_spd,
                };
                out[off] = (bri << 4) | spd;

                let cur_colorful = out[off + 1] & 0x80;
                let cur_flags = out[off + 1] & 0x7F;
                let colorful_bit = match opt.colorful {
                    Some(true) => 0x80,
                    Some(false) => 0x00,
                    None => cur_colorful,
                };
                let flags_bits = match opt.flags {
                    Some(f) => {
                        if f > 0x7F {
                            bail!(
                                "Gm3 LED option mode {} flags must be 0..=127 (got {f})",
                                opt.mode_id
                            );
                        }
                        f
                    }
                    None => cur_flags,
                };
                out[off + 1] = colorful_bit | flags_bits;

                if let Some(colors) = &opt.colors {
                    if colors.len() > 7 {
                        bail!(
                            "Gm3 LED option mode {} supports at most 7 colors (got {})",
                            opt.mode_id,
                            colors.len()
                        );
                    }
                    for (c, hex) in colors.iter().enumerate() {
                        let rgb = parse_hex_rgb(hex)?;
                        let co = off + 2 + c * 3;
                        out[co] = rgb[0];
                        out[co + 1] = rgb[1];
                        out[co + 2] = rgb[2];
                    }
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
    pub led_options: Option<Vec<Gm3LedOptionPatch>>,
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
    let need = len as usize;
    if need > MAX_PAYLOAD_LEN {
        bail!("Gm3 requested length {len} exceeds single report payload ({MAX_PAYLOAD_LEN})");
    }
    if payload.len() > MAX_PAYLOAD_LEN {
        bail!(
            "Gm3 payload length {} exceeds single report payload ({MAX_PAYLOAD_LEN})",
            payload.len()
        );
    }
    let req = build_packet(cmd, flag, seq, len, payload);
    t.send_feature(&req).with_context(|| format!("Gm3 SetFeature cmd=0x{cmd:02x}"))?;
    sleep(Duration::from_millis(25));
    let mut last_err = None;
    for attempt in 0..3 {
        match t.get_feature(REPORT_ID, REPORT_LEN) {
            Ok(resp) => match verify_response(&resp, cmd) {
                Ok(p) => {
                    if p.len() < need {
                        last_err = Some(anyhow::anyhow!(
                            "Gm3 short response on cmd 0x{cmd:02x}: expected {need} bytes, got {}",
                            p.len()
                        ));
                    } else {
                        return Ok(p[..need].to_vec());
                    }
                }
                Err(e) => {
                    last_err = Some(e);
                }
            },
            Err(e) => {
                last_err = Some(e);
            }
        }
        if attempt < 2 {
            sleep(Duration::from_millis(30));
        }
    }
    Err(last_err.unwrap_or_else(|| anyhow::anyhow!("Gm3 GetFeature failed cmd=0x{cmd:02x}")))
}

/// Ping / online check (`0x07`). Returns `true` when mouse replies `0x01`.
pub fn ping(t: &dyn Gm3Transport) -> Result<bool> {
    let p = xfer(t, CMD_PING, 0, 0, 1, &[])?;
    Ok(p[0] != 0)
}

/// Query 6-byte hardware/model PSD (`0x05`, e.g. `[4, 0, 0, 0, 0, 0x23]` for `3311-2`).
pub fn get_psd(t: &dyn Gm3Transport) -> Result<Vec<u8>> {
    xfer(t, CMD_READ_PSD, 1, 0, 6, &[])
}

/// Query live battery percentage (`0x09`, `0..=100`).
pub fn get_battery(t: &dyn Gm3Transport) -> Result<u8> {
    let p = xfer(t, CMD_READ_BATTERY, 1, 0, 1, &[])?;
    Ok(p[0])
}

/// Read the full 400-byte configuration block (`0x44`).
pub fn get_config_raw(t: &dyn Gm3Transport) -> Result<[u8; CONFIG_LEN]> {
    let mut out = [0u8; CONFIG_LEN];
    let p = xfer(t, CMD_READ_CONFIG, 0, 0, CONFIG_LEN as u16, &[])?;
    out.copy_from_slice(&p[..CONFIG_LEN]);
    Ok(out)
}

/// Read and decode the full configuration block (`0x44`).
pub fn get_config(t: &dyn Gm3Transport) -> Result<Gm3Config> {
    let raw = get_config_raw(t)?;
    Gm3Config::from_raw(&raw)
}

/// Write a full 400-byte configuration block (`0x04`).
pub fn set_config_raw(t: &dyn Gm3Transport, raw: &[u8; CONFIG_LEN]) -> Result<()> {
    if raw[0] != 0x64 {
        bail!(
            "refusing to write Gm3 config with invalid magic 0x{:02x} (expected 0x64)",
            raw[0]
        );
    }
    let req = build_packet(CMD_WRITE_CONFIG, 0, 0, CONFIG_LEN as u16, raw);
    t.send_feature(&req).context("Gm3 SetLED/Config (0x04)")?;
    sleep(Duration::from_millis(60));
    Ok(())
}

/// Read raw button keymap (`0x41`, 10 buttons × 4 bytes = 40 bytes default).
pub fn get_keymap_raw(t: &dyn Gm3Transport, len: u16) -> Result<Vec<u8>> {
    if len == 0 || (len as usize) > MAX_PAYLOAD_LEN {
        bail!("Gm3 keymap read length must be 1..={MAX_PAYLOAD_LEN} (got {len})");
    }
    xfer(t, CMD_READ_KEYMAP, 1, 0, len, &[])
}

/// Write raw button keymap (`0x01`).
pub fn set_keymap_raw(t: &dyn Gm3Transport, payload: &[u8]) -> Result<()> {
    if payload.is_empty() || payload.len() > MAX_PAYLOAD_LEN || payload.len() % 4 != 0 {
        bail!(
            "Gm3 keymap payload must be 4..={MAX_PAYLOAD_LEN} bytes and a multiple of 4 (got {})",
            payload.len()
        );
    }
    let req = build_packet(CMD_WRITE_KEYMAP, 1, 0, payload.len() as u16, payload);
    t.send_feature(&req).context("Gm3 SetKeymap (0x01)")?;
    sleep(Duration::from_millis(50));
    Ok(())
}

/// Read raw onboard macro blob (`0x43`).
pub fn get_macro_raw(t: &dyn Gm3Transport, len: u16) -> Result<Vec<u8>> {
    if len == 0 || (len as usize) > MAX_PAYLOAD_LEN {
        bail!("Gm3 macro read length must be 1..={MAX_PAYLOAD_LEN} (got {len})");
    }
    xfer(t, CMD_READ_MACRO, 0, 0, len, &[])
}

/// Write raw onboard macro blob (`0x03`).
pub fn set_macro_raw(t: &dyn Gm3Transport, payload: &[u8]) -> Result<()> {
    if payload.len() > MAX_PAYLOAD_LEN {
        bail!(
            "Gm3 macro payload exceeds single report payload ({MAX_PAYLOAD_LEN} bytes, got {})",
            payload.len()
        );
    }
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

    const GF3_HEX: &str = "09994400010090016418041600010007000b0017002f0047007700000000000000000007000b0017002f00470077000000000000000000ff000000ff000000ffff00ffffff0000ffff00000000000000000005005b004401ff000000ff000000ffffff0000ffffff00ffffffffffffff4401ff000000ff000000ffffff0000ffffff00ffffffffffffff4401ff00ffff0000ff4000ffff0000ff0000ffffff00ffffffff44070000ffff0000ff400000ff00ffff0000ffffff00ffffffff4401ff0000ff4000ffff0000ff0000ffff0000ffff00ffffffff4401ff0000ff4000ffff0000ff0000ffff0000ffff00ffffffff44010000ffff000000ff0000ffffff00ffff4000ffff00ffffff4401ff0000ff4000ffff0000ff0000ffff0000ffff00ffffffff4401ff0000ff4000ffff0000ff0000ffff0000ffff00ffffffff4401ff0000ff4000ffff0000ff0000ffff0000ffff00ffffffff4401ff0000ff4000ffff0000ff0000ffff0000ffff00ffffffff00";

    #[test]
    fn parse_hex_rgb_rejects_non_ascii_and_invalid_inputs() {
        assert_eq!(parse_hex_rgb("#ff0088").unwrap(), [0xff, 0x00, 0x88]);
        assert_eq!(parse_hex_rgb("00AbEf").unwrap(), [0x00, 0xab, 0xef]);
        assert_eq!(parse_hex_rgb("  #123456  ").unwrap(), [0x12, 0x34, 0x56]);
        for bad in [
            "ééé",
            "中中",
            "é12345",
            "##ff0000",
            "+10203",
            "-10203",
            "#12345",
            "#1234567",
            "#gggggg",
            "",
        ] {
            assert!(parse_hex_rgb(bad).is_err(), "expected error for {bad:?}");
        }
    }

    #[test]
    fn to_raw_patched_led_options_lossless_and_flags_clearable() {
        let bytes = hex_bytes(GF3_HEX);
        let cfg = Gm3Config::from_raw(verify_response(&bytes, CMD_READ_CONFIG).unwrap()).unwrap();
        let m3_off = 78 + 3 * 26;
        assert_eq!(cfg.raw[m3_off], 0x44);
        assert_eq!(cfg.raw[m3_off + 1], 0x07);

        // Patching only brightness, colorful, and primary color preserves speed, flags, colors[1..7], trailing bytes, and all other modes.
        let patched = cfg
            .to_raw_patched(&Gm3ConfigPatch {
                led_options: Some(vec![Gm3LedOptionPatch {
                    mode_id: 3,
                    brightness: Some(6),
                    speed: None,
                    colorful: Some(true),
                    flags: None,
                    colors: Some(vec!["#112233".into()]),
                }]),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(patched[m3_off], 0x64); // bri=6, speed=4 preserved
        assert_eq!(patched[m3_off + 1], 0x87); // colorful=true, flags=0x07 preserved
        assert_eq!(&patched[m3_off + 2..m3_off + 5], &[0x11, 0x22, 0x33]);
        assert_eq!(&patched[m3_off + 5..m3_off + 26], &cfg.raw[m3_off + 5..m3_off + 26]);
        assert_eq!(&patched[..m3_off], &cfg.raw[..m3_off]);
        assert_eq!(&patched[m3_off + 26..], &cfg.raw[m3_off + 26..]);

        // Explicit flags value CAN clear previously set flag bits (no .max()).
        let cfg2 = Gm3Config::from_raw(&patched).unwrap();
        let cleared = cfg2
            .to_raw_patched(&Gm3ConfigPatch {
                led_options: Some(vec![Gm3LedOptionPatch {
                    mode_id: 3,
                    colorful: Some(false),
                    flags: Some(0x01),
                    ..Default::default()
                }]),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(cleared[m3_off], 0x64);
        assert_eq!(cleared[m3_off + 1], 0x01);
        assert_eq!(&cleared[m3_off + 2..m3_off + 26], &patched[m3_off + 2..m3_off + 26]);
    }

    #[test]
    fn to_raw_patched_validates_all_fields() {
        let bytes = hex_bytes(GF3_HEX);
        let cfg = Gm3Config::from_raw(verify_response(&bytes, CMD_READ_CONFIG).unwrap()).unwrap();

        assert!(cfg.to_raw_patched(&Gm3ConfigPatch { polling_hz: Some(2000), ..Default::default() }).is_err());
        assert!(cfg.to_raw_patched(&Gm3ConfigPatch { debounce_ms: Some(3), ..Default::default() }).is_err());
        assert!(cfg.to_raw_patched(&Gm3ConfigPatch { lod_code: Some(3), ..Default::default() }).is_err());
        assert!(cfg.to_raw_patched(&Gm3ConfigPatch { lod_code: Some(16), ..Default::default() }).is_err());
        assert!(cfg.to_raw_patched(&Gm3ConfigPatch { sleep_min: Some(0), ..Default::default() }).is_err());
        assert!(cfg.to_raw_patched(&Gm3ConfigPatch { sleep_min: Some(61), ..Default::default() }).is_err());
        assert!(cfg.to_raw_patched(&Gm3ConfigPatch { led_mode: Some(10), ..Default::default() }).is_err());
        assert!(cfg.to_raw_patched(&Gm3ConfigPatch { active_stage: Some(6), ..Default::default() }).is_err());

        // Valid boundary values succeed.
        let ok = cfg
            .to_raw_patched(&Gm3ConfigPatch {
                polling_hz: Some(125),
                debounce_ms: Some(12),
                lod_code: Some(2),
                sleep_min: Some(60),
                led_mode: Some(9),
                active_stage: Some(5),
                ..Default::default()
            })
            .unwrap();
        let back = Gm3Config::from_raw(&ok).unwrap();
        assert_eq!(back.polling_hz, 125);
        assert_eq!(back.debounce_ms, 12);
        assert_eq!(back.lod_code, 2);
        assert_eq!(back.sleep_min, 60);
        assert_eq!(back.led_mode, 9);
        assert_eq!(back.active_stage, 5);

        // Stage validations.
        assert!(cfg.to_raw_patched(&Gm3ConfigPatch { stages: Some(vec![]), ..Default::default() }).is_err());
        assert!(cfg
            .to_raw_patched(&Gm3ConfigPatch {
                stages: Some(vec![Gm3DpiStage { x: 800, y: 800, color: "#ff0000".into() }; 7]),
                ..Default::default()
            })
            .is_err());
        for bad_dpi in [0, 50, 850, 12100] {
            assert!(cfg
                .to_raw_patched(&Gm3ConfigPatch {
                    stages: Some(vec![Gm3DpiStage { x: bad_dpi, y: 800, color: "#ff0000".into() }]),
                    ..Default::default()
                })
                .is_err());
            assert!(cfg
                .to_raw_patched(&Gm3ConfigPatch {
                    stages: Some(vec![Gm3DpiStage { x: 800, y: bad_dpi, color: "#ff0000".into() }]),
                    ..Default::default()
                })
                .is_err());
        }
        assert!(cfg
            .to_raw_patched(&Gm3ConfigPatch {
                stages: Some(vec![Gm3DpiStage { x: 800, y: 800, color: "ééé".into() }]),
                ..Default::default()
            })
            .is_err());
        // active_stage out of range relative to newly shrunk stages.
        assert!(cfg
            .to_raw_patched(&Gm3ConfigPatch {
                stages: Some(vec![Gm3DpiStage { x: 800, y: 800, color: "#ff0000".into() }; 3]),
                active_stage: Some(3),
                ..Default::default()
            })
            .is_err());
        // Shrinking stages with active_stage=None clamps old active_stage down.
        let cfg_hi = Gm3Config::from_raw(&ok).unwrap();
        let shrunk = cfg_hi
            .to_raw_patched(&Gm3ConfigPatch {
                stages: Some(vec![Gm3DpiStage { x: 1600, y: 1600, color: "00ff88".into() }; 2]),
                ..Default::default()
            })
            .unwrap();
        let shrunk_cfg = Gm3Config::from_raw(&shrunk).unwrap();
        assert_eq!(shrunk_cfg.stage_count, 2);
        assert_eq!(shrunk_cfg.active_stage, 1);
        assert_eq!(shrunk_cfg.stages[0].color, "#00ff88");

        // led_options validations.
        assert!(cfg
            .to_raw_patched(&Gm3ConfigPatch {
                led_options: Some(vec![Gm3LedOptionPatch { mode_id: 10, ..Default::default() }]),
                ..Default::default()
            })
            .is_err());
        assert!(cfg
            .to_raw_patched(&Gm3ConfigPatch {
                led_options: Some(vec![Gm3LedOptionPatch { mode_id: 0, brightness: Some(16), ..Default::default() }]),
                ..Default::default()
            })
            .is_err());
        assert!(cfg
            .to_raw_patched(&Gm3ConfigPatch {
                led_options: Some(vec![Gm3LedOptionPatch { mode_id: 0, speed: Some(16), ..Default::default() }]),
                ..Default::default()
            })
            .is_err());
        assert!(cfg
            .to_raw_patched(&Gm3ConfigPatch {
                led_options: Some(vec![Gm3LedOptionPatch { mode_id: 0, flags: Some(0x80), ..Default::default() }]),
                ..Default::default()
            })
            .is_err());
        assert!(cfg
            .to_raw_patched(&Gm3ConfigPatch {
                led_options: Some(vec![Gm3LedOptionPatch {
                    mode_id: 0,
                    colors: Some(vec!["#ffffff".into(); 8]),
                    ..Default::default()
                }]),
                ..Default::default()
            })
            .is_err());
        assert!(cfg
            .to_raw_patched(&Gm3ConfigPatch {
                led_options: Some(vec![Gm3LedOptionPatch {
                    mode_id: 0,
                    colors: Some(vec!["ééé".into()]),
                    ..Default::default()
                }]),
                ..Default::default()
            })
            .is_err());
    }

    #[test]
    fn verify_response_rejects_short_wrong_id_cmd_and_bad_checksum() {
        assert!(verify_response(&[0x09; 7], CMD_PING).is_err());
        let mut pkt = build_packet(CMD_PING, 0, 0, 1, &[1]);
        assert!(verify_response(&pkt, CMD_PING).is_ok());
        pkt[0] = 0x08;
        assert!(verify_response(&pkt, CMD_PING).is_err());
        pkt[0] = REPORT_ID;
        assert!(verify_response(&pkt, CMD_READ_BATTERY).is_err());
        pkt[1] ^= 0xFF;
        assert!(verify_response(&pkt, CMD_PING).is_err());
    }

    struct MockTransport {
        sent: std::sync::Mutex<Vec<Vec<u8>>>,
        replies: std::sync::Mutex<std::collections::VecDeque<Result<Vec<u8>>>>,
    }

    impl MockTransport {
        fn new(replies: Vec<Result<Vec<u8>>>) -> Self {
            Self {
                sent: std::sync::Mutex::new(Vec::new()),
                replies: std::sync::Mutex::new(replies.into_iter().collect()),
            }
        }
    }

    impl Gm3Transport for MockTransport {
        fn send_feature(&self, data: &[u8]) -> Result<()> {
            self.sent.lock().unwrap().push(data.to_vec());
            Ok(())
        }
        fn get_feature(&self, _report_id: u8, _len: usize) -> Result<Vec<u8>> {
            self.replies
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| Err(anyhow::anyhow!("no mock reply queued")))
        }
    }

    #[test]
    fn transport_rejects_short_payloads_and_invalid_lengths() {
        // Header-only 8B response for ping must NOT silently return Ok(false).
        let hdr_only = vec![0x09, 0x09, CMD_PING, 0x00, 0x01, 0x00, 0x01, 0x00];
        let t_ping = MockTransport::new(vec![
            Ok(hdr_only.clone()),
            Ok(hdr_only.clone()),
            Ok(hdr_only),
        ]);
        assert!(ping(&t_ping).is_err());

        // Short 16B response for 400B config must NOT silently zero-pad.
        let short_cfg = vec![0x09, 0xd6, CMD_READ_CONFIG, 0x00, 0x01, 0x00, 0x90, 0x01, 0x64, 0, 0, 0, 0, 0, 0, 0];
        let t_cfg = MockTransport::new(vec![
            Ok(short_cfg.clone()),
            Ok(short_cfg.clone()),
            Ok(short_cfg),
        ]);
        assert!(get_config_raw(&t_cfg).is_err());

        // Bad checksum retries and succeeds on second response.
        let mut bad = build_packet(CMD_READ_BATTERY, 1, 0, 1, &[76]);
        bad[1] ^= 0x01;
        let good = hex_bytes("090c0901010001004c00000000000000");
        let t_retry = MockTransport::new(vec![Ok(bad.to_vec()), Ok(good)]);
        assert_eq!(get_battery(&t_retry).unwrap(), 76);

        // Single-report bounds & validation on keymap/macro/config writes.
        let t_empty = MockTransport::new(vec![]);
        assert!(get_keymap_raw(&t_empty, 0).is_err());
        assert!(get_keymap_raw(&t_empty, (MAX_PAYLOAD_LEN + 1) as u16).is_err());
        assert!(set_keymap_raw(&t_empty, &[]).is_err());
        assert!(set_keymap_raw(&t_empty, &[1, 2, 3]).is_err());
        assert!(set_keymap_raw(&t_empty, &vec![0u8; MAX_PAYLOAD_LEN + 4]).is_err());
        assert!(get_macro_raw(&t_empty, 0).is_err());
        assert!(get_macro_raw(&t_empty, (MAX_PAYLOAD_LEN + 1) as u16).is_err());
        assert!(set_macro_raw(&t_empty, &vec![0u8; MAX_PAYLOAD_LEN + 1]).is_err());
        assert!(set_config_raw(&t_empty, &[0u8; CONFIG_LEN]).is_err());
        assert!(t_empty.sent.lock().unwrap().is_empty());

        // reset_device sends valid checksummed 0x06 report.
        reset_device(&t_empty).unwrap();
        let sent = t_empty.sent.lock().unwrap();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].len(), REPORT_LEN);
        assert_eq!(sent[0][2], CMD_RESET);
        assert_eq!(sent[0][1], checksum(&sent[0]));
    }
}
