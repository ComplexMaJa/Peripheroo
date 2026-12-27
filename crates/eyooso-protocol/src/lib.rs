//! Command framing, 6x22 key matrix map, and verified session sequences for
//! E-YOOSO magnetic-axis keyboards (Hz-61 / 7153_AUSXHERGB / 7186_AUSHERGB).
//!
//! Wire model (re-verified 2026-12-26 directly from `E-YOOSO.exe` +
//! `witmodSdk.dll` disassembly AND confirmed live against `0416:7372`
//! `7153_AUSXHERGB V1.11.04`):
//!
//! - 64-byte output reports, first byte report ID `0x01`, written to the
//!   vendor interface MI_02 (usage page `FF1B:0091`). No feature reports.
//! - `witmodSdk.dll` maps internal command `0x29` to wire command `0x21`.
//! - Every magnetic command uses a **6-row x 22-column key matrix**
//!   (`row = 0..=5`, `col = 0..=21`; on 61-key ANSI boards physical rows
//!   1..=5 use `row = 1..=5` and `col = 0..=14`):
//!   - `18 02 <bitmap[22]>` — session opener / arm matrix set;
//!     for each targeted `(row, col)`, byte `7 + col` sets bit `1 << row`.
//!   - `18 05 <row> <col>` — query live sensitivity record at `(row, col)`.
//!     Device replies `01 21 00 00 00 04 05 <mode> <trig> <rel> <qt_p> <qt_r>`.
//!   - `18 <mode> <bitmap[22]> <trig> <rel> <qt_p> <qt_r>` — write record to
//!     every `(row, col)` both marked in `<bitmap>` and armed by `18 02`:
//!     - `mode = 0x00`: linked trigger/reset, Rapid Trigger OFF
//!     - `mode = 0x01`: independent trigger/reset, Rapid Trigger OFF
//!     - `mode = 0x0c`: linked trigger/reset, Rapid Trigger ON
//!     - `mode = 0x0d`: independent trigger/reset, Rapid Trigger ON
//!     Bytes 29..=32 are `trigger`, `reset`, `qt_press`, `qt_release` in
//!     0.1 mm units (`0x01` = 0.1 mm, `0x14` = 2.0 mm, `0x28` = 4.0 mm).
//!   - `18 04` — query max travel (`02 04 <val>`, e.g. `0x28` = 4.0 mm).
//!   - `18 08 01 00` — query calibrated-key 22-byte matrix (`buf[8..30]`).
//!   - `18 09` / `18 0a` — query rate / speed settings (`02 09/0a <val>`).
//!   - `18 03` / `18 06` — reset / stop magnetic mode.
//!
//! Historical note: earlier sessions treated `(byte 7 + k) = 0x02` and
//! `18 05 01 <k>` as a flat 1..61 key index. Because firmware indexes the
//! 6x22 array linearly in `18 05`, `18 05 01 24` wrapped into `(row=2, col=2)`
//! (`W`), `46..48` wrapped into `(row=3, col=2..4)` (`A/S/D`), `55..56` into
//! `(row=3, col=11..12)` (`;/'`), and `43`/`45` read unpopulated gaps. The
//! old `01 01` "flags" were actually `qt_press=0.1mm, qt_release=0.1mm`.
//!
//! See safety rules in `AGENTS.md` §7 before issuing writes.

use anyhow::Result;
use eyooso_hid::{OpenDevice, DEFAULT_FEATURE_LEN};

pub mod lighting;

pub const MATRIX_ROWS: usize = 6;
pub const MATRIX_COLS: usize = 22;

/// Magnetic write/record mode bytes (`E-YOOSO.exe` `004D1150` / `004D0300`).
pub const MODE_NORMAL: u8 = 0x00;
pub const MODE_SEPARATE: u8 = 0x01;
pub const MODE_RT: u8 = 0x0c;
pub const MODE_RT_SEPARATE: u8 = 0x0d;

const TRAVEL_X10_MIN: u8 = 1;
const TRAVEL_X10_MAX: u8 = 40;

/// Complete sensitivity record for one key cell (`(row, col)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyRecord {
    pub mode: u8,
    pub trigger_x10: u8,
    pub reset_x10: u8,
    pub qt_press_x10: u8,
    pub qt_release_x10: u8,
}

impl KeyRecord {
    pub fn new(
        trigger_x10: u8,
        reset_x10: u8,
        rapid_trigger: bool,
        qt_press_x10: u8,
        qt_release_x10: u8,
    ) -> Self {
        let mode = mode_for(
            trigger_x10,
            reset_x10,
            rapid_trigger,
            qt_press_x10,
            qt_release_x10,
        );
        let (qp, qr) = if rapid_trigger {
            (qt_press_x10, qt_release_x10)
        } else {
            (0, 0)
        };
        Self {
            mode,
            trigger_x10,
            reset_x10,
            qt_press_x10: qp,
            qt_release_x10: qr,
        }
    }

    pub fn normal(trigger_x10: u8, reset_x10: u8) -> Self {
        Self::new(trigger_x10, reset_x10, false, 0, 0)
    }

    pub fn rapid_trigger(&self) -> bool {
        self.mode == MODE_RT || self.mode == MODE_RT_SEPARATE
    }

    pub fn separate(&self) -> bool {
        self.mode == MODE_SEPARATE || self.mode == MODE_RT_SEPARATE
    }
}

/// Compute the firmware mode byte matching `E-YOOSO.exe` `004D1150`.
pub fn mode_for(
    trigger_x10: u8,
    reset_x10: u8,
    rapid_trigger: bool,
    qt_press_x10: u8,
    qt_release_x10: u8,
) -> u8 {
    let sep = if rapid_trigger {
        trigger_x10 != reset_x10 || qt_press_x10 != qt_release_x10
    } else {
        trigger_x10 != reset_x10
    };
    match (sep, rapid_trigger) {
        (false, false) => MODE_NORMAL,
        (true, false) => MODE_SEPARATE,
        (false, true) => MODE_RT,
        (true, true) => MODE_RT_SEPARATE,
    }
}

/// Physical key definition from `KeyInfo_7153_AUSXHERGB.config`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyDef {
    /// 1-based logical index in top-to-bottom, left-to-right order (1..=61).
    pub id: u8,
    /// Protocol matrix row (1..=5 on 61-key ANSI boards).
    pub row: u8,
    /// Protocol matrix column (0..=14 on 61-key ANSI boards).
    pub col: u8,
    /// Primary keycap legend.
    pub label: &'static str,
    /// Optional shifted legend.
    pub shift: &'static str,
    /// Keycap width in hundredths of a key unit (100 = 1u, 625 = 6.25u).
    pub width_x100: u16,
    /// USB HID usage ID (`Dec` from vendor config; 0 for Fn).
    pub hid_code: u8,
}

