//! E-YOOSO RGB lighting, side light, custom per-key RGB, system settings
//! (sleep timers, Win lock, factory reset), and remap packet builders.
//!
//! Reverse-engineered 2026-12-26 directly from `E-YOOSO.exe` + `witmodSdk.dll`:
//! - `witmodSdk.dll` (`10008360`): internal command `0x00..=0x1b` -> wire `internal + 1`!
//!   - `0x03` (`WriteKey1`)    -> wire `0x04`
//!   - `0x04` (`WriteKey2`)    -> wire `0x05`
//!   - `0x05` (`WriteMedia`)   -> wire `0x06`
//!   - `0x06` (KB Light)       -> wire `0x07`
//!   - `0x07` (Side Light)     -> wire `0x08`
//!   - `0x08` (Custom Light)   -> wire `0x09`
//!   - `0x12` (MouseKey)       -> wire `0x13`
//!   - `0x13` (System/Sleep)   -> wire `0x14`
//!   - `0x2a` (AddSeniorKey)   -> wire `0x22`
//! - `WriteLed2` (`004A6EC0`): `buf[5]=0x0e`, `buf[6]=mode`, `buf[7]=bri-1`,
//!   `buf[8]=spd-1`, `buf[9..12]=RGB`, `buf[12..15]=bgRGB`, `buf[15]=dir_opt`,
//!   `buf[16]=colorful (0 when mode==0)`, `buf[17]=extra`,
//!   `buf[62..64]=(epoch_ms & 0xFFFF).to_be_bytes()`.
//! - `WriteSideLed` (`004A7220`): identical shape on wire `0x08` with `buf[5]=0x0d`.
//! - `WriteCustomLed` (`004A5950`): wire `0x09`, `buf[2]=profile_idx`, `buf[4]=page (0..=7)`,
//!   `buf[5]=len (18*3=54 or 6*3=18 on page 7)`, `buf[6..6+len]=RGB*` in 6x22 row-major order.

use crate::session::Trace;
use crate::{Transport, MATRIX_COLS, MATRIX_ROWS};
use anyhow::{bail, Result};
use std::thread::sleep;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const CMD_WRITE_KEY1: u8 = 0x04;
pub const CMD_WRITE_KEY2: u8 = 0x05;
pub const CMD_WRITE_MEDIA: u8 = 0x06;
pub const CMD_KB_LIGHT: u8 = 0x07;
pub const CMD_SIDE_LIGHT: u8 = 0x08;
pub const CMD_CUSTOM_LIGHT: u8 = 0x09;
pub const CMD_MOUSE_KEY: u8 = 0x13;
pub const CMD_SYSTEM: u8 = 0x14;
pub const CMD_SENIOR_KEY: u8 = 0x22;

/// Exact keyboard lighting modes (`E-YOOSO.exe` jump table `004A291C`, cases `0..=17`).
pub const KB_LIGHT_MODES: &[&str] = &[
    "Static",
    "Neon",
    "Breath",
    "Wave",
    "Twinkle",
    "Snake",
    "Radar",
    "Auto Ripple",
    "Striation",
    "Aurora",
    "Ripple",
    "Reactive",
    "Cross",
    "DPI",
    "Fireworks",
    "Speed Respond",
    "Musical Rhythm",
    "Custom",
];

