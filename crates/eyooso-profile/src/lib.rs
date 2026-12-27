//! Profile import/export (`MagneticProfile` XML).
//!
//! Stores per-key actuation, reset, Rapid Trigger (`qt_press_x10` /
//! `qt_release_x10`), mode byte, and matrix `(row, col)` coordinates.
//! Legacy entries with only `index` + `actuation_x10` remain readable via
//! `#[serde(default)]`.

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};

const MATRIX_ROWS: u8 = 6;
const MATRIX_COLS: u8 = 22;
const TRAVEL_X10_MIN: u16 = 1;
const TRAVEL_X10_MAX: u16 = 40;

#[derive(Debug, Serialize, Deserialize, PartialEq)]
pub struct MagneticProfile {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub layers: Vec<Layer>,
}

#[derive(Debug, Serialize, Deserialize, PartialEq)]
pub struct Layer {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub keys: Vec<KeySetting>,
}

#[derive(Debug, Serialize, Deserialize, PartialEq)]
pub struct KeySetting {
    #[serde(default)]
    pub index: u8,
    /// Matrix row (1..=5 on 61-key ANSI boards).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row: Option<u8>,
    /// Matrix column (0..=14 on 61-key ANSI boards).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub col: Option<u8>,
    /// Firmware mode byte (0x00, 0x01, 0x0c, 0x0d).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<u8>,
    /// Actuation (press) point in 0.1 mm units, e.g. 15 = 1.5 mm.
    #[serde(default)]
    pub actuation_x10: u16,
    /// Reset (release) point in 0.1 mm units; None = same as actuation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reset_x10: Option<u16>,
    #[serde(default)]
    pub rapid_trigger: bool,
    /// Rapid Trigger press sensitivity in 0.1 mm units (0x01 = 0.1 mm).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub qt_press_x10: Option<u16>,
    /// Rapid Trigger release sensitivity in 0.1 mm units (0x01 = 0.1 mm).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub qt_release_x10: Option<u16>,
}

impl KeySetting {
    /// Validate matrix coordinates, firmware mode byte, and travel bounds.
    pub fn validate(&self) -> Result<()> {
        match (self.row, self.col) {
            (Some(r), Some(c)) => {
                if r >= MATRIX_ROWS || c >= MATRIX_COLS {
                    bail!(
                        "key {} matrix cell ({r}, {c}) out of range (rows 0..{MATRIX_ROWS}, cols 0..{MATRIX_COLS})",
                        self.index
                    );
                }
            }
            (None, None) => {}
            _ => bail!("key {} must specify both row and col, or neither", self.index),
        }
        if let Some(m) = self.mode {
            if !matches!(m, 0x00 | 0x01 | 0x0c | 0x0d) {
                bail!(
                    "key {} invalid mode 0x{m:02x} (expected 0x00, 0x01, 0x0c, or 0x0d)",
                    self.index
                );
            }
        }
        if !(TRAVEL_X10_MIN..=TRAVEL_X10_MAX).contains(&self.actuation_x10) {
            bail!(
                "key {} actuation_x10 must be {TRAVEL_X10_MIN}..={TRAVEL_X10_MAX} (got {})",
                self.index,
                self.actuation_x10
            );
        }
        if let Some(r) = self.reset_x10 {
            if !(TRAVEL_X10_MIN..=TRAVEL_X10_MAX).contains(&r) {
                bail!(
                    "key {} reset_x10 must be {TRAVEL_X10_MIN}..={TRAVEL_X10_MAX} (got {r})",
                    self.index
                );
            }
        }
        if let Some(qp) = self.qt_press_x10 {
            if qp > TRAVEL_X10_MAX {
                bail!(
                    "key {} qt_press_x10 must be 0..={TRAVEL_X10_MAX} (got {qp})",
                    self.index
                );
            }
        }
        if let Some(qr) = self.qt_release_x10 {
            if qr > TRAVEL_X10_MAX {
                bail!(
                    "key {} qt_release_x10 must be 0..={TRAVEL_X10_MAX} (got {qr})",
                    self.index
                );
            }
        }
        Ok(())
    }
}