/// Exact 61-key layout and `(row, col)` matrix coordinates for
/// `7153_AUSXHERGB` (extracted from `E-YOOSO.exe` Qt resource
/// `:/images/configDir/KeyInfo_7153_AUSXHERGB.config`).
/// Every row sums to 15.00u (`width_x100` sum = 1500).
pub const KEYS_7153_AUSXHERGB: &[KeyDef] = &[
    // Row 1 (bit 0x02) — 14 keys
    KeyDef { id: 1, row: 1, col: 0, label: "ESC", shift: "", width_x100: 100, hid_code: 41 },
    KeyDef { id: 2, row: 1, col: 1, label: "1", shift: "!", width_x100: 100, hid_code: 30 },
    KeyDef { id: 3, row: 1, col: 2, label: "2", shift: "@", width_x100: 100, hid_code: 31 },
    KeyDef { id: 4, row: 1, col: 3, label: "3", shift: "#", width_x100: 100, hid_code: 32 },
    KeyDef { id: 5, row: 1, col: 4, label: "4", shift: "$", width_x100: 100, hid_code: 33 },
    KeyDef { id: 6, row: 1, col: 5, label: "5", shift: "%", width_x100: 100, hid_code: 34 },
    KeyDef { id: 7, row: 1, col: 6, label: "6", shift: "^", width_x100: 100, hid_code: 35 },
    KeyDef { id: 8, row: 1, col: 7, label: "7", shift: "&", width_x100: 100, hid_code: 36 },
    KeyDef { id: 9, row: 1, col: 8, label: "8", shift: "*", width_x100: 100, hid_code: 37 },
    KeyDef { id: 10, row: 1, col: 9, label: "9", shift: "(", width_x100: 100, hid_code: 38 },
    KeyDef { id: 11, row: 1, col: 10, label: "0", shift: ")", width_x100: 100, hid_code: 39 },
    KeyDef { id: 12, row: 1, col: 11, label: "-", shift: "_", width_x100: 100, hid_code: 45 },
    KeyDef { id: 13, row: 1, col: 12, label: "=", shift: "+", width_x100: 100, hid_code: 46 },
    KeyDef { id: 14, row: 1, col: 14, label: "BKSP", shift: "", width_x100: 200, hid_code: 42 },
    // Row 2 (bit 0x04) — 14 keys
    KeyDef { id: 15, row: 2, col: 0, label: "TAB", shift: "", width_x100: 150, hid_code: 43 },
    KeyDef { id: 16, row: 2, col: 1, label: "Q", shift: "", width_x100: 100, hid_code: 20 },
    KeyDef { id: 17, row: 2, col: 2, label: "W", shift: "", width_x100: 100, hid_code: 26 },
    KeyDef { id: 18, row: 2, col: 3, label: "E", shift: "", width_x100: 100, hid_code: 8 },
    KeyDef { id: 19, row: 2, col: 4, label: "R", shift: "", width_x100: 100, hid_code: 21 },
    KeyDef { id: 20, row: 2, col: 5, label: "T", shift: "", width_x100: 100, hid_code: 23 },
    KeyDef { id: 21, row: 2, col: 6, label: "Y", shift: "", width_x100: 100, hid_code: 28 },
    KeyDef { id: 22, row: 2, col: 7, label: "U", shift: "", width_x100: 100, hid_code: 24 },
    KeyDef { id: 23, row: 2, col: 8, label: "I", shift: "", width_x100: 100, hid_code: 12 },
    KeyDef { id: 24, row: 2, col: 9, label: "O", shift: "", width_x100: 100, hid_code: 18 },
    KeyDef { id: 25, row: 2, col: 10, label: "P", shift: "", width_x100: 100, hid_code: 19 },
    KeyDef { id: 26, row: 2, col: 11, label: "[", shift: "{", width_x100: 100, hid_code: 47 },
    KeyDef { id: 27, row: 2, col: 12, label: "]", shift: "}", width_x100: 100, hid_code: 48 },
    KeyDef { id: 28, row: 2, col: 14, label: "\\", shift: "|", width_x100: 150, hid_code: 49 },
    // Row 3 (bit 0x08) — 13 keys
    KeyDef { id: 29, row: 3, col: 0, label: "CAPS", shift: "", width_x100: 175, hid_code: 57 },
    KeyDef { id: 30, row: 3, col: 2, label: "A", shift: "", width_x100: 100, hid_code: 4 },
    KeyDef { id: 31, row: 3, col: 3, label: "S", shift: "", width_x100: 100, hid_code: 22 },
    KeyDef { id: 32, row: 3, col: 4, label: "D", shift: "", width_x100: 100, hid_code: 7 },
    KeyDef { id: 33, row: 3, col: 5, label: "F", shift: "", width_x100: 100, hid_code: 9 },
    KeyDef { id: 34, row: 3, col: 6, label: "G", shift: "", width_x100: 100, hid_code: 10 },
    KeyDef { id: 35, row: 3, col: 7, label: "H", shift: "", width_x100: 100, hid_code: 11 },
    KeyDef { id: 36, row: 3, col: 8, label: "J", shift: "", width_x100: 100, hid_code: 13 },
    KeyDef { id: 37, row: 3, col: 9, label: "K", shift: "", width_x100: 100, hid_code: 14 },
    KeyDef { id: 38, row: 3, col: 10, label: "L", shift: "", width_x100: 100, hid_code: 15 },
    KeyDef { id: 39, row: 3, col: 11, label: ";", shift: ":", width_x100: 100, hid_code: 51 },
    KeyDef { id: 40, row: 3, col: 12, label: "'", shift: "\"", width_x100: 100, hid_code: 52 },
    KeyDef { id: 41, row: 3, col: 14, label: "ENTER", shift: "", width_x100: 225, hid_code: 40 },
    // Row 4 (bit 0x10) — 12 keys
    KeyDef { id: 42, row: 4, col: 0, label: "LSHIFT", shift: "", width_x100: 225, hid_code: 225 },
    KeyDef { id: 43, row: 4, col: 2, label: "Z", shift: "", width_x100: 100, hid_code: 29 },
    KeyDef { id: 44, row: 4, col: 3, label: "X", shift: "", width_x100: 100, hid_code: 27 },
    KeyDef { id: 45, row: 4, col: 4, label: "C", shift: "", width_x100: 100, hid_code: 6 },
    KeyDef { id: 46, row: 4, col: 5, label: "V", shift: "", width_x100: 100, hid_code: 25 },
    KeyDef { id: 47, row: 4, col: 6, label: "B", shift: "", width_x100: 100, hid_code: 5 },
    KeyDef { id: 48, row: 4, col: 7, label: "N", shift: "", width_x100: 100, hid_code: 17 },
    KeyDef { id: 49, row: 4, col: 8, label: "M", shift: "", width_x100: 100, hid_code: 16 },
    KeyDef { id: 50, row: 4, col: 9, label: ",", shift: "<", width_x100: 100, hid_code: 54 },
    KeyDef { id: 51, row: 4, col: 10, label: ".", shift: ">", width_x100: 100, hid_code: 55 },
    KeyDef { id: 52, row: 4, col: 11, label: "/", shift: "?", width_x100: 100, hid_code: 56 },
    KeyDef { id: 53, row: 4, col: 12, label: "RSHIFT", shift: "", width_x100: 275, hid_code: 229 },
    // Row 5 (bit 0x20) — 8 keys
    KeyDef { id: 54, row: 5, col: 0, label: "LCTRL", shift: "", width_x100: 125, hid_code: 224 },
    KeyDef { id: 55, row: 5, col: 1, label: "LWIN", shift: "", width_x100: 125, hid_code: 227 },
    KeyDef { id: 56, row: 5, col: 2, label: "LALT", shift: "", width_x100: 125, hid_code: 226 },
    KeyDef { id: 57, row: 5, col: 6, label: "SPACE", shift: "", width_x100: 625, hid_code: 44 },
    KeyDef { id: 58, row: 5, col: 9, label: "RALT", shift: "", width_x100: 125, hid_code: 230 },
    KeyDef { id: 59, row: 5, col: 10, label: "FN", shift: "", width_x100: 125, hid_code: 0 },
    KeyDef { id: 60, row: 5, col: 11, label: "MENU", shift: "", width_x100: 125, hid_code: 101 },
    KeyDef { id: 61, row: 5, col: 12, label: "RCTRL", shift: "", width_x100: 125, hid_code: 228 },
];

pub fn find_key_by_id(id: u8) -> Option<&'static KeyDef> {
    KEYS_7153_AUSXHERGB.iter().find(|k| k.id == id)
}

pub fn find_key_by_rc(row: u8, col: u8) -> Option<&'static KeyDef> {
    KEYS_7153_AUSXHERGB
        .iter()
        .find(|k| k.row == row && k.col == col)
}

pub fn find_key_by_label(label: &str) -> Option<&'static KeyDef> {
    let u = label.trim().to_ascii_uppercase();
    KEYS_7153_AUSXHERGB.iter().find(|k| {
        k.label == u
            || match u.as_str() {
                "BACKSPACE" | "BACK" | "BS" => k.label == "BKSP",
                "RET" | "RETURN" => k.label == "ENTER",
                "CAPSLOCK" | "CAPS_LOCK" => k.label == "CAPS",
                "SPC" | "SPACEBAR" => k.label == "SPACE",
                "L_SHIFT" => k.label == "LSHIFT",
                "R_SHIFT" => k.label == "RSHIFT",
                "L_CTRL" | "CTRL" => k.label == "LCTRL",
                "R_CTRL" => k.label == "RCTRL",
                "L_ALT" | "ALT" => k.label == "LALT",
                "R_ALT" => k.label == "RALT",
                "L_WIN" | "WIN" | "SUPER" | "GUI" => k.label == "LWIN",
                "APPS" | "CONTEXT" => k.label == "MENU",
                "BSLASH" | "BACKSLASH" => k.label == "\\",
                "ESCAPE" => k.label == "ESC",
                _ => false,
            }
    })
}