/// Exact atmosphere / side lighting modes (`E-YOOSO.exe` cases `18..=23` -> `0..=5`).
pub const SIDE_LIGHT_MODES: &[&str] = &[
    "Static",
    "Neon",
    "Breath",
    "Wave",
    "Collision",
    "Close",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LightConfig {
    /// Mode index (`0..=17` for KB, `0..=5` for side light).
    pub mode: u8,
    /// Brightness (`1..=5`; encoded on wire as `0..=4`).
    pub brightness: u8,
    /// Speed (`1..=5`; encoded on wire as `0..=4`).
    pub speed: u8,
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub bg_r: u8,
    pub bg_g: u8,
    pub bg_b: u8,
    /// Direction / option byte (`buf[15]`, observed `0x05` on live KB, `0x00` on live side).
    pub dir_opt: u8,
    /// Colorful / rainbow mode flag (`buf[16]`, forced `0` when `mode == 0`).
    pub colorful: u8,
    /// Extra mode flag (`buf[17]`, observed `0x00`).
    pub extra: u8,
}

impl Default for LightConfig {
    fn default() -> Self {
        Self {
            mode: 2,
            brightness: 5,
            speed: 3,
            r: 255,
            g: 0,
            b: 0,
            bg_r: 0,
            bg_g: 0,
            bg_b: 0,
            dir_opt: 5,
            colorful: 1,
            extra: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SleepInfo {
    /// Light-off / shallow idle timeout in seconds (`buf[9..11]` big-endian, e.g. `60`s).
    pub light_sleep_s: u16,
    /// Deep sleep timeout in seconds (`buf[11..13]` big-endian, e.g. `1800`s = 30 min).
    pub deep_sleep_s: u16,
}

/// Low-16-bit millisecond tag matching `QDateTime::currentMSecsSinceEpoch() & 0xFFFF`.
pub fn current_ms_tag() -> u16 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| (d.as_millis() & 0xFFFF) as u16)
        .unwrap_or(0)
}

pub fn kb_light_query() -> [u8; 64] {
    let mut r = [0u8; 64];
    r[0] = 0x01;
    r[1] = CMD_KB_LIGHT;
    r[2] = 0x01;
    r
}

pub fn side_light_query() -> [u8; 64] {
    let mut r = [0u8; 64];
    r[0] = 0x01;
    r[1] = CMD_SIDE_LIGHT;
    r[2] = 0x01;
    r
}

fn build_light_write(cmd: u8, len_byte: u8, cfg: LightConfig, ms_tag: u16) -> [u8; 64] {
    let mut r = [0u8; 64];
    r[0] = 0x01;
    r[1] = cmd;
    r[5] = len_byte;
    r[6] = cfg.mode;
    r[7] = cfg.brightness.clamp(1, 5) - 1;
    r[8] = cfg.speed.clamp(1, 5) - 1;
    r[9] = cfg.r;
    r[10] = cfg.g;
    r[11] = cfg.b;
    r[12] = cfg.bg_r;
    r[13] = cfg.bg_g;
    r[14] = cfg.bg_b;
    r[15] = cfg.dir_opt;
    r[16] = if cfg.mode == 0 { 0 } else { cfg.colorful };
    r[17] = cfg.extra;
    let be = ms_tag.to_be_bytes();
    r[62] = be[0];
    r[63] = be[1];
    r
}

pub fn kb_light_write(cfg: LightConfig, ms_tag: u16) -> [u8; 64] {
    build_light_write(CMD_KB_LIGHT, 0x0e, cfg, ms_tag)
}

pub fn side_light_write(cfg: LightConfig, ms_tag: u16) -> [u8; 64] {
    build_light_write(CMD_SIDE_LIGHT, 0x0d, cfg, ms_tag)
}

/// Build one custom per-key RGB page packet (`E-YOOSO.exe` `004A5950`).
pub fn custom_light_page(profile_idx: u8, page: u8, rgb_bytes: &[u8]) -> Result<[u8; 64]> {
    if page > 7 {
        bail!("custom RGB page index must be 0..=7 (got {page})");
    }
    if rgb_bytes.len() > 54 {
        bail!("custom RGB page payload exceeds 54 bytes (got {})", rgb_bytes.len());
    }
    if rgb_bytes.len() % 3 != 0 {
        bail!(
            "custom RGB page payload length must be a multiple of 3 (got {})",
            rgb_bytes.len()
        );
    }
    let mut r = [0u8; 64];
    r[0] = 0x01;
    r[1] = CMD_CUSTOM_LIGHT;
    r[2] = profile_idx;
    r[3] = 0x00;
    r[4] = page;
    r[5] = rgb_bytes.len() as u8;
    r[6..6 + rgb_bytes.len()].copy_from_slice(rgb_bytes);
    Ok(r)
}

/// Split a full 6x22 RGB matrix (`(row, col) -> [r, g, b]`) into the exact 8 pages
/// sent by `E-YOOSO.exe` (`004A540E..004A55E2`): 7 pages of 18 cells + 1 page of 6 cells.
pub fn build_custom_light_pages(
    profile_idx: u8,
    grid: &[[[u8; 3]; MATRIX_COLS]; MATRIX_ROWS],
) -> Result<Vec<[u8; 64]>> {
    let mut flat = Vec::with_capacity(MATRIX_ROWS * MATRIX_COLS * 3);
    for row in grid {
        for rgb in row {
            flat.extend_from_slice(rgb);
        }
    }
    let mut pages = Vec::with_capacity(8);
    let mut page = 0u8;
    for chunk in flat.chunks(54) {
        pages.push(custom_light_page(profile_idx, page, chunk)?);
        page += 1;
    }
    Ok(pages)
}

/// Query sleep/idle timers (`0045F530`, wire `0x14`, `buf[2]=0x02, buf[5]=0x01`).
pub fn system_query_sleep() -> [u8; 64] {
    let mut r = [0u8; 64];
    r[0] = 0x01;
    r[1] = CMD_SYSTEM;
    r[2] = 0x02;
    r[5] = 0x01;
    r
}

/// Set sleep timers (`0045EE20`, wire `0x14`, `buf[2]=0x01, buf[5]=0x01`).
pub fn system_set_sleep(light_sleep_s: u16, deep_sleep_s: u16, extra: u8) -> [u8; 64] {
    let mut r = [0u8; 64];
    r[0] = 0x01;
    r[1] = CMD_SYSTEM;
    r[2] = 0x01;
    r[5] = 0x01;
    let a = light_sleep_s.to_be_bytes();
    let b = deep_sleep_s.to_be_bytes();
    r[9] = a[0];
    r[10] = a[1];
    r[11] = b[0];
    r[12] = b[1];
    r[13] = extra;
    r
}

/// Set Win-lock & system key toggles (`0045F1F0`, wire `0x14`, `buf[2]=0x00, buf[5]=0x01`).
pub fn system_set_win_lock(lock_win: u8, lock_alt_tab: u8, lock_alt_f4: u8, extra: u8) -> [u8; 64] {
    let mut r = [0u8; 64];
    r[0] = 0x01;
    r[1] = CMD_SYSTEM;
    r[2] = 0x00;
    r[5] = 0x01;
    r[13] = lock_win;
    r[14] = lock_alt_tab;
    r[15] = extra;
    r[16] = lock_alt_f4;
    r
}

/// Factory reset (`0045EC90`, wire `0x14`, `buf[5]=0x01, buf[6]=0x01`).
pub fn system_factory_reset() -> [u8; 64] {
    let mut r = [0u8; 64];
    r[0] = 0x01;
    r[1] = CMD_SYSTEM;
    r[5] = 0x01;
    r[6] = 0x01;
    r
}

/// `WriteKey1` (`0045E300`, internal `0x03` -> wire `0x04`, `buf[5]=0x09`, 8 payload bytes).
pub fn write_key1_raw(payload: &[u8; 8]) -> [u8; 64] {
    let mut r = [0u8; 64];
    r[0] = 0x01;
    r[1] = CMD_WRITE_KEY1;
    r[5] = 0x09;
    r[6..14].copy_from_slice(payload);
    r
}

/// `WriteKey2` (`0045E440`, internal `0x04` -> wire `0x05`, `buf[5]=0x15`, 13 payload bytes).
pub fn write_key2_raw(payload: &[u8; 13]) -> [u8; 64] {
    let mut r = [0u8; 64];
    r[0] = 0x01;
    r[1] = CMD_WRITE_KEY2;
    r[5] = 0x15;
    r[6..19].copy_from_slice(payload);
    r
}

/// `WriteMedia` (`0045E580`, internal `0x05` -> wire `0x06`, `buf[5]=0x04`, 4 payload bytes).
pub fn write_media_raw(payload: &[u8; 4]) -> [u8; 64] {
    let mut r = [0u8; 64];
    r[0] = 0x01;
    r[1] = CMD_WRITE_MEDIA;
    r[5] = 0x04;
    r[6..10].copy_from_slice(payload);
    r
}

/// `WriteMouseKey` (`0045E6F0`, internal `0x12` -> wire `0x13`, `buf[5]=0x06`).
pub fn write_mouse_key_raw(b0: u8, b1: u8) -> [u8; 64] {
    let mut r = [0u8; 64];
    r[0] = 0x01;
    r[1] = CMD_MOUSE_KEY;
    r[5] = 0x06;
    r[6] = b0;
    r[11] = b1;
    r
}

// --- Answer parsers ---

fn parse_light_answer(cmd: u8, buf: &[u8]) -> Option<LightConfig> {
    if buf.len() >= 18 && buf[0] == 0x01 && buf[1] == cmd && buf[5] == 0x0c {
        Some(LightConfig {
            mode: buf[6],
            brightness: buf[7].saturating_add(1).min(5),
            speed: buf[8].saturating_add(1).min(5),
            r: buf[9],
            g: buf[10],
            b: buf[11],
            bg_r: buf[12],
            bg_g: buf[13],
            bg_b: buf[14],
            dir_opt: buf[15],
            colorful: buf[16],
            extra: buf[17],
        })
    } else {
        None
    }
}

pub fn parse_kb_light_answer(buf: &[u8]) -> Option<LightConfig> {
    parse_light_answer(CMD_KB_LIGHT, buf)
}

pub fn parse_side_light_answer(buf: &[u8]) -> Option<LightConfig> {
    parse_light_answer(CMD_SIDE_LIGHT, buf)
}

pub fn parse_sleep_answer(buf: &[u8]) -> Option<SleepInfo> {
    if buf.len() >= 13 && buf[0] == 0x01 && buf[1] == CMD_SYSTEM && buf[2] == 0x02 {
        Some(SleepInfo {
            light_sleep_s: u16::from_be_bytes([buf[9], buf[10]]),
            deep_sleep_s: u16::from_be_bytes([buf[11], buf[12]]),
        })
    } else {
        None
    }
}

// --- High-level session helpers ---

fn quiet_drain(t: &dyn Transport) {
    let mut buf = [0u8; 64];
    let mut empties = 0u8;
    for _ in 0..10 {
        if empties >= 2 {
            break;
        }
        match t.read_timeout(&mut buf, 18) {
            Ok(0) => empties += 1,
            Err(_) => break,
            Ok(_) => empties = 0,
        }
    }
}

fn send_and_parse<T>(
    t: &dyn Transport,
    tr: &mut Trace,
    pkt: &[u8; 64],
    parse: impl Fn(&[u8]) -> Option<T>,
    what: &str,
) -> Result<T> {
    quiet_drain(t);
    t.write_output_report(pkt)?;
    tr.note(format!("tx {what}: {}", hex::encode(&pkt[..18])));
    let mut buf = [0u8; 64];
    let deadline = std::time::Instant::now() + Duration::from_millis(600);
    loop {
        let rem = deadline.saturating_duration_since(std::time::Instant::now());
        if rem.is_zero() {
            break;
        }
        let wait_ms = rem.as_millis().clamp(1, i32::MAX as u128) as i32;
        match t.read_timeout(&mut buf, wait_ms) {
            Ok(0) => continue,
            Ok(m) => {
                let m = m.min(buf.len());
                tr.note(format!("rx {what}: {}", hex::encode(&buf[..m.min(20)])));
                if let Some(v) = parse(&buf[..m]) {
                    return Ok(v);
                }
            }
            Err(e) => bail!("read {what}: {e:#}"),
        }
    }
    bail!("no answer for {what}")
}

pub fn get_kb_light(t: &dyn Transport, tr: &mut Trace) -> Result<LightConfig> {
    send_and_parse(t, tr, &kb_light_query(), parse_kb_light_answer, "kb-light-query")
}

pub fn get_side_light(t: &dyn Transport, tr: &mut Trace) -> Result<LightConfig> {
    send_and_parse(t, tr, &side_light_query(), parse_side_light_answer, "side-light-query")
}

/// Write KB RGB lighting (`0x07`) and read it back for verification.
pub fn set_kb_light(t: &dyn Transport, cfg: LightConfig, tr: &mut Trace) -> Result<LightConfig> {
    if (cfg.mode as usize) >= KB_LIGHT_MODES.len() {
        bail!(
            "keyboard light mode must be 0..={} (got {})",
            KB_LIGHT_MODES.len() - 1,
            cfg.mode
        );
    }
    let pkt = kb_light_write(cfg, current_ms_tag());
    t.write_output_report(&pkt)?;
    tr.note(format!(
        "tx kb-light mode={} bri={} spd={} rgb=#{:02x}{:02x}{:02x} dir={} col={}",
        cfg.mode, cfg.brightness, cfg.speed, cfg.r, cfg.g, cfg.b, cfg.dir_opt, cfg.colorful
    ));
    sleep(Duration::from_millis(120));
    let back = get_kb_light(t, tr)?;
    Ok(back)
}

/// Write Side / Atmosphere light (`0x08`) and read it back for verification.
pub fn set_side_light(t: &dyn Transport, cfg: LightConfig, tr: &mut Trace) -> Result<LightConfig> {
    if (cfg.mode as usize) >= SIDE_LIGHT_MODES.len() {
        bail!(
            "side light mode must be 0..={} (got {})",
            SIDE_LIGHT_MODES.len() - 1,
            cfg.mode
        );
    }
    let pkt = side_light_write(cfg, current_ms_tag());
    t.write_output_report(&pkt)?;
    tr.note(format!(
        "tx side-light mode={} bri={} spd={} rgb=#{:02x}{:02x}{:02x} dir={} col={}",
        cfg.mode, cfg.brightness, cfg.speed, cfg.r, cfg.g, cfg.b, cfg.dir_opt, cfg.colorful
    ));
    sleep(Duration::from_millis(120));
    let back = get_side_light(t, tr)?;
    Ok(back)
}

/// Write all 8 pages of custom per-key RGB (`0x09`) and switch KB light mode to Custom (`17`).
pub fn set_custom_light(
    t: &dyn Transport,
    grid: &[[[u8; 3]; MATRIX_COLS]; MATRIX_ROWS],
    brightness: u8,
    tr: &mut Trace,
) -> Result<()> {
    let pages = build_custom_light_pages(0, grid)?;
    for (i, p) in pages.iter().enumerate() {
        t.write_output_report(p)?;
        tr.note(format!("tx custom-light page {i}/{} ({}B)", pages.len(), p[5]));
        sleep(Duration::from_millis(25));
    }
    let custom_cfg = LightConfig {
        mode: 17,
        brightness: brightness.clamp(1, 5),
        speed: 3,
        r: 255,
        g: 255,
        b: 255,
        bg_r: 0,
        bg_g: 0,
        bg_b: 0,
        dir_opt: 0,
        colorful: 0,
        extra: 0,
    };
    let pkt = kb_light_write(custom_cfg, current_ms_tag());
    t.write_output_report(&pkt)?;
    sleep(Duration::from_millis(120));
    quiet_drain(t);
    Ok(())
}

pub fn get_sleep(t: &dyn Transport, tr: &mut Trace) -> Result<SleepInfo> {
    send_and_parse(t, tr, &system_query_sleep(), parse_sleep_answer, "get-sleep")
}

pub fn set_sleep(
    t: &dyn Transport,
    light_sleep_s: u16,
    deep_sleep_s: u16,
    tr: &mut Trace,
) -> Result<SleepInfo> {
    let pkt = system_set_sleep(light_sleep_s, deep_sleep_s, 0);
    t.write_output_report(&pkt)?;
    tr.note(format!("tx set-sleep light={light_sleep_s}s deep={deep_sleep_s}s"));
    sleep(Duration::from_millis(120));
    get_sleep(t, tr)
}

pub fn set_win_lock(
    t: &dyn Transport,
    lock_win: bool,
    lock_alt_tab: bool,
    lock_alt_f4: bool,
    tr: &mut Trace,
) -> Result<()> {
    let pkt = system_set_win_lock(
        u8::from(lock_win),
        u8::from(lock_alt_tab),
        u8::from(lock_alt_f4),
        0,
    );
    t.write_output_report(&pkt)?;
    tr.note(format!(
        "tx win-lock win={lock_win} alt_tab={lock_alt_tab} alt_f4={lock_alt_f4}"
    ));
    sleep(Duration::from_millis(120));
    quiet_drain(t);
    Ok(())
}

pub fn factory_reset(t: &dyn Transport, tr: &mut Trace) -> Result<()> {
    let pkt = system_factory_reset();
    t.write_output_report(&pkt)?;
    tr.note("tx factory-reset (0x14 01 01)");
    sleep(Duration::from_millis(200));
    quiet_drain(t);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_live_kb_and_side_light_answers() {
        // Captured live RX[03]: 01 07 00 00 00 0c 02 04 02 ff 00 00 00 00 00 05 01 00
        let kb_rx = [
            0x01, 0x07, 0x00, 0x00, 0x00, 0x0c, 0x02, 0x04, 0x02, 0xff, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x05, 0x01, 0x00,
        ];
        let kb = parse_kb_light_answer(&kb_rx).unwrap();
        assert_eq!(kb.mode, 2); // Breath
        assert_eq!(kb.brightness, 5);
        assert_eq!(kb.speed, 3);
        assert_eq!((kb.r, kb.g, kb.b), (255, 0, 0));
        assert_eq!(kb.dir_opt, 5);
        assert_eq!(kb.colorful, 1);

        let tx = kb_light_write(kb, 0x1234);
        assert_eq!(&tx[..18], &[
            0x01, 0x07, 0x00, 0x00, 0x00, 0x0e, 0x02, 0x04, 0x02, 0xff, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x05, 0x01, 0x00,
        ]);
        assert_eq!(&tx[62..64], &[0x12, 0x34]);

        // Captured live RX[04]: 01 08 00 00 00 0c 02 03 03 ff 00 00 00 00 00 00 01 00
        let side_rx = [
            0x01, 0x08, 0x00, 0x00, 0x00, 0x0c, 0x02, 0x03, 0x03, 0xff, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x01, 0x00,
        ];
        let side = parse_side_light_answer(&side_rx).unwrap();
        assert_eq!(side.brightness, 4);
        assert_eq!(side.speed, 4);
        let stx = side_light_write(side, 0xabcd);
        assert_eq!(stx[1], 0x08);
        assert_eq!(stx[5], 0x0d);
        assert_eq!(&stx[62..64], &[0xab, 0xcd]);
    }

    #[test]
    fn static_mode_forces_colorful_zero_and_sleep_parses_live_rx23() {
        let cfg = LightConfig {
            mode: 0,
            colorful: 1,
            ..Default::default()
        };
        assert_eq!(kb_light_write(cfg, 0)[16], 0);

        // Captured live RX[23]: 01 14 02 00 00 00 00 00 00 00 3c 07 08
        let rx = [0x01, 0x14, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x3c, 0x07, 0x08];
        let sl = parse_sleep_answer(&rx).unwrap();
        assert_eq!(sl.light_sleep_s, 60);
        assert_eq!(sl.deep_sleep_s, 1800);
        let wr = system_set_sleep(60, 1800, 0);
        assert_eq!(&wr[..13], &[0x01, 0x14, 0x01, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x3c, 0x07, 0x08]);
    }

    #[test]
    fn custom_light_chunks_into_8_pages() {
        let grid = [[[1u8, 2, 3]; MATRIX_COLS]; MATRIX_ROWS];
        let pages = build_custom_light_pages(0, &grid).unwrap();
        assert_eq!(pages.len(), 8);
        for p in &pages[..7] {
            assert_eq!(p[1], CMD_CUSTOM_LIGHT);
            assert_eq!(p[5], 54);
        }
        assert_eq!(pages[7][4], 7);
        assert_eq!(pages[7][5], 18);
    }

    #[test]
    fn system_reset_and_winlock_match_disassembly() {
        let rst = system_factory_reset();
        assert_eq!(&rst[..7], &[0x01, 0x14, 0x00, 0x00, 0x00, 0x01, 0x01]);
        let lw = system_set_win_lock(1, 0, 1, 0);
        assert_eq!(&lw[..17], &[0x01, 0x14, 0x00, 0x00, 0x00, 0x01, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 1]);
    }

    #[test]
    fn custom_light_page_rejects_oversize_unaligned_and_oob_page() {
        assert!(custom_light_page(0, 8, &[0; 18]).is_err());
        assert!(custom_light_page(0, 0, &[0; 55]).is_err());
        assert!(custom_light_page(0, 0, &[1, 2]).is_err());
        assert!(custom_light_page(0, 7, &[1, 2, 3]).is_ok());
    }

    #[test]
    fn parse_light_and_sleep_reject_short_or_wrong_cmd_and_saturate() {
        assert!(parse_kb_light_answer(&[0x01, 0x07, 0, 0, 0, 0x0c]).is_none());
        assert!(parse_side_light_answer(&[
            0x01, 0x07, 0, 0, 0, 0x0c, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0
        ])
        .is_none());
        let max_rx = [
            0x01, 0x07, 0, 0, 0, 0x0c, 0, 255, 255, 1, 2, 3, 4, 5, 6, 7, 1, 8,
        ];
        let parsed = parse_kb_light_answer(&max_rx).unwrap();
        assert_eq!(parsed.brightness, 5);
        assert_eq!(parsed.speed, 5);
        assert!(parse_sleep_answer(&[0x01, 0x14, 0x02, 0, 0, 0]).is_none());
        assert!(parse_sleep_answer(&[0x01, 0x14, 0x01, 0, 0, 0, 0, 0, 0, 0, 60, 0, 120]).is_none());
    }

    struct RecordingTransport {
        sent: std::sync::Mutex<Vec<[u8; 64]>>,
        rx: std::sync::Mutex<std::collections::VecDeque<Vec<u8>>>,
    }

    impl Transport for RecordingTransport {
        fn write_output_report(&self, data: &[u8]) -> Result<usize> {
            let mut pkt = [0u8; 64];
            let n = data.len().min(64);
            pkt[..n].copy_from_slice(&data[..n]);
            self.sent.lock().unwrap().push(pkt);
            Ok(data.len())
        }
        fn read_timeout(&self, buf: &mut [u8], _ms: i32) -> Result<usize> {
            match self.rx.lock().unwrap().pop_front() {
                Some(v) => {
                    let n = v.len().min(buf.len());
                    buf[..n].copy_from_slice(&v[..n]);
                    Ok(n)
                }
                None => Ok(0),
            }
        }
    }

    #[test]
    fn set_light_validates_mode_and_custom_light_sends_8_pages_plus_mode_17() {
        let t = RecordingTransport {
            sent: Default::default(),
            rx: Default::default(),
        };
        let mut tr = Trace::default();
        assert!(set_kb_light(&t, LightConfig { mode: 18, ..Default::default() }, &mut tr).is_err());
        assert!(set_side_light(&t, LightConfig { mode: 6, ..Default::default() }, &mut tr).is_err());
        assert!(t.sent.lock().unwrap().is_empty());

        let grid = [[[0x11u8, 0x22, 0x33]; MATRIX_COLS]; MATRIX_ROWS];
        set_custom_light(&t, &grid, 0, &mut tr).unwrap();
        let sent = t.sent.lock().unwrap();
        assert_eq!(sent.len(), 9);
        for i in 0..7 {
            assert_eq!(sent[i][1], CMD_CUSTOM_LIGHT);
            assert_eq!(sent[i][4], i as u8);
            assert_eq!(sent[i][5], 54);
        }
        assert_eq!(sent[7][1], CMD_CUSTOM_LIGHT);
        assert_eq!(sent[7][4], 7);
        assert_eq!(sent[7][5], 18);
        assert_eq!(sent[8][1], CMD_KB_LIGHT);
        assert_eq!(sent[8][5], 0x0e);
        assert_eq!(sent[8][6], 17);
        assert_eq!(sent[8][7], 0); // brightness 0 clamped to 1 -> wire 0
        assert_eq!(sent[8][8], 2); // speed 3 -> wire 2
        assert_eq!(&sent[8][9..12], &[255, 255, 255]);
        assert_eq!(sent[8][16], 0);
    }

    #[test]
    fn send_and_parse_skips_wrong_cmd_and_clamps_oversized_read() {
        struct OversizedRead(std::sync::Mutex<u8>);
        impl Transport for OversizedRead {
            fn write_output_report(&self, data: &[u8]) -> Result<usize> {
                Ok(data.len())
            }
            fn read_timeout(&self, buf: &mut [u8], _ms: i32) -> Result<usize> {
                let mut step = self.0.lock().unwrap();
                *step += 1;
                match *step {
                    1 | 2 => Ok(0), // quiet_drain empties
                    3 => {
                        buf[0] = 0x01;
                        buf[1] = 0x08; // wrong command
                        buf[5] = 0x0c;
                        Ok(99) // bogus > buf.len() must not panic
                    }
                    4 => {
                        let resp = [
                            0x01, 0x07, 0, 0, 0, 0x0c, 2, 4, 2, 255, 0, 0, 0, 0, 0, 5, 1, 0,
                        ];
                        buf[..resp.len()].copy_from_slice(&resp);
                        Ok(resp.len())
                    }
                    _ => Ok(0),
                }
            }
        }
        let t = OversizedRead(Default::default());
        let mut tr = Trace::default();
        let cfg = get_kb_light(&t, &mut tr).unwrap();
        assert_eq!(cfg.mode, 2);
        assert_eq!(cfg.brightness, 5);
    }
}
