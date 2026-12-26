//! Profile import/export (`MagneticProfile` XML).
//!
//! Stores per-key actuation, reset, Rapid Trigger (`qt_press_x10` /
//! `qt_release_x10`), mode byte, and matrix `(row, col)` coordinates.
//! Legacy entries with only `index` + `actuation_x10` remain readable via
//! `#[serde(default)]`.

use anyhow::Result;
use serde::{Deserialize, Serialize};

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

impl MagneticProfile {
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
    Ok(quick_xml::de::from_str(s)?)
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
}