/// Device metadata parsed from startup identity / `0x21/18` queries.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct DeviceSummary {
    pub identity: Option<String>,
    pub build_date: Option<String>,
    pub token: Option<String>,
    pub max_travel_x10: Option<u8>,
    pub speed: Option<u8>,
    pub rate: Option<u8>,
}

/// Qt signal names observed in E-YOOSO.exe binary strings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// onQN9080Recv0x0bCmd
    Qn9080Recv0x0B = 0x0B,
    /// sigWaitForDataReturn_0x0d
    DataReturn0x0D = 0x0D,
    /// onSendLightSynchronize0x17Cmd
    LightSync0x17 = 0x17,
    /// onRuningOnboard0x18Cmd
    Onboard0x18 = 0x18,
    /// onRuningOnboard0x19Cmd
    Onboard0x19 = 0x19,
    /// Magnetic actuation / rapid-trigger (internal 0x29 -> wire 0x21)
    Magnetic0x21 = 0x21,
}

impl Command {
    pub fn all() -> &'static [(u8, &'static str)] {
        &[
            (0x04, "write key 1"),
            (0x05, "write key 2"),
            (0x06, "write media"),
            (0x07, "keyboard RGB lighting"),
            (0x08, "side / atmosphere lighting"),
            (0x09, "custom per-key RGB"),
            (0x0B, "QN9080 recv / status"),
            (0x0D, "identity / build date"),
            (0x0F, "LED stream"),
            (0x13, "mouse key remap"),
            (0x14, "system (sleep / Win lock / factory reset)"),
            (0x15, "token request"),
            (0x17, "light synchronize"),
            (0x18, "onboard download part A"),
            (0x19, "onboard download part B"),
            (0x21, "magnetic axis sensitivity & rapid trigger"),
            (0x22, "senior key"),
        ]
    }
}

// ---------------------------------------------------------------------------
// Read-only feature-report exploration (diagnostic only; this family answers
// no feature reports).
// ---------------------------------------------------------------------------

pub fn probe_features(dev: &OpenDevice, max_id: u8, len: usize) -> Vec<(u8, Vec<u8>)> {
    let mut hits = Vec::new();
    for id in 0..=max_id {
        if let Some(buf) = dev.try_get_feature(id, len) {
            hits.push((id, buf));
        }
    }
    hits
}

pub const DEFAULT_PROBE_LEN: usize = DEFAULT_FEATURE_LEN;

// ---------------------------------------------------------------------------
// Command 0x21 packet builders (6x22 matrix model, verified 2026-12-26).
// ---------------------------------------------------------------------------

/// Packet skeleton for command `0x21`: report ID `0x01`, command `0x21`,
/// sub-header `0x18` at byte 5.
fn magnetic_base() -> [u8; 64] {
    let mut r = [0u8; 64];
    r[0] = 0x01;
    r[1] = 0x21;
    r[5] = 0x18;
    r
}

/// Validate and set `(row, col)` in the 22-byte matrix bitmap (`pkt[7 + col] |= 1 << row`).
pub fn set_matrix_bit(pkt: &mut [u8; 64], row: u8, col: u8) -> Result<()> {
    if (row as usize) >= MATRIX_ROWS || (col as usize) >= MATRIX_COLS {
        anyhow::bail!(
            "matrix cell ({row}, {col}) out of range (rows 0..{}, cols 0..{})",
            MATRIX_ROWS,
            MATRIX_COLS
        );
    }
    pkt[7 + col as usize] |= 1u8 << row;
    Ok(())
}

/// Magnetic session opener (`18 02`) carrying one `(row, col)` cell.
pub fn magnetic_open_cell(row: u8, col: u8) -> Result<[u8; 64]> {
    magnetic_open_cells(&[(row, col)])
}

/// Magnetic session opener (`18 02`) carrying a set of `(row, col)` cells.
pub fn magnetic_open_cells(cells: &[(u8, u8)]) -> Result<[u8; 64]> {
    let mut r = magnetic_base();
    r[6] = 0x02;
    for &(row, col) in cells {
        set_matrix_bit(&mut r, row, col)?;
    }
    Ok(r)
}

/// Matrix cell select (`E-YOOSO.exe` `0046E900`): `[01 21 00 00 00 18 05 <row> <col>]`.
pub fn magnetic_select_rc(row: u8, col: u8) -> [u8; 64] {
    let mut r = magnetic_base();
    r[6] = 0x05;
    r[7] = row;
    r[8] = col;
    r
}

/// Write packet (`18 <mode>`) targeting one `(row, col)` cell with full
/// `(trigger, reset, qt_press, qt_release)` fields at bytes 29..=32.
pub fn magnetic_write_cell(row: u8, col: u8, rec: KeyRecord) -> Result<[u8; 64]> {
    magnetic_write_cells(&[(row, col)], rec)
}

/// Write packet (`18 <mode>`) targeting multiple `(row, col)` cells in one
/// matrix bitmap (matches `E-YOOSO.exe` `0046E2D0`).
pub fn magnetic_write_cells(cells: &[(u8, u8)], rec: KeyRecord) -> Result<[u8; 64]> {
    if !matches!(
        rec.mode,
        MODE_NORMAL | MODE_SEPARATE | MODE_RT | MODE_RT_SEPARATE
    ) {
        anyhow::bail!(
            "invalid magnetic write mode 0x{:02x} (expected 0x00, 0x01, 0x0c, or 0x0d)",
            rec.mode
        );
    }
    if !(TRAVEL_X10_MIN..=TRAVEL_X10_MAX).contains(&rec.trigger_x10)
        || !(TRAVEL_X10_MIN..=TRAVEL_X10_MAX).contains(&rec.reset_x10)
    {
        anyhow::bail!(
            "trigger/reset out of range (expected {}..={} in 0.1mm, got {}/{})",
            TRAVEL_X10_MIN,
            TRAVEL_X10_MAX,
            rec.trigger_x10,
            rec.reset_x10
        );
    }
    if rec.qt_press_x10 > TRAVEL_X10_MAX || rec.qt_release_x10 > TRAVEL_X10_MAX {
        anyhow::bail!(
            "qt_press/qt_release out of range (expected 0..={} in 0.1mm, got {}/{})",
            TRAVEL_X10_MAX,
            rec.qt_press_x10,
            rec.qt_release_x10
        );
    }
    let mut r = magnetic_base();
    r[6] = rec.mode;
    for &(row, col) in cells {
        set_matrix_bit(&mut r, row, col)?;
    }
    r[29] = rec.trigger_x10;
    r[30] = rec.reset_x10;
    r[31] = rec.qt_press_x10;
    r[32] = rec.qt_release_x10;
    Ok(r)
}

/// Query max travel (`18 04`). Device replies `01 21 00 00 00 02 04 <max_x10>`.
pub fn magnetic_query_max_travel() -> [u8; 64] {
    let mut r = magnetic_base();
    r[6] = 0x04;
    r
}

/// Query speed setting (`18 0a`). Device replies `01 21 00 00 00 02 0a <val>`.
pub fn magnetic_query_speed() -> [u8; 64] {
    let mut r = magnetic_base();
    r[6] = 0x0a;
    r
}

/// Query rate setting (`18 09`). Device replies `01 21 00 00 00 02 09 <val>`.
pub fn magnetic_query_rate() -> [u8; 64] {
    let mut r = magnetic_base();
    r[6] = 0x09;
    r
}

/// Query calibrated-key bitmap (`18 08 01 00`). Device replies with
/// `01 21 00 00 00 .. 08 <status> <bitmap[22]>`.
pub fn magnetic_query_calibrated() -> [u8; 64] {
    let mut r = magnetic_base();
    r[6] = 0x08;
    r[7] = 0x01;
    r[8] = 0x00;
    r
}