impl MagneticProfile {
    /// Validate every key setting across all layers.
    pub fn validate(&self) -> Result<()> {
        for layer in &self.layers {
            for k in &layer.keys {
                k.validate()?;
            }
        }
        Ok(())
    }

    /// Single-layer "Magnetic" profile from flat `(key, trigger, reset)` triples.
    pub fn from_keymap(name: impl Into<String>, keys: &[(u8, u16, u16)]) -> Self {
        Self {
            name: name.into(),
            layers: vec![Layer {
                name: "Magnetic".into(),
                keys: keys
                    .iter()
                    .map(|(index, trigger, reset)| KeySetting {
                        index: *index,
                        row: None,
                        col: None,
                        mode: None,
                        actuation_x10: *trigger,
                        reset_x10: Some(*reset),
                        rapid_trigger: false,
                        qt_press_x10: None,
                        qt_release_x10: None,
                    })
                    .collect(),
            }],
        }
    }

    /// Flatten every layer back into `(key, trigger, reset)` triples in
    /// 0.1 mm units. Later layers win on duplicate indices.
    pub fn keymap(&self) -> Vec<(u8, u16, u16)> {
        let mut out: Vec<(u8, u16, u16)> = Vec::new();
        for layer in &self.layers {
            for k in &layer.keys {
                let triple = (
                    k.index,
                    k.actuation_x10,
                    k.reset_x10.unwrap_or(k.actuation_x10),
                );
                match out.iter_mut().find(|t| t.0 == k.index) {
                    Some(slot) => *slot = triple,
                    None => out.push(triple),
                }
            }
        }
        out.sort_by_key(|t| t.0);
        out
    }

    pub fn example() -> Self {
        Self {
            name: "7153_AUSXHERGB".into(),
            layers: vec![Layer {
                name: "Magnetic".into(),
                keys: vec![
                    KeySetting {
                        index: 17,
                        row: Some(2),
                        col: Some(2),
                        mode: Some(0x0c),
                        actuation_x10: 2,
                        reset_x10: Some(2),
                        rapid_trigger: true,
                        qt_press_x10: Some(1),
                        qt_release_x10: Some(1),
                    },
                    KeySetting {
                        index: 30,
                        row: Some(3),
                        col: Some(2),
                        mode: Some(0x0c),
                        actuation_x10: 2,
                        reset_x10: Some(2),
                        rapid_trigger: true,
                        qt_press_x10: Some(1),
                        qt_release_x10: Some(1),
                    },
                ],
            }],
        }
    }
}

pub fn to_xml(p: &MagneticProfile) -> Result<String> {
    Ok(quick_xml::se::to_string(p)?)
}

pub fn from_xml(s: &str) -> Result<MagneticProfile> {
    let trimmed = s.trim_start_matches('\u{feff}');
    let profile: MagneticProfile = quick_xml::de::from_str(trimmed)?;
    profile.validate()?;
    Ok(profile)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let p = MagneticProfile::example();
        let xml = to_xml(&p).unwrap();
        let back = from_xml(&xml).unwrap();
        assert_eq!(p, back);
    }

    #[test]
    fn keymap_roundtrips_through_xml() {
        let p =
            MagneticProfile::from_keymap("web export", &[(5, 10, 10), (7, 20, 22), (61, 15, 15)]);
        let back = from_xml(&to_xml(&p).unwrap()).unwrap();
        assert_eq!(back.keymap(), vec![(5, 10, 10), (7, 20, 22), (61, 15, 15)]);
    }

    #[test]
    fn reset_defaults_to_trigger_when_absent() {
        let xml = "<MagneticProfile><name>v</name><layers><name>Magnetic</name>\
                   <keys><index>7</index><actuation_x10>25</actuation_x10>\
                   <rapid_trigger>false</rapid_trigger></keys></layers></MagneticProfile>";
        let p = from_xml(xml).unwrap();
        assert_eq!(p.keymap(), vec![(7, 25, 25)]);
    }

    #[test]
    fn parses_the_web_pages_xml_export() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<MagneticProfile>
  <name>my profile</name>
  <layers>
    <name>Magnetic</name>
      <keys><index>17</index><row>2</row><col>2</col><mode>12</mode><actuation_x10>2</actuation_x10><reset_x10>2</reset_x10><rapid_trigger>true</rapid_trigger><qt_press_x10>1</qt_press_x10><qt_release_x10>1</qt_release_x10></keys>
      <keys><index>46</index><row>4</row><col>5</col><mode>0</mode><actuation_x10>15</actuation_x10><reset_x10>15</reset_x10><rapid_trigger>false</rapid_trigger></keys>
  </layers>
