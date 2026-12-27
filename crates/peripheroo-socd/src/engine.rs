//! Pure, OS-agnostic SOCD / Null-Movement state machine.
//!
//! Inspired by `Qiasfah/Null-Movement-Script` (AutoHotkey v2):
//! - Tracks physical held state (`phys`) and emitted OS output state (`out`)
//!   independently per opposing pair `(A, B)`.
//! - Tracks `synth_down` so disabling SOCD or hitting the emergency kill
//!   switch releases synthetically pressed keys without prematurely releasing
//!   an uncontested physically held key.
//! - Uses uncontested pass-through on the winning first press so normal typing
//!   and key-repeat work with zero latency, while swallowing auto-repeats on
//!   a suppressed key so it never hijacks priority back.

use crate::keys::{resolve_key, ScanKey};
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SocdMode {
    /// Last input wins (Snap Tap / Null Movement).
    Last,
    /// Holding both keys cancels output to neutral (neither held).
    Neutral,
    /// Key A always wins when both are held.
    #[serde(rename = "a", alias = "key_a")]
    KeyA,
    /// Key B always wins when both are held.
    #[serde(rename = "b", alias = "key_b")]
    KeyB,
}

impl SocdMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Last => "last",
            Self::Neutral => "neutral",
            Self::KeyA => "a",
            Self::KeyB => "b",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SocdPairConfig {
    pub a: String,
    pub b: String,
    #[serde(default = "default_mode")]
    pub mode: SocdMode,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_mode() -> SocdMode {
    SocdMode::Last
}
fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedPair {
    pub a_label: &'static str,
    pub a_key: ScanKey,
    pub b_label: &'static str,
    pub b_key: ScanKey,
    pub mode: SocdMode,
}

/// Validate and resolve enabled SOCD pairs. Rejects unknown keys, self-pairs,
/// and duplicate keys shared across multiple active pairs so two state
/// machines can never fight over the same physical key.
pub fn resolve_pairs(configs: &[SocdPairConfig]) -> Result<Vec<ResolvedPair>> {
    let mut out = Vec::new();
    let mut used = HashSet::<ScanKey>::new();
    for cfg in configs.iter().filter(|c| c.enabled) {
        let Some((a_label, a_key)) = resolve_key(&cfg.a) else {
            bail!("unknown SOCD key A: {:?}", cfg.a);
        };
        let Some((b_label, b_key)) = resolve_key(&cfg.b) else {
            bail!("unknown SOCD key B: {:?}", cfg.b);
        };
        if a_key == b_key {
            bail!("SOCD pair cannot use the same key twice ({a_label})");
        }
        if !used.insert(a_key) {
            bail!("SOCD key {a_label} is already used by another active pair");
        }
        if !used.insert(b_key) {
            bail!("SOCD key {b_label} is already used by another active pair");
        }
        out.push(ResolvedPair {
            a_label,
            a_key,
            b_label,
            b_key,
            mode: cfg.mode,
        });
    }
    Ok(out)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SynthEvent {
    pub key: ScanKey,
    pub down: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookOutcome {
    /// True = suppress the incoming physical OS event.
    pub swallow: bool,
    /// Synthetic key transitions to inject via `SendInput` (in exact order).
    pub emit: Vec<SynthEvent>,
}

impl HookOutcome {
    pub const fn pass() -> Self {
        Self {
            swallow: false,
            emit: Vec::new(),
        }
    }

    pub const fn swallow() -> Self {
        Self {
            swallow: true,
            emit: Vec::new(),
        }
    }
}

#[derive(Debug, Clone)]
struct PairState {
    a_key: ScanKey,
    b_key: ScanKey,
    mode: SocdMode,
    a_phys: bool,
    b_phys: bool,
    a_out: bool,
    b_out: bool,
    /// True when the currently active `out` state was created by `SendInput`
    /// rather than a passed-through physical key-down.
    a_synth: bool,
    b_synth: bool,
}

impl PairState {
    fn new(p: &ResolvedPair) -> Self {
        Self {
            a_key: p.a_key,
            b_key: p.b_key,
            mode: p.mode,
            a_phys: false,
            b_phys: false,
            a_out: false,
            b_out: false,
            a_synth: false,
            b_synth: false,
        }
    }

    fn desired(&self, is_a_event: bool, is_down: bool) -> (bool, bool) {
        match (self.a_phys, self.b_phys) {
            (false, false) => (false, false),
            (true, false) => (true, false),
            (false, true) => (false, true),
            (true, true) => match self.mode {
                SocdMode::Last => {
                    if is_down {
                        if is_a_event {
                            (true, false)
                        } else {
                            (false, true)
                        }
                    } else if is_a_event {
                        (false, true)
                    } else {
                        (true, false)
                    }
                }
                SocdMode::Neutral => (false, false),
                SocdMode::KeyA => (true, false),
                SocdMode::KeyB => (false, true),
            },
        }
    }

    fn process(&mut self, is_a: bool, is_down: bool) -> HookOutcome {
        let was_phys = if is_a { self.a_phys } else { self.b_phys };
        if is_a {
            self.a_phys = is_down;
        } else {
            self.b_phys = is_down;
        }

        let (cur_a_out, cur_b_out) = (self.a_out, self.b_out);

        // Ignore key auto-repeats for a physically held key when it is NOT
        // currently the active output (prevents held earlier key's OS repeat
        // from stealing priority back in `Last` mode).
        if is_down && was_phys {
            let self_active = if is_a { cur_a_out } else { cur_b_out };
            return if self_active {
                HookOutcome::pass()
            } else {
                HookOutcome::swallow()
            };
        }

        let (want_a, want_b) = self.desired(is_a, is_down);
        let (want_self, cur_self) = if is_a {
            (want_a, cur_a_out)
        } else {
            (want_b, cur_b_out)
        };
        let (want_other, cur_other) = if is_a {
            (want_b, cur_b_out)
        } else {
            (want_a, cur_a_out)
        };
        let self_key = if is_a { self.a_key } else { self.b_key };
        let other_key = if is_a { self.b_key } else { self.a_key };

        let mut emit = Vec::with_capacity(2);
        let mut swallow = false;

        // Release-before-press ordering matches `Null Movement.ahk` so game
        // engines never observe a frame where both opposing keys are held.
        if is_down {
            if cur_other && !want_other {
                emit.push(SynthEvent {
                    key: other_key,
                    down: false,
                });
            }
            if want_self && !cur_self {
                if emit.is_empty() {
                    // Uncontested press: pass the real physical key-down
                    // straight through (zero latency & normal OS repeat).
                    self.set_state(is_a, want_self, false);
                    self.set_state(!is_a, want_other, self.get_synth(!is_a) && want_other);
                } else {
                    // Contested takeover: swallow physical down and synthesize
                    // [other UP, self DOWN] atomically in exact order.
                    swallow = true;
                    emit.push(SynthEvent {
                        key: self_key,
                        down: true,
                    });
                    self.set_state(is_a, true, true);
                    self.set_state(!is_a, false, false);
                }
            } else {
                // Suppressed press (e.g. Neutral or lower-priority key):
                // swallow it so OS never sees it go down.
                swallow = true;
                if cur_self && !want_self {
                    emit.push(SynthEvent {
                        key: self_key,
                        down: false,
                    });
                }
                self.set_state(is_a, want_self, false);
                if cur_other != want_other {
                    self.set_state(!is_a, want_other, want_other);
                }
            }
        } else {
            // Key UP
            if cur_self && !want_self {
                if !cur_other && want_other {
                    // Releasing winner while loser is still physically held:
                    // swallow physical up and emit [self UP, other DOWN].
                    swallow = true;
                    emit.push(SynthEvent {
                        key: self_key,
                        down: false,
                    });
                    emit.push(SynthEvent {
                        key: other_key,
                        down: true,
                    });
                    self.set_state(is_a, false, false);
                    self.set_state(!is_a, true, true);
                } else {
                    // Normal uncontested release: pass straight through.
                    self.set_state(is_a, false, false);
                    if cur_other && !want_other {
                        emit.push(SynthEvent {
                            key: other_key,
                            down: false,
                        });
                        self.set_state(!is_a, false, false);
                    }
                }
            } else {
                // Released key wasn't output (already released by rival): swallow
                // physical up to avoid duplicate key-up events.
                swallow = true;
                if !cur_other && want_other {
                    emit.push(SynthEvent {
                        key: other_key,
                        down: true,
                    });
                    self.set_state(!is_a, true, true);
                } else if cur_other && !want_other {
                    emit.push(SynthEvent {
                        key: other_key,
                        down: false,
                    });
                    self.set_state(!is_a, false, false);
                }
                self.set_state(is_a, want_self, false);
            }
        }

        HookOutcome { swallow, emit }
    }

    fn set_state(&mut self, is_a: bool, out: bool, synth: bool) {
        if is_a {
            self.a_out = out;
            self.a_synth = out && synth;
        } else {
            self.b_out = out;
            self.b_synth = out && synth;
        }
    }

    fn get_synth(&self, is_a: bool) -> bool {
        if is_a {
            self.a_synth
        } else {
            self.b_synth
        }
    }

    fn release_synthesized(&mut self, out: &mut Vec<SynthEvent>) {
        if self.a_out && self.a_synth {
            out.push(SynthEvent {
                key: self.a_key,
                down: false,
            });
        }
        if self.b_out && self.b_synth {
            out.push(SynthEvent {
                key: self.b_key,
                down: false,
            });
        }
        self.a_phys = false;
        self.b_phys = false;
        self.a_out = false;
        self.b_out = false;
        self.a_synth = false;
        self.b_synth = false;
    }
}

pub struct SocdEngine {
    pairs: Vec<PairState>,
    index: HashMap<ScanKey, (usize, bool)>,
}

impl SocdEngine {
    pub fn new(resolved: &[ResolvedPair]) -> Self {
        let mut pairs = Vec::with_capacity(resolved.len());
        let mut index = HashMap::with_capacity(resolved.len() * 2);
        for (i, r) in resolved.iter().enumerate() {
            pairs.push(PairState::new(r));
            index.insert(r.a_key, (i, true));
            index.insert(r.b_key, (i, false));
        }
        Self { pairs, index }
    }

    pub fn handle_key(&mut self, key: ScanKey, is_down: bool) -> HookOutcome {
        let Some(&(idx, is_a)) = self.index.get(&key) else {
            return HookOutcome::pass();
        };
        self.pairs[idx].process(is_a, is_down)
    }

    /// Release any keys currently held down via synthetic `SendInput`
    /// (called on stop, reconfigure, or emergency kill switch).
    pub fn release_synthesized(&mut self) -> Vec<SynthEvent> {
        let mut out = Vec::new();
        for p in &mut self.pairs {
            p.release_synthesized(&mut out);
        }
        out
    }

    pub fn is_empty(&self) -> bool {
        self.pairs.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn k(name: &str) -> ScanKey {
        resolve_key(name).unwrap().1
    }

    fn apply(eng: &mut SocdEngine, name: &str, down: bool) -> HookOutcome {
        eng.handle_key(k(name), down)
    }

    fn mk_pair(a: &str, b: &str, mode: SocdMode) -> ResolvedPair {
        resolve_pairs(&[SocdPairConfig {
            a: a.into(),
            b: b.into(),
            mode,
            enabled: true,
        }])
        .unwrap()
        .remove(0)
    }

    #[test]
    fn null_movement_last_input_wins_full_cycle() {
        let mut eng = SocdEngine::new(&[mk_pair("A", "D", SocdMode::Last)]);

        // Press A uncontested -> pass through
        assert_eq!(apply(&mut eng, "A", true), HookOutcome::pass());

        // Press D while A held -> swallow D, send [A UP, D DOWN]
        let o = apply(&mut eng, "D", true);
        assert!(o.swallow);
        assert_eq!(
            o.emit,
            vec![
                SynthEvent { key: k("A"), down: false },
                SynthEvent { key: k("D"), down: true },
            ]
        );

        // OS auto-repeat on held A must be swallowed (must NOT hijack D!)
        assert_eq!(apply(&mut eng, "A", true), HookOutcome::swallow());

        // OS auto-repeat on winning D passes through normally
        assert_eq!(apply(&mut eng, "D", true), HookOutcome::pass());

        // Release D while A still held -> swallow D up, send [D UP, A DOWN]
        let o = apply(&mut eng, "D", false);
        assert!(o.swallow);
        assert_eq!(
            o.emit,
            vec![
                SynthEvent { key: k("D"), down: false },
                SynthEvent { key: k("A"), down: true },
            ]
        );

        // Release A -> uncontested pass through
        assert_eq!(apply(&mut eng, "A", false), HookOutcome::pass());
    }

    #[test]
    fn null_movement_release_earlier_key_first() {
        let mut eng = SocdEngine::new(&[mk_pair("W", "S", SocdMode::Last)]);
        assert_eq!(apply(&mut eng, "W", true), HookOutcome::pass());
        let o = apply(&mut eng, "S", true);
        assert!(o.swallow);
        assert_eq!(
            o.emit,
            vec![
                SynthEvent { key: k("W"), down: false },
                SynthEvent { key: k("S"), down: true },
            ]
        );

        // Release W while S is winning -> swallow duplicate W up, S stays held
        assert_eq!(apply(&mut eng, "W", false), HookOutcome::swallow());

        // Release S -> pass through cleanly
        assert_eq!(apply(&mut eng, "S", false), HookOutcome::pass());
    }

    #[test]
    fn neutral_mode_cancels_both_and_restores_remaining() {
        let mut eng = SocdEngine::new(&[mk_pair("A", "D", SocdMode::Neutral)]);
        assert_eq!(apply(&mut eng, "A", true), HookOutcome::pass());

        let o = apply(&mut eng, "D", true);
        assert!(o.swallow);
        assert_eq!(o.emit, vec![SynthEvent { key: k("A"), down: false }]);

        // Both released when both held; now release A -> D restores
        let o = apply(&mut eng, "A", false);
        assert!(o.swallow);
        assert_eq!(o.emit, vec![SynthEvent { key: k("D"), down: true }]);

        // Stop releases synthetically restored D
        assert_eq!(
            eng.release_synthesized(),
            vec![SynthEvent { key: k("D"), down: false }]
        );
    }

    #[test]
    fn key_a_and_key_b_priority_modes() {
        let mut ea = SocdEngine::new(&[mk_pair("A", "D", SocdMode::KeyA)]);
        assert_eq!(apply(&mut ea, "A", true), HookOutcome::pass());
        assert_eq!(apply(&mut ea, "D", true), HookOutcome::swallow());
        assert_eq!(apply(&mut ea, "D", false), HookOutcome::swallow());
        assert_eq!(apply(&mut ea, "A", false), HookOutcome::pass());

        // Now B pressed first, A steals priority
        assert_eq!(apply(&mut ea, "D", true), HookOutcome::pass());
        let o = apply(&mut ea, "A", true);
        assert!(o.swallow);
        assert_eq!(
            o.emit,
            vec![
                SynthEvent { key: k("D"), down: false },
                SynthEvent { key: k("A"), down: true },
            ]
        );
        // Release A -> D restores
        let o = apply(&mut ea, "A", false);
        assert!(o.swallow);
        assert_eq!(
            o.emit,
            vec![
                SynthEvent { key: k("A"), down: false },
                SynthEvent { key: k("D"), down: true },
            ]
        );

        let mut eb = SocdEngine::new(&[mk_pair("A", "D", SocdMode::KeyB)]);
        assert_eq!(apply(&mut eb, "D", true), HookOutcome::pass());
        assert_eq!(apply(&mut eb, "A", true), HookOutcome::swallow());
    }

    #[test]
    fn extended_arrow_keys_do_not_collide_with_numpad() {
        let mut eng = SocdEngine::new(&[mk_pair("LEFT", "RIGHT", SocdMode::Last)]);
        let numpad_4 = ScanKey::new(0x4B, false);
        assert_eq!(eng.handle_key(numpad_4, true), HookOutcome::pass());
        assert_eq!(apply(&mut eng, "LEFT", true), HookOutcome::pass());
        assert!(apply(&mut eng, "RIGHT", true).swallow);
    }

    #[test]
    fn resolve_pairs_rejects_unknown_self_and_duplicate_keys() {
        assert!(resolve_pairs(&[SocdPairConfig {
            a: "NOPE".into(),
            b: "D".into(),
            mode: SocdMode::Last,
            enabled: true,
        }])
        .is_err());

        assert!(resolve_pairs(&[SocdPairConfig {
            a: "A".into(),
            b: "a".into(),
            mode: SocdMode::Last,
            enabled: true,
        }])
        .is_err());

        assert!(resolve_pairs(&[
            SocdPairConfig { a: "A".into(), b: "D".into(), mode: SocdMode::Last, enabled: true },
            SocdPairConfig { a: "D".into(), b: "W".into(), mode: SocdMode::Last, enabled: true },
        ])
        .is_err());

        // Disabled conflicting pair is ignored
        assert!(resolve_pairs(&[
            SocdPairConfig { a: "A".into(), b: "D".into(), mode: SocdMode::Last, enabled: true },
            SocdPairConfig { a: "D".into(), b: "W".into(), mode: SocdMode::Last, enabled: false },
        ])
        .is_ok());
    }

    #[test]
    fn unrelated_keys_pass_through_untouched() {
        let mut eng = SocdEngine::new(&[mk_pair("A", "D", SocdMode::Last)]);
        assert_eq!(apply(&mut eng, "SPACE", true), HookOutcome::pass());
        assert_eq!(apply(&mut eng, "LSHIFT", true), HookOutcome::pass());
    }
}