/// Set scan speed / anti-shake (`E-YOOSO.exe` `0046EA50`): `[01 21 00 00 00 18 0a 01 <val>]`.
pub fn magnetic_set_speed(val: u8) -> [u8; 64] {
    let mut r = magnetic_base();
    r[6] = 0x0a;
    r[7] = 0x01;
    r[8] = val;
    r
}

/// Set polling/report rate (`E-YOOSO.exe` `0046EC30`): `[01 21 00 00 00 18 09 01 <val>]`.
pub fn magnetic_set_rate(val: u8) -> [u8; 64] {
    let mut r = magnetic_base();
    r[6] = 0x09;
    r[7] = 0x01;
    r[8] = val;
    r
}

/// Calibration control (`E-YOOSO.exe` `0046F470`): `[01 21 00 00 00 18 07 <status>]`.
pub fn magnetic_cal_control(status: u8) -> [u8; 64] {
    let mut r = magnetic_base();
    r[6] = 0x07;
    r[7] = status;
    r
}

/// Reset / exit calibration (`E-YOOSO.exe` `00478600`): `[01 21 00 00 00 18 03]`.
pub fn magnetic_cal_reset() -> [u8; 64] {
    let mut r = magnetic_base();
    r[6] = 0x03;
    r
}

// --- Legacy Row-1 helpers kept only for `write_exp.rs` historical scenarios ---

pub const WRITE_MAX_KEY: u8 = 21;

pub fn key_bitmap_byte(key: u8) -> Option<usize> {
    if key <= WRITE_MAX_KEY {
        Some(key as usize + 7)
    } else {
        None
    }
}

pub fn magnetic_open(key: u8) -> [u8; 64] {
    let mut r = magnetic_base();
    r[6] = 0x02;
    if let Some(i) = key_bitmap_byte(key) {
        r[i] = 0x02; // row 1 bit
    }
    r
}

pub fn magnetic_select(key: u8) -> [u8; 64] {
    magnetic_select_rc(0x01, key)
}

pub fn magnetic_write(trigger_x10: u8, reset_x10: u8, key: u8) -> [u8; 64] {
    let mut r = magnetic_base();
    r[6] = MODE_NORMAL;
    if let Some(i) = key_bitmap_byte(key) {
        r[i] = 0x02; // row 1 bit
    }
    r[29] = trigger_x10;
    r[30] = reset_x10;
    r
}

// --- Answer parsers ---

/// Parse a `0x21 / 0x04 / 0x05` query answer into a `KeyRecord`.
/// Shape: `01 21 00 00 00 04 05 <mode> <trigger> <reset> <qt_press> <qt_release> ...`
pub fn parse_answer_record(buf: &[u8]) -> Option<KeyRecord> {
    if buf.len() >= 12
        && buf[0] == 0x01
        && buf[1] == 0x21
        && buf[5] == 0x04
        && buf[6] == 0x05
    {
        return Some(KeyRecord {
            mode: buf[7],
            trigger_x10: buf[8],
            reset_x10: buf[9],
            qt_press_x10: buf[10],
            qt_release_x10: buf[11],
        });
    }
    None
}

pub fn parse_query_answer(buf: &[u8]) -> Option<(u8, u8)> {
    parse_answer_record(buf).map(|r| (r.trigger_x10, r.reset_x10))
}

/// Parse a `0x21 / 0x02` scalar query answer (`18 04`, `18 09`, `18 0a`).
pub fn parse_scalar_answer(buf: &[u8]) -> Option<(u8, u8)> {
    if buf.len() >= 8
        && buf[0] == 0x01
        && buf[1] == 0x21
        && buf[5] == 0x02
    {
        return Some((buf[6], buf[7]));
    }
    None
}

/// Parse a `0x21 / 0x08` calibrated-keys matrix answer into `(status, Vec<(row, col)>)`.
pub fn parse_calibrated_answer(buf: &[u8]) -> Option<(u8, Vec<(u8, u8)>)> {
    if buf.len() >= 30 && buf[0] == 0x01 && buf[1] == 0x21 && buf[6] == 0x08 {
        let status = buf[7];
        let mut cells = Vec::new();
        for col in 0..MATRIX_COLS {
            let mask = buf[8 + col];
            if mask == 0 {
                continue;
            }
            for row in 0..MATRIX_ROWS {
                if (mask & (1u8 << row)) != 0 {
                    cells.push((row as u8, col as u8));
                }
            }
        }
        return Some((status, cells));
    }
    None
}

fn parse_ascii_payload(buf: &[u8], start: usize) -> Option<String> {
    if buf.len() <= start {
        return None;
    }
    let slice = &buf[start..];
    let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
    let text = std::str::from_utf8(&slice[..end]).ok()?.trim().to_string();
    if text.is_empty() { None } else { Some(text) }
}