</MagneticProfile>
"#;
        let p = from_xml(xml).unwrap();
        assert_eq!(p.name, "my profile");
        assert_eq!(p.layers[0].keys[0].row, Some(2));
        assert_eq!(p.layers[0].keys[0].col, Some(2));
        assert_eq!(p.layers[0].keys[0].mode, Some(0x0c));
        assert_eq!(p.layers[0].keys[0].qt_press_x10, Some(1));
        assert_eq!(p.layers[0].keys[0].qt_release_x10, Some(1));
        assert!(p.layers[0].keys[0].rapid_trigger);
        assert_eq!(p.keymap(), vec![(17, 2, 2), (46, 15, 15)]);
    }

    #[test]
    fn xml_escaping_and_bom_roundtrip() {
        let mut p = MagneticProfile::example();
        p.name = "A & B <test> \"q\" 's'".into();
        p.layers[0].name = "Layer <1> & 2".into();
        let xml = to_xml(&p).unwrap();
        assert!(xml.contains("&amp;"));
        assert!(xml.contains("&lt;"));
        let back = from_xml(&format!("\u{feff}{xml}")).unwrap();
        assert_eq!(p, back);
    }

    #[test]
    fn esc_qt_zero_roundtrips_accurately() {
        let p = MagneticProfile {
            name: "esc".into(),
            layers: vec![Layer {
                name: "Magnetic".into(),
                keys: vec![KeySetting {
                    index: 1,
                    row: Some(1),
                    col: Some(0),
                    mode: Some(0x0c),
                    actuation_x10: 20,
                    reset_x10: Some(20),
                    rapid_trigger: true,
                    qt_press_x10: Some(0),
                    qt_release_x10: Some(0),
                }],
            }],
        };
        assert_eq!(from_xml(&to_xml(&p).unwrap()).unwrap(), p);
    }

    #[test]
    fn from_xml_rejects_invalid_matrix_mode_and_travel_ranges() {
        let bad_cases = [
            // row out of range
            "<MagneticProfile><layers><keys><index>1</index><row>6</row><col>0</col><actuation_x10>20</actuation_x10></keys></layers></MagneticProfile>",
            // col out of range
            "<MagneticProfile><layers><keys><index>1</index><row>1</row><col>22</col><actuation_x10>20</actuation_x10></keys></layers></MagneticProfile>",
            // unpaired row without col
            "<MagneticProfile><layers><keys><index>1</index><row>1</row><actuation_x10>20</actuation_x10></keys></layers></MagneticProfile>",
            // invalid mode byte
            "<MagneticProfile><layers><keys><index>1</index><mode>2</mode><actuation_x10>20</actuation_x10></keys></layers></MagneticProfile>",
            // actuation 0 / > 40
            "<MagneticProfile><layers><keys><index>1</index><actuation_x10>0</actuation_x10></keys></layers></MagneticProfile>",
            "<MagneticProfile><layers><keys><index>1</index><actuation_x10>41</actuation_x10></keys></layers></MagneticProfile>",
            // reset 0
            "<MagneticProfile><layers><keys><index>1</index><actuation_x10>20</actuation_x10><reset_x10>0</reset_x10></keys></layers></MagneticProfile>",
            // qt > 40
            "<MagneticProfile><layers><keys><index>1</index><actuation_x10>20</actuation_x10><qt_press_x10>41</qt_press_x10></keys></layers></MagneticProfile>",
            // non-numeric / truncated
            "<MagneticProfile><layers><keys><index>1</index><actuation_x10>abc</actuation_x10></keys></layers></MagneticProfile>",
            "<MagneticProfile><name>unclosed",
        ];
        for xml in bad_cases {
            assert!(from_xml(xml).is_err(), "expected error for: {xml}");
        }
    }
}
