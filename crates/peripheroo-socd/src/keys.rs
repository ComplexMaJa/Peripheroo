//! Hardware scan-code definitions for layout-independent SOCD handling
//! (mirrors `Qiasfah/Null-Movement-Script` using scan codes instead of VK).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ScanKey {
    /// Set 1 hardware scan code (e.g. W=0x11, A=0x1E, S=0x1F, D=0x20).
    pub scan: u16,
    /// True for E0-extended keys (arrow keys, nav cluster, right ctrl/alt).
    pub extended: bool,
}

impl ScanKey {
    pub const fn new(scan: u16, extended: bool) -> Self {
        Self { scan, extended }
    }

    /// Format as AutoHotkey v2 scancode token (e.g. `SC01E`, `SC14B`).
    pub fn ahk_code(&self) -> String {
        if self.extended {
            format!("SC1{:02X}", self.scan & 0xFF)
        } else {
            format!("SC0{:02X}", self.scan & 0xFF)
        }
    }
}

pub struct KeyDef {
    pub label: &'static str,
    pub aliases: &'static [&'static str],
    pub key: ScanKey,
}

/// Complete standard ANSI/ISO Set-1 scan code map (safe across keyboard layouts).
pub const KEY_DEFS: &[KeyDef] = &[
    // Row 1 (number row)
    KeyDef { label: "ESC", aliases: &["ESCAPE"], key: ScanKey::new(0x01, false) },
    KeyDef { label: "1", aliases: &["DIGIT1"], key: ScanKey::new(0x02, false) },
    KeyDef { label: "2", aliases: &["DIGIT2"], key: ScanKey::new(0x03, false) },
    KeyDef { label: "3", aliases: &["DIGIT3"], key: ScanKey::new(0x04, false) },
    KeyDef { label: "4", aliases: &["DIGIT4"], key: ScanKey::new(0x05, false) },
    KeyDef { label: "5", aliases: &["DIGIT5"], key: ScanKey::new(0x06, false) },
    KeyDef { label: "6", aliases: &["DIGIT6"], key: ScanKey::new(0x07, false) },
    KeyDef { label: "7", aliases: &["DIGIT7"], key: ScanKey::new(0x08, false) },
    KeyDef { label: "8", aliases: &["DIGIT8"], key: ScanKey::new(0x09, false) },
    KeyDef { label: "9", aliases: &["DIGIT9"], key: ScanKey::new(0x0A, false) },
    KeyDef { label: "0", aliases: &["DIGIT0"], key: ScanKey::new(0x0B, false) },
    KeyDef { label: "-", aliases: &["MINUS"], key: ScanKey::new(0x0C, false) },
    KeyDef { label: "=", aliases: &["EQUAL"], key: ScanKey::new(0x0D, false) },
    KeyDef { label: "BKSP", aliases: &["BACKSPACE"], key: ScanKey::new(0x0E, false) },
    // Row 2
    KeyDef { label: "TAB", aliases: &[], key: ScanKey::new(0x0F, false) },
    KeyDef { label: "Q", aliases: &["KEYQ"], key: ScanKey::new(0x10, false) },
    KeyDef { label: "W", aliases: &["KEYW"], key: ScanKey::new(0x11, false) },
    KeyDef { label: "E", aliases: &["KEYE"], key: ScanKey::new(0x12, false) },
    KeyDef { label: "R", aliases: &["KEYR"], key: ScanKey::new(0x13, false) },
    KeyDef { label: "T", aliases: &["KEYT"], key: ScanKey::new(0x14, false) },
    KeyDef { label: "Y", aliases: &["KEYY"], key: ScanKey::new(0x15, false) },
    KeyDef { label: "U", aliases: &["KEYU"], key: ScanKey::new(0x16, false) },
    KeyDef { label: "I", aliases: &["KEYI"], key: ScanKey::new(0x17, false) },
    KeyDef { label: "O", aliases: &["KEYO"], key: ScanKey::new(0x18, false) },
    KeyDef { label: "P", aliases: &["KEYP"], key: ScanKey::new(0x19, false) },
    KeyDef { label: "[", aliases: &["BRACKETLEFT"], key: ScanKey::new(0x1A, false) },
    KeyDef { label: "]", aliases: &["BRACKETRIGHT"], key: ScanKey::new(0x1B, false) },
    KeyDef { label: "ENTER", aliases: &["RETURN"], key: ScanKey::new(0x1C, false) },
    // Row 3
    KeyDef { label: "LCTRL", aliases: &["CONTROLLEFT", "CTRL"], key: ScanKey::new(0x1D, false) },
    KeyDef { label: "A", aliases: &["KEYA"], key: ScanKey::new(0x1E, false) },
    KeyDef { label: "S", aliases: &["KEYS"], key: ScanKey::new(0x1F, false) },
    KeyDef { label: "D", aliases: &["KEYD"], key: ScanKey::new(0x20, false) },
    KeyDef { label: "F", aliases: &["KEYF"], key: ScanKey::new(0x21, false) },
    KeyDef { label: "G", aliases: &["KEYG"], key: ScanKey::new(0x22, false) },
    KeyDef { label: "H", aliases: &["KEYH"], key: ScanKey::new(0x23, false) },
    KeyDef { label: "J", aliases: &["KEYJ"], key: ScanKey::new(0x24, false) },
    KeyDef { label: "K", aliases: &["KEYK"], key: ScanKey::new(0x25, false) },
    KeyDef { label: "L", aliases: &["KEYL"], key: ScanKey::new(0x26, false) },
    KeyDef { label: ";", aliases: &["SEMICOLON"], key: ScanKey::new(0x27, false) },
    KeyDef { label: "'", aliases: &["QUOTE"], key: ScanKey::new(0x28, false) },
    KeyDef { label: "`", aliases: &["BACKQUOTE", "TILDE"], key: ScanKey::new(0x29, false) },
    KeyDef { label: "LSHIFT", aliases: &["SHIFTLEFT", "SHIFT"], key: ScanKey::new(0x2A, false) },
    KeyDef { label: "\\", aliases: &["BACKSLASH"], key: ScanKey::new(0x2B, false) },
    // Row 4
    KeyDef { label: "Z", aliases: &["KEYZ"], key: ScanKey::new(0x2C, false) },
    KeyDef { label: "X", aliases: &["KEYX"], key: ScanKey::new(0x2D, false) },
    KeyDef { label: "C", aliases: &["KEYC"], key: ScanKey::new(0x2E, false) },
    KeyDef { label: "V", aliases: &["KEYV"], key: ScanKey::new(0x2F, false) },
    KeyDef { label: "B", aliases: &["KEYB"], key: ScanKey::new(0x30, false) },
    KeyDef { label: "N", aliases: &["KEYN"], key: ScanKey::new(0x31, false) },
    KeyDef { label: "M", aliases: &["KEYM"], key: ScanKey::new(0x32, false) },
    KeyDef { label: ",", aliases: &["COMMA"], key: ScanKey::new(0x33, false) },
    KeyDef { label: ".", aliases: &["PERIOD"], key: ScanKey::new(0x34, false) },
    KeyDef { label: "/", aliases: &["SLASH"], key: ScanKey::new(0x35, false) },
    KeyDef { label: "RSHIFT", aliases: &["SHIFTRIGHT"], key: ScanKey::new(0x36, false) },
    KeyDef { label: "LALT", aliases: &["ALTLEFT", "ALT"], key: ScanKey::new(0x38, false) },
    KeyDef { label: "SPACE", aliases: &["SPACEBAR"], key: ScanKey::new(0x39, false) },
    KeyDef { label: "CAPS", aliases: &["CAPSLOCK"], key: ScanKey::new(0x3A, false) },
    // Extended modifiers & arrows
    KeyDef { label: "RALT", aliases: &["ALTRIGHT"], key: ScanKey::new(0x38, true) },
    KeyDef { label: "RCTRL", aliases: &["CONTROLRIGHT"], key: ScanKey::new(0x1D, true) },
    KeyDef { label: "UP", aliases: &["ARROWUP"], key: ScanKey::new(0x48, true) },
    KeyDef { label: "LEFT", aliases: &["ARROWLEFT"], key: ScanKey::new(0x4B, true) },
    KeyDef { label: "RIGHT", aliases: &["ARROWRIGHT"], key: ScanKey::new(0x4D, true) },
    KeyDef { label: "DOWN", aliases: &["ARROWDOWN"], key: ScanKey::new(0x50, true) },
    // Function keys (useful for alternate binds)
    KeyDef { label: "F1", aliases: &[], key: ScanKey::new(0x3B, false) },
    KeyDef { label: "F2", aliases: &[], key: ScanKey::new(0x3C, false) },
    KeyDef { label: "F3", aliases: &[], key: ScanKey::new(0x3D, false) },
    KeyDef { label: "F4", aliases: &[], key: ScanKey::new(0x3E, false) },
    KeyDef { label: "F5", aliases: &[], key: ScanKey::new(0x3F, false) },
    KeyDef { label: "F6", aliases: &[], key: ScanKey::new(0x40, false) },
    KeyDef { label: "F7", aliases: &[], key: ScanKey::new(0x41, false) },
    KeyDef { label: "F8", aliases: &[], key: ScanKey::new(0x42, false) },
    KeyDef { label: "F9", aliases: &[], key: ScanKey::new(0x43, false) },
    KeyDef { label: "F10", aliases: &[], key: ScanKey::new(0x44, false) },
    KeyDef { label: "F11", aliases: &[], key: ScanKey::new(0x57, false) },
    KeyDef { label: "F12", aliases: &[], key: ScanKey::new(0x58, false) },
];

/// Resolve a user-facing key label (e.g. `"A"`, `"LEFT"`, `"ArrowLeft"`, `"SPACE"`)
/// to its canonical `(label, ScanKey)`.
pub fn resolve_key(name: &str) -> Option<(&'static str, ScanKey)> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return None;
    }
    let up = trimmed.to_ascii_uppercase();
    for def in KEY_DEFS {
        if def.label == up || def.aliases.contains(&up.as_str()) {
            return Some((def.label, def.key));
        }
    }
    None
}

/// Ordered list of supported key labels for the UI dropdowns.
pub fn supported_labels() -> Vec<&'static str> {
    KEY_DEFS.iter().map(|d| d.label).collect()
}