/// Update `summary` from any startup response packet (`0x0d`, `0x15`, `0x21/02`).
pub fn ingest_summary_packet(summary: &mut DeviceSummary, buf: &[u8]) {
    if buf.len() < 8 || buf[0] != 0x01 {
        return;
    }
    match buf[1] {
        0x0D => {
            if buf[4] == 0x00 {
                if let Some(s) = parse_ascii_payload(buf, 6) {
                    summary.identity = Some(s);
                }
            } else if buf[4] == 0x01 {
                if let Some(s) = parse_ascii_payload(buf, 6) {
                    summary.build_date = Some(s);
                }
            }
        }
        0x15 => {
            if let Some(s) = parse_ascii_payload(buf, 6) {
                summary.token = Some(s);
            }
        }
        0x21 => {
            if let Some((sub, val)) = parse_scalar_answer(buf) {
                match sub {
                    0x04 => summary.max_travel_x10 = Some(val),
                    0x0A => summary.speed = Some(val),
                    0x09 => summary.rate = Some(val),
                    _ => {}
                }
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// Transport trait & session sequences.
// ---------------------------------------------------------------------------

pub trait Transport {
    fn write_output_report(&self, data: &[u8]) -> Result<usize>;
    fn read_timeout(&self, buf: &mut [u8], ms: i32) -> Result<usize>;
}

impl Transport for OpenDevice {
    fn write_output_report(&self, data: &[u8]) -> Result<usize> {
        OpenDevice::write_output_report(self, data)
    }
    fn read_timeout(&self, buf: &mut [u8], ms: i32) -> Result<usize> {
        OpenDevice::read_timeout(self, buf, ms)
    }
}

pub mod session {
    use super::*;
    use std::thread::sleep;
    use std::time::Duration;

    pub use super::{MATRIX_COLS, MATRIX_ROWS};

    pub const KEY_COUNT: u8 = 61;
    /// Device-accepted travel range in millimeters.
    pub const MM_MIN: f32 = 0.1;
    pub const MM_MAX: f32 = 4.0;
    /// Historically conservative range (0.2 mm Rapid Trigger keys are in daily use).
    pub const MM_SAFE_MIN: f32 = 0.2;
    pub const MM_SAFE_MAX: f32 = 4.0;

    /// LED stream packet (cmd 0x0F).
    pub fn led_stream(k: u8) -> [u8; 64] {
        let mut r = [0u8; 64];
        r[0] = 0x01;
        r[1] = 0x0F;
        r[2] = 0x00;
        r[3] = k;
        r[4] = if k == 7 { 0x12 } else { 0x36 };
        r
    }

    pub fn pkt(cmd: u8, extra: &[(usize, u8)]) -> [u8; 64] {
        let mut r = [0u8; 64];
        r[0] = 0x01;
        r[1] = cmd;
        for (i, v) in extra {
            r[*i] = *v;
        }
        r
    }

    /// Startup suite matching the captured vendor order (including `18 04`, `18 0a`, `18 09`).
    pub fn startup_suite() -> Vec<[u8; 64]> {
        vec![
            pkt(0x0D, &[]),
            pkt(0x15, &[]),
            pkt(0x07, &[(2, 0x01)]),
            pkt(0x08, &[(2, 0x01)]),
            pkt(0x0A, &[]),
            magnetic_query_max_travel(),
            magnetic_query_speed(),
            magnetic_query_rate(),
            pkt(0x02, &[]),
            pkt(0x0E, &[]),
            pkt(0x14, &[(2, 0x02), (4, 0x01)]),
            pkt(0x17, &[(5, 0x01), (6, 0x01)]),
            pkt(0x01, &[(5, 0x01)]),
        ]
    }

    pub fn mm_to_x10(mm: f32) -> u8 {
        if !mm.is_finite() {
            return 0;
        }
        (mm * 10.0).round().clamp(0.0, 255.0) as u8
    }

    #[derive(Default, Clone)]
    pub struct Trace {
        pub notes: Vec<String>,
        pub sent: Vec<String>,
        pub recv: Vec<String>,
    }

    const TRACE_CAP: usize = 512;

    impl Trace {
        pub fn note(&mut self, s: impl Into<String>) {
            push_capped(&mut self.notes, s.into());
        }
        fn sent(&mut self, p: &[u8]) {
            push_capped(&mut self.sent, hex::encode(p));
        }
        fn recv(&mut self, p: &[u8]) {
            push_capped(&mut self.recv, hex::encode(p));
        }
    }

    fn push_capped(v: &mut Vec<String>, s: String) {
        if v.len() >= TRACE_CAP {
            v.remove(0);
        }
        v.push(s);
    }

    fn write(t: &dyn Transport, tr: &mut Trace, p: &[u8; 64]) -> Result<()> {
        t.write_output_report(p)?;
        tr.sent(p);
        Ok(())
    }

    fn pump(t: &dyn Transport, n: usize, tr: &mut Trace) -> Result<()> {
        for i in 0..n {
            write(t, tr, &led_stream((i % 8) as u8))?;
            sleep(Duration::from_millis(20));
        }
        Ok(())
    }

    fn drain(t: &dyn Transport, n: usize, tr: &mut Trace) {
        let mut buf = [0u8; 64];
        for _ in 0..n {
            match t.read_timeout(&mut buf, 50) {
                Ok(0) | Err(_) => break,
                Ok(m) => tr.recv(&buf[..m.min(buf.len())]),
            }
        }
    }

    /// Startup suite + stream burst; returns parsed device metadata.
    pub fn init_session_info(t: &dyn Transport, tr: &mut Trace) -> Result<DeviceSummary> {
        let mut summary = DeviceSummary::default();
        let mut buf = [0u8; 64];
        // Drop anything stale queued before our session starts.
        quiet_drain(t, tr);
        for s in startup_suite() {
            write(t, tr, &s)?;
            sleep(Duration::from_millis(70));
            for _ in 0..6 {
                match t.read_timeout(&mut buf, 50) {
                    Ok(0) | Err(_) => break,
                    Ok(m) => {
                        let m = m.min(buf.len());
                        tr.recv(&buf[..m]);
                        ingest_summary_packet(&mut summary, &buf[..m]);
                    }
                }
            }
        }
        pump(t, 2, tr)?;
        tr.note(format!(
            "session initialized{}",
            summary
                .identity
                .as_deref()
                .map(|id| format!(" ({id})"))
                .unwrap_or_default()
        ));
        Ok(summary)
    }

    pub fn init_session(t: &dyn Transport, tr: &mut Trace) -> Result<()> {
        let _ = init_session_info(t, tr)?;
        Ok(())
    }

    /// Query calibrated-keys matrix (`18 08 01 00`). Read-only.
    pub fn query_calibrated(t: &dyn Transport, tr: &mut Trace) -> Result<(u8, Vec<(u8, u8)>)> {
        let mut buf = [0u8; 64];
        quiet_drain(t, tr);
        write(t, tr, &magnetic_query_calibrated())?;
        let deadline = std::time::Instant::now() + Duration::from_millis(500);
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
                    tr.recv(&buf[..m]);
                    if let Some(res) = parse_calibrated_answer(&buf[..m]) {
                        return Ok(res);
                    }
                }
                Err(e) => anyhow::bail!("read: {e:#}"),
            }
        }
        Err(anyhow::anyhow!("no answer to calibrated-keys query (18 08)"))
    }

    fn query_scalar(t: &dyn Transport, tr: &mut Trace, query: [u8; 64], sub: u8) -> Result<u8> {
        let mut buf = [0u8; 64];
        quiet_drain(t, tr);
        write(t, tr, &query)?;
        let deadline = std::time::Instant::now() + Duration::from_millis(500);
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
                    tr.recv(&buf[..m]);
                    if let Some((s, v)) = parse_scalar_answer(&buf[..m]) {
                        if s == sub {
                            return Ok(v);
                        }
                    }
                }
                Err(e) => anyhow::bail!("read: {e:#}"),
            }
        }
        Err(anyhow::anyhow!("no scalar answer for subcommand 0x{sub:02x}"))
    }

    /// Set polling rate (`18 09 01 <val>`) and read back `18 09`.
    pub fn set_rate(t: &dyn Transport, val: u8, tr: &mut Trace) -> Result<u8> {
        write(t, tr, &magnetic_set_rate(val))?;
        sleep(Duration::from_millis(120));
        let back = query_scalar(t, tr, magnetic_query_rate(), 0x09)?;
        tr.note(format!("set rate <- {val}, read-back = {back}"));
        Ok(back)
    }

    /// Set scan speed / anti-shake (`18 0a 01 <val>`) and read back `18 0a`.
    pub fn set_speed(t: &dyn Transport, val: u8, tr: &mut Trace) -> Result<u8> {
        write(t, tr, &magnetic_set_speed(val))?;
        sleep(Duration::from_millis(120));
        let back = query_scalar(t, tr, magnetic_query_speed(), 0x0a)?;
        tr.note(format!("set speed <- {val}, read-back = {back}"));
        Ok(back)
    }

    /// Reset / exit calibration state (`18 03`).
    pub fn cal_reset(t: &dyn Transport, tr: &mut Trace) -> Result<()> {
        write(t, tr, &magnetic_cal_reset())?;
        sleep(Duration::from_millis(120));
        quiet_drain(t, tr);
        tr.note("calibration reset (18 03)");
        Ok(())
    }

    fn quiet_drain(t: &dyn Transport, tr: &mut Trace) {
        let mut buf = [0u8; 64];
        let mut empties = 0u8;
        for _ in 0..10 {
            if empties >= 2 {
                break;
            }
            match t.read_timeout(&mut buf, 20) {
                Ok(0) | Err(_) => empties += 1,
                Ok(m) => {
                    tr.recv(&buf[..m.min(buf.len())]);
                    empties = 0;
                }
            }
        }
    }

    fn read_cell_once(t: &dyn Transport, row: u8, col: u8, tr: &mut Trace) -> Result<KeyRecord> {
        let mut buf = [0u8; 64];
        for _attempt in 0..3 {
            write(t, tr, &magnetic_select_rc(row, col))?;
            let deadline = std::time::Instant::now() + Duration::from_millis(250);
            loop {
                let remaining = deadline.saturating_duration_since(std::time::Instant::now());
                if remaining.is_zero() {
                    break;
                }
                let wait_ms = remaining.as_millis().clamp(1, i32::MAX as u128) as i32;
                match t.read_timeout(&mut buf, wait_ms) {
                    Ok(0) => continue,
                    Ok(m) => {
                        let m = m.min(buf.len());
                        tr.recv(&buf[..m]);
                        if let Some(rec) = parse_answer_record(&buf[..m]) {
                            return Ok(rec);
                        }
                    }
                    Err(e) => anyhow::bail!("read: {e:#}"),
                }
            }
        }
        Err(anyhow::anyhow!("no answer for cell ({row}, {col})"))
    }

    /// Read one `(row, col)` matrix cell with double-read confirmation (and a
    /// third-read tie-breaker on disagreement). Returns `(record, suspect)`.
    pub fn read_cell_checked(
        t: &dyn Transport,
        row: u8,
        col: u8,
        tr: &mut Trace,
    ) -> Result<(KeyRecord, bool)> {
        if (row as usize) >= MATRIX_ROWS || (col as usize) >= MATRIX_COLS {
            anyhow::bail!("matrix cell ({row}, {col}) out of range");
        }
        quiet_drain(t, tr);
        let first = read_cell_once(t, row, col, tr)?;
        let second = read_cell_once(t, row, col, tr)?;
        if first == second {
            tr.note(format!(
                "({row},{col}): mode=0x{:02x} trig={:.1}mm rel={:.1}mm qt=({:.1},{:.1})mm",
                first.mode,
                first.trigger_x10 as f32 / 10.0,
                first.reset_x10 as f32 / 10.0,
                first.qt_press_x10 as f32 / 10.0,
                first.qt_release_x10 as f32 / 10.0
            ));
            return Ok((first, false));
        }
        tr.note(format!(
            "({row},{col}): two reads disagreed - taking a third (interference?)"
        ));
        let third = read_cell_once(t, row, col, tr)?;
        let votes = [first, second, third];
        let count = |v: KeyRecord| votes.iter().filter(|x| **x == v).count();
        let best = votes
            .iter()
            .copied()
            .max_by_key(|v| count(*v))
            .expect("3 votes");
        if count(best) >= 2 {
            tr.note(format!(
                "({row},{col}): confirmed by third read mode=0x{:02x} trig={:.1}mm rel={:.1}mm qt=({:.1},{:.1})mm",
                best.mode,
                best.trigger_x10 as f32 / 10.0,
                best.reset_x10 as f32 / 10.0,
                best.qt_press_x10 as f32 / 10.0,
                best.qt_release_x10 as f32 / 10.0
            ));
            return Ok((best, true));
        }
        Err(anyhow::anyhow!(
            "unstable answer for cell ({row}, {col}) (another program may be selecting keys)"
        ))
    }

    pub fn read_cell(t: &dyn Transport, row: u8, col: u8, tr: &mut Trace) -> Result<KeyRecord> {
        read_cell_checked(t, row, col, tr).map(|(r, _)| r)
    }

    /// Read a logical key by ID (`1..=61` in `KEYS_7153_AUSXHERGB`).
    pub fn read_key(t: &dyn Transport, key_id: u8, tr: &mut Trace) -> Result<(u8, u8)> {
        let def = find_key_by_id(key_id)
            .ok_or_else(|| anyhow::anyhow!("unknown key id {key_id} (expected 1..={KEY_COUNT})"))?;
        let rec = read_cell(t, def.row, def.col, tr)?;
        Ok((rec.trigger_x10, rec.reset_x10))
    }

    /// Write a full sensitivity record to one `(row, col)` cell using the
    /// verified `E-YOOSO.exe` matrix sequence:
    /// opener (`18 02`) -> select (`18 05`) -> write (`18 <mode>`) -> `0x17` commit.
    pub fn set_cell(
        t: &dyn Transport,
        row: u8,
        col: u8,
        rec: KeyRecord,
        tr: &mut Trace,
    ) -> Result<()> {
        set_cells(t, &[(row, col)], rec, tr)
    }

    /// Write a single sensitivity record to one or more `(row, col)` cells
    /// in one matrix bitmap (matching `E-YOOSO.exe` `0046E2D0`).
    pub fn set_cells(
        t: &dyn Transport,
        cells: &[(u8, u8)],
        rec: KeyRecord,
        tr: &mut Trace,
    ) -> Result<()> {
        if cells.is_empty() {
            anyhow::bail!("no cells specified");
        }
        let opener = magnetic_open_cells(cells)?;
        let wpkt = magnetic_write_cells(cells, rec)?;

        pump(t, 2, tr)?;
        write(t, tr, &opener)?;
        tr.note(format!("opener 18 02 for {} cell(s)", cells.len()));
        drain(t, 6, tr);
        sleep(Duration::from_millis(150));

        let (r0, c0) = cells[0];
        write(t, tr, &magnetic_select_rc(r0, c0))?;
        tr.note(format!("select ({r0},{c0})"));
        sleep(Duration::from_millis(120));
        drain(t, 6, tr);

        write(t, tr, &wpkt)?;
        tr.note(format!(
            "write mode=0x{:02x} {} cell(s) trig={:.1}mm rel={:.1}mm qt=({:.1},{:.1})mm",
            rec.mode,
            cells.len(),
            rec.trigger_x10 as f32 / 10.0,
            rec.reset_x10 as f32 / 10.0,
            rec.qt_press_x10 as f32 / 10.0,
            rec.qt_release_x10 as f32 / 10.0
        ));
        sleep(Duration::from_millis(150));

        // Commit: E-YOOSO sends light-sync 0x17 after apply.
        write(t, tr, &pkt(0x17, &[(5, 0x01), (6, 0x01)]))?;
        tr.note("light-sync 0x17 commit");
        sleep(Duration::from_millis(150));
        drain(t, 6, tr);
        Ok(())
    }

    /// Legacy Row-1 wrapper kept for `write_exp.rs` scenario 40.
    pub fn set_key(
        t: &dyn Transport,
        key: u8,
        trigger_x10: u8,
        reset_x10: u8,
        tr: &mut Trace,
    ) -> Result<()> {
        let def = find_key_by_id(key)
            .ok_or_else(|| anyhow::anyhow!("unknown key id {key} (expected 1..={KEY_COUNT})"))?;
        let cur = read_cell(t, def.row, def.col, tr)?;
        let rec = KeyRecord::new(
            trigger_x10,
            reset_x10,
            cur.rapid_trigger(),
            cur.qt_press_x10,
            cur.qt_release_x10,
        );
        set_cell(t, def.row, def.col, rec, tr)
    }
}

// ---------------------------------------------------------------------------
// Report decoding (pure parsing, no device I/O).
// ---------------------------------------------------------------------------

pub fn decode_report(hex_str: &str) -> Result<DecodedReport> {
    let bytes = hex::decode(hex_str.trim()).map_err(|e| anyhow::anyhow!("bad hex: {e}"))?;
    if bytes.len() < 2 {
        anyhow::bail!(
            "need at least 2 bytes (report_id + cmd), got {}",
            bytes.len()
        );
    }
    let name = Command::all()
        .iter()
        .find(|(id, _)| *id == bytes[1])
        .map(|(_, n)| *n);
    Ok(DecodedReport {
        report_id: bytes[0],
        cmd: bytes[1],
        cmd_name: name,
        payload: bytes[2..].to_vec(),
        len: bytes.len(),
    })
}

#[derive(Debug, PartialEq, Eq)]
pub struct DecodedReport {
    pub report_id: u8,
    pub cmd: u8,
    pub cmd_name: Option<&'static str>,
    pub payload: Vec<u8>,
    pub len: usize,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, HashSet, VecDeque};
    use std::sync::Mutex;

    #[test]
    fn layout_7153_has_61_unique_cells_and_15u_rows() {
        assert_eq!(KEYS_7153_AUSXHERGB.len(), 61);
        let mut seen_ids = HashSet::new();
        let mut seen_rc = HashSet::new();
        let mut row_widths = [0u16; 6];
        for k in KEYS_7153_AUSXHERGB {
            assert!(seen_ids.insert(k.id), "duplicate id {}", k.id);
            assert!(seen_rc.insert((k.row, k.col)), "duplicate ({},{})", k.row, k.col);
            assert!((1..=5).contains(&k.row));
            assert!(k.col < MATRIX_COLS as u8);
            row_widths[k.row as usize] += k.width_x100;
        }
        for r in 1..=5 {
            assert_eq!(row_widths[r], 1500, "row {r} width sum != 1500");
        }
        // Spot-check key cells against the live 2026-12-26 matrix dump.
        assert_eq!(find_key_by_label("ESC").map(|k| (k.row, k.col)), Some((1, 0)));
        assert_eq!(find_key_by_label("BKSP").map(|k| (k.row, k.col)), Some((1, 14)));
        assert_eq!(find_key_by_label("W").map(|k| (k.row, k.col)), Some((2, 2)));
        assert_eq!(find_key_by_label("A").map(|k| (k.row, k.col)), Some((3, 2)));
        assert_eq!(find_key_by_label("S").map(|k| (k.row, k.col)), Some((3, 3)));
        assert_eq!(find_key_by_label("D").map(|k| (k.row, k.col)), Some((3, 4)));
        assert_eq!(find_key_by_label("ENTER").map(|k| (k.row, k.col)), Some((3, 14)));
        assert_eq!(find_key_by_label("V").map(|k| (k.row, k.col)), Some((4, 5)));
        assert_eq!(find_key_by_label("RSHIFT").map(|k| (k.row, k.col)), Some((4, 12)));
        assert_eq!(find_key_by_label("SPACE").map(|k| (k.row, k.col)), Some((5, 6)));
        assert_eq!(find_key_by_label("RCTRL").map(|k| (k.row, k.col)), Some((5, 12)));
    }

    #[test]
    fn mode_encoding_matches_eyooso_exe() {
        assert_eq!(mode_for(20, 20, false, 0, 0), 0x00);
        assert_eq!(mode_for(15, 25, false, 0, 0), 0x01);
        assert_eq!(mode_for(2, 2, true, 1, 1), 0x0c);
        assert_eq!(mode_for(2, 4, true, 1, 1), 0x0d);
        assert_eq!(mode_for(2, 2, true, 1, 3), 0x0d);
    }

    #[test]
    fn matrix_packet_sets_exact_row_bit_at_col_plus_7() {
        // W = (row=2, col=2) -> byte 9 = 1<<2 = 0x04
        let op = magnetic_open_cell(2, 2).unwrap();
        assert_eq!(op[6], 0x02);
        assert_eq!(op[9], 0x04);
        assert_eq!(op.iter().skip(7).filter(|&&b| b != 0).count(), 1);

        // SPACE = (row=5, col=6) -> byte 13 = 1<<5 = 0x20
        let w = magnetic_write_cell(5, 6, KeyRecord::new(20, 20, true, 1, 1)).unwrap();
        assert_eq!(w[6], 0x0c);
        assert_eq!(w[13], 0x20);
        assert_eq!(&w[29..33], &[20, 20, 1, 1]);

        // Combined {W=(2,2), A=(3,2)} share byte 9 -> 0x04 | 0x08 = 0x0c!
        let batch = magnetic_open_cells(&[(2, 2), (3, 2)]).unwrap();
        assert_eq!(batch[9], 0x0c);

        // Out-of-range rejected cleanly.
        assert!(magnetic_open_cell(6, 0).is_err());
        assert!(magnetic_open_cell(1, 22).is_err());
    }

    #[test]
    fn decode_names_known_cmd() {
        let d = decode_report("00170102").unwrap();
        assert_eq!(d.report_id, 0x00);
        assert_eq!(d.cmd, 0x17);
        assert_eq!(d.cmd_name, Some("light synchronize"));
        assert_eq!(d.payload, vec![0x01, 0x02]);
    }

    #[test]
    fn decode_unknown_cmd_has_no_name() {
        assert_eq!(decode_report("00ff0102").unwrap().cmd_name, None);
    }

    #[test]
    fn decode_rejects_short() {
        assert!(decode_report("00").is_err());
    }

    #[test]
    fn parse_answer_record_decodes_all_five_bytes() {
        let mut buf = [0u8; 64];
        buf[0] = 0x01;
        buf[1] = 0x21;
        buf[5] = 0x04;
        buf[6] = 0x05;
        buf[7] = 0x0c;
        buf[8] = 0x02;
        buf[9] = 0x02;
        buf[10] = 0x01;
        buf[11] = 0x01;
        let rec = parse_answer_record(&buf).unwrap();
        assert_eq!(rec.mode, 0x0c);
        assert_eq!(rec.trigger_x10, 2);
        assert_eq!(rec.reset_x10, 2);
        assert_eq!(rec.qt_press_x10, 1);
        assert_eq!(rec.qt_release_x10, 1);
        assert!(rec.rapid_trigger());
        assert!(!rec.separate());
        assert_eq!(parse_query_answer(&buf), Some((2, 2)));
        buf[5] = 0x00;
        assert_eq!(parse_answer_record(&buf), None);
    }

    #[test]
    fn parse_identity_and_scalars() {
        let mut s = DeviceSummary::default();
        let mut id = [0u8; 64];
        id[0] = 0x01;
        id[1] = 0x0D;
        id[4] = 0x00;
        let text = b"M484,20,KB,FR,7153_AUSXHERGB,V1.11.04";
        id[5] = text.len() as u8;
        id[6..6 + text.len()].copy_from_slice(text);
        ingest_summary_packet(&mut s, &id);
        assert_eq!(s.identity.as_deref(), Some("M484,20,KB,FR,7153_AUSXHERGB,V1.11.04"));

        let mut max = [0u8; 64];
        max[0] = 0x01;
        max[1] = 0x21;
        max[5] = 0x02;
        max[6] = 0x04;
        max[7] = 0x28;
        ingest_summary_packet(&mut s, &max);
        assert_eq!(s.max_travel_x10, Some(40));
    }

    #[test]
    fn parse_calibrated_matrix_answer() {
        let mut buf = [0u8; 64];
        buf[0] = 0x01;
        buf[1] = 0x21;
        buf[6] = 0x08;
        buf[7] = 0x01;
        buf[8 + 2] = (1 << 2) | (1 << 3); // (2,2)=W, (3,2)=A
        buf[8 + 6] = 1 << 5; // (5,6)=SPACE
        let (st, cells) = parse_calibrated_answer(&buf).unwrap();
        assert_eq!(st, 1);
        assert_eq!(cells, vec![(2, 2), (3, 2), (5, 6)]);
    }

    // --- Fake 6x22 matrix device matching real hardware ---

    struct FakeMatrixDevice {
        cells: Mutex<HashMap<(u8, u8), KeyRecord>>,
        armed: Mutex<HashSet<(u8, u8)>>,
        pending: Mutex<VecDeque<Vec<u8>>>,
    }

    impl FakeMatrixDevice {
        fn new() -> Self {
            let mut cells = HashMap::new();
            for k in KEYS_7153_AUSXHERGB {
                cells.insert((k.row, k.col), KeyRecord::normal(20, 20));
            }
            cells.insert((2, 2), KeyRecord::new(2, 2, true, 1, 1)); // W
            cells.insert((3, 2), KeyRecord::new(2, 2, true, 1, 1)); // A
            cells.insert((4, 5), KeyRecord::normal(15, 15)); // V
            Self {
                cells: Mutex::new(cells),
                armed: Mutex::new(HashSet::new()),
                pending: Mutex::new(VecDeque::new()),
            }
        }
    }

    impl Transport for FakeMatrixDevice {
        fn write_output_report(&self, data: &[u8]) -> Result<usize> {
            assert_eq!(data.len(), 64);
            if data[1] != 0x21 || data[5] != 0x18 {
                return Ok(64);
            }
            match data[6] {
                0x05 => {
                    let row = data[7];
                    let col = data[8];
                    let rec = *self
                        .cells
                        .lock()
                        .unwrap()
                        .get(&(row, col))
                        .unwrap_or(&KeyRecord::normal(20, 20));
                    let mut ans = [0u8; 64];
                    ans[0] = 0x01;
                    ans[1] = 0x21;
                    ans[5] = 0x04;
                    ans[6] = 0x05;
                    ans[7] = rec.mode;
                    ans[8] = rec.trigger_x10;
                    ans[9] = rec.reset_x10;
                    ans[10] = rec.qt_press_x10;
                    ans[11] = rec.qt_release_x10;
                    self.pending.lock().unwrap().push_back(ans.to_vec());
                }
                0x02 => {
                    let mut armed = self.armed.lock().unwrap();
                    for col in 0..MATRIX_COLS {
                        let mask = data[7 + col];
                        for row in 0..MATRIX_ROWS {
                            if (mask & (1 << row)) != 0 {
                                armed.insert((row as u8, col as u8));
                            }
                        }
                    }
                }
                MODE_NORMAL | MODE_SEPARATE | MODE_RT | MODE_RT_SEPARATE => {
                    let mode = data[6];
                    let rec = KeyRecord {
                        mode,
                        trigger_x10: data[29],
                        reset_x10: data[30],
                        qt_press_x10: data[31],
                        qt_release_x10: data[32],
                    };
                    let armed = self.armed.lock().unwrap();
                    let mut cells = self.cells.lock().unwrap();
                    for col in 0..MATRIX_COLS {
                        let mask = data[7 + col];
                        for row in 0..MATRIX_ROWS {
                            let rc = (row as u8, col as u8);
                            if (mask & (1 << row)) != 0 && armed.contains(&rc) {
                                cells.insert(rc, rec);
                            }
                        }
                    }
                }
                _ => {}
            }
            Ok(64)
        }

        fn read_timeout(&self, buf: &mut [u8], _ms: i32) -> Result<usize> {
            match self.pending.lock().unwrap().pop_front() {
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
    fn set_cell_targets_exact_row_and_col_only() {
        let dev = FakeMatrixDevice::new();
        let mut tr = session::Trace::default();
        // Write SPACE (5,6) and RCTRL (5,12) — both previously unreachable!
        let rec = KeyRecord::new(14, 18, true, 2, 3);
        session::set_cell(&dev, 5, 6, rec, &mut tr).unwrap();
        assert_eq!(session::read_cell(&dev, 5, 6, &mut tr).unwrap(), rec);
        assert_eq!(
            session::read_cell(&dev, 5, 12, &mut tr).unwrap(),
            KeyRecord::normal(20, 20)
        );
        // Neighbors sharing col=6 (e.g. G=(3,6), B=(4,6)) must be untouched.
        assert_eq!(
            session::read_cell(&dev, 3, 6, &mut tr).unwrap(),
            KeyRecord::normal(20, 20)
        );
        assert_eq!(
            session::read_cell(&dev, 4, 6, &mut tr).unwrap(),
            KeyRecord::normal(20, 20)
        );
    }

    #[test]
    fn set_cells_batches_multiple_rows_and_cols() {
        let dev = FakeMatrixDevice::new();
        let mut tr = session::Trace::default();
        let rec = KeyRecord::new(5, 5, true, 1, 1);
        session::set_cells(&dev, &[(2, 2), (3, 2), (3, 3), (3, 4)], rec, &mut tr).unwrap();
        for (r, c) in [(2, 2), (3, 2), (3, 3), (3, 4)] {
            assert_eq!(session::read_cell(&dev, r, c, &mut tr).unwrap(), rec);
        }
        assert_eq!(
            session::read_cell(&dev, 3, 5, &mut tr).unwrap(),
            KeyRecord::normal(20, 20)
        );
    }

    #[test]
    fn bare_write_without_opener_is_ignored() {
        let dev = FakeMatrixDevice::new();
        let wpkt = magnetic_write_cell(2, 1, KeyRecord::normal(10, 10)).unwrap();
        dev.write_output_report(&wpkt).unwrap();
        let mut tr = session::Trace::default();
        assert_eq!(
            session::read_cell(&dev, 2, 1, &mut tr).unwrap(),
            KeyRecord::normal(20, 20)
        );
    }

    struct Interfered {
        inner: FakeMatrixDevice,
        one_shot: bool,
        fired: Mutex<bool>,
        n: Mutex<u8>,
    }

    impl Transport for Interfered {
        fn write_output_report(&self, data: &[u8]) -> Result<usize> {
            if data.len() == 64 && data[1] == 0x21 && data[5] == 0x18 && data[6] == 0x05 {
                let inject = if self.one_shot {
                    let mut f = self.fired.lock().unwrap();
                    let fresh = !*f;
                    *f = true;
                    fresh
                } else {
                    true
                };
                if inject {
                    let mut n = self.n.lock().unwrap();
                    *n += 1;
                    let v = 30 + *n;
                    let mut ans = [0u8; 64];
                    ans[0] = 0x01;
                    ans[1] = 0x21;
                    ans[5] = 0x04;
                    ans[6] = 0x05;
                    ans[8] = v;
                    ans[9] = v;
                    self.inner.pending.lock().unwrap().push_back(ans.to_vec());
                }
            }
            self.inner.write_output_report(data)
        }
        fn read_timeout(&self, buf: &mut [u8], ms: i32) -> Result<usize> {
            self.inner.read_timeout(buf, ms)
        }
    }

    #[test]
    fn read_cell_recovers_from_single_stray_answer() {
        let dev = Interfered {
            inner: FakeMatrixDevice::new(),
            one_shot: true,
            fired: Mutex::new(false),
            n: Mutex::new(0),
        };
        let mut tr = session::Trace::default();
        let (rec, suspect) = session::read_cell_checked(&dev, 3, 2, &mut tr).unwrap();
        assert!(suspect);
        assert_eq!(rec, KeyRecord::new(2, 2, true, 1, 1));
    }

    #[test]
    fn read_cell_fails_on_constant_interference() {
        let dev = Interfered {
            inner: FakeMatrixDevice::new(),
            one_shot: false,
            fired: Mutex::new(false),
            n: Mutex::new(0),
        };
        let mut tr = session::Trace::default();
        let err = session::read_cell_checked(&dev, 3, 2, &mut tr).unwrap_err();
        assert!(format!("{err:#}").contains("unstable"));
    }

    #[test]
    fn perf_and_cal_packet_shapes_match_eyooso_exe() {
        let sp = magnetic_set_speed(3);
        assert_eq!(&sp[..9], &[0x01, 0x21, 0x00, 0x00, 0x00, 0x18, 0x0a, 0x01, 0x03]);
        let rt = magnetic_set_rate(8);
        assert_eq!(&rt[..9], &[0x01, 0x21, 0x00, 0x00, 0x00, 0x18, 0x09, 0x01, 0x08]);
        let cc = magnetic_cal_control(1);
        assert_eq!(&cc[..8], &[0x01, 0x21, 0x00, 0x00, 0x00, 0x18, 0x07, 0x01]);
        let cr = magnetic_cal_reset();
        assert_eq!(&cr[..7], &[0x01, 0x21, 0x00, 0x00, 0x00, 0x18, 0x03]);
    }

    #[test]
    fn magnetic_write_cells_rejects_invalid_mode_and_travel_bounds() {
        let bad_mode = KeyRecord {
            mode: 0x02, // would emit an opener instead of a write
            trigger_x10: 20,
            reset_x10: 20,
            qt_press_x10: 0,
            qt_release_x10: 0,
        };
        assert!(magnetic_write_cells(&[(2, 2)], bad_mode).is_err());

        let zero_trig = KeyRecord::normal(0, 20);
        assert!(magnetic_write_cells(&[(2, 2)], zero_trig).is_err());

        let high_reset = KeyRecord::normal(20, 41);
        assert!(magnetic_write_cells(&[(2, 2)], high_reset).is_err());

        let high_qt = KeyRecord::new(20, 20, true, 41, 1);
        assert!(magnetic_write_cells(&[(2, 2)], high_qt).is_err());

        // ESC-style QT=0.0mm with RT ON must remain allowed.
        let esc_qt_zero = KeyRecord::new(20, 20, true, 0, 0);
        assert!(magnetic_write_cells(&[(1, 0)], esc_qt_zero).is_ok());

        // Empty slice and invalid mode fail in session::set_cells without writing.
        let dev = FakeMatrixDevice::new();
        let mut tr = session::Trace::default();
        assert!(session::set_cells(&dev, &[], KeyRecord::normal(20, 20), &mut tr).is_err());
        assert!(session::set_cells(&dev, &[(2, 2)], bad_mode, &mut tr).is_err());
        assert!(tr.sent.is_empty());
    }

    #[test]
    fn mm_to_x10_handles_nan_inf_and_negatives() {
        assert_eq!(session::mm_to_x10(f32::NAN), 0);
        assert_eq!(session::mm_to_x10(f32::INFINITY), 0);
        assert_eq!(session::mm_to_x10(f32::NEG_INFINITY), 0);
        assert_eq!(session::mm_to_x10(-1.5), 0);
        assert_eq!(session::mm_to_x10(40.0), 255);
        assert_eq!(session::mm_to_x10(0.1), 1);
        assert_eq!(session::mm_to_x10(1.5), 15);
        assert_eq!(session::mm_to_x10(4.0), 40);
    }

    #[test]
    fn decode_names_lighting_and_system_commands() {
        assert_eq!(decode_report("010701").unwrap().cmd_name, Some("keyboard RGB lighting"));
        assert_eq!(decode_report("010801").unwrap().cmd_name, Some("side / atmosphere lighting"));
        assert_eq!(decode_report("010900").unwrap().cmd_name, Some("custom per-key RGB"));
        assert_eq!(
            decode_report("011402").unwrap().cmd_name,
            Some("system (sleep / Win lock / factory reset)")
        );
    }
}
