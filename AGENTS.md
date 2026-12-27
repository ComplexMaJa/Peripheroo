# Peripheroo — Agent Handoff (v1.1.0)

## 1. Overview & Crates
Rust replacement for E-YOOSO (`E-YOOSO.exe` + `witmodSdk.dll`) and LEOBOG Gm3 (`OemDrv.exe`), plus a universal Windows SOCD engine and Gamepad tester.
Workspace: `d:\Code\peripheroo` (**8 crates, all `version = "1.1.0"`**).
Release binaries in `dist\` (copied from `target\release\`): `peripheroo.exe` (`tao`+`wry` WebView2 desktop shell with Win32 tray), `eyooso-web.exe` (Axum + embedded WebHID UI on `127.0.0.1:3030`), `eyooso.exe` (CLI, `--version` → `eyooso 1.1.0`).

- `crates/eyooso-hid` — `hidapi` discovery (`list_supported`, `list_matching`, prefers `FF1B` over `MI_02`), 64B output & 520B feature report I/O with empty/zero-len guards.
- `crates/eyooso-protocol` — `0x21` 6×22 magnetic matrix, `7153_AUSXHERGB` 61-key map, `lighting` (`0x07` KB RGB, `0x08` side light, `0x09` custom RGB, `0x14` sleep/Win Lock/reset), session flows.
- `crates/eyooso-profile` — `MagneticProfile` XML import/export (BOM strip + full matrix/mode/travel validation).
- `crates/eyooso-cli` — `eyooso` CLI (`list`, `device-info`, `calibrated`, `read-all`, `read-keys`, `read-matrix`, `set-key`, `decode`, `monitor`, …); `write_exp.rs` keeps legacy row-1 helpers.
- `crates/leobog-gm3` — LEOBOG Gm3 (`258A:0138` wireless / `0136` wired, `MI_01&Col07`) 520B feature-report (`0x09`) driver with lossless 400B config & `Gm3LedOptionPatch`.
- `crates/peripheroo-socd` — Universal OS-level SOCD / Null-Movement crate (75 Set-1 scan codes, `last`/`neutral`/`a`/`b`, pure Rust state machine, Windows `WH_KEYBOARD_LL` + `SendInput` hook, `Ctrl+Alt+Pause` kill switch, AHK v2 exporter, `%LOCALAPPDATA%\Peripheroo\socd.json` + `HKCU\...\Run\PeripherooSOCD`).
- `crates/eyooso-web` — shared Axum router (`build_router_with_socd`), `mouse.rs`, `socd.rs`, RAII `OpGuard`/`BusyGuard`, loopback `Host`/`Origin`/`Sec-Fetch-Site` middleware + security headers, embedded `static/index.html` + PNG assets.
- `crates/peripheroo-desktop` — native WebView2 shell (`127.0.0.1:3031..3035` + ephemeral fallback), `window.__PERIPHEROO_NATIVE__ = true`, single-instance mutex + tray wakeup, pure-Win32 `tray.rs`, `--background` silent launch, first-time close popup (`closeBehavior: ask|tray|quit`), `error.log` + `MessageBoxW`, graceful shutdown.

## 2. E-YOOSO Keyboard Protocol (`0416:7372`, `MI_02` `FF1B:0091`)
64B output reports (`buf[0] = 0x01`), no feature reports. `witmodSdk.dll` maps internal `0x00..=0x1b → internal + 1` (`0x29 → 0x21`, `0x06 → 0x07`, `0x07 → 0x08`, `0x08 → 0x09`, `0x13 → 0x14`).
- **Live identity**: `"M484,20,KB,FR,7153_AUSXHERGB,V1.11.04"`, max travel `4.0mm` (`0x28`), speed `3`, rate `8`.
- **6×22 matrix** (NOT flat `1..61`): `pkt[7 + col] |= 1 << row` (`col = 0..21`, `row = 0..5`). `7153_AUSXHERGB` rows (each 15.00u): R1 `ESC, 1..=, BKSP` (gap col 13); R2 `TAB, Q..], \` (gap col 13); R3 `CAPS, A..', ENTER` (gaps 1,13); R4 `LSHIFT, Z../, RSHIFT` (gap 1); R5 `LCTRL, LWIN, LALT, SPACE(6), RALT(9), FN(10), MENU(11), RCTRL(12)`.
- **Magnetic `0x21`** (`[01 21 00 00 00 18 <sub> ...]`):
  - `18 02 <22B>` opener (arms bits in NVM; writes apply to `marked ∩ armed`).
  - `18 05 <row> <col>` select → reply `01 21 00 00 00 04 05 <mode> <trig> <rel> <qt_p> <qt_r>` (0.1 mm). Temporal pairing: quiet-drain + double-read verify (3rd-read tie-break).
  - `18 <mode> <22B>` bytes `29..=32 = [trig, rel, qt_p, qt_r]`: `0x00` linked, `0x01` separate, `0x0c` linked+RT, `0x0d` separate+RT.
  - `18 03` reset/exit cal; `18 04`/`09`/`0a` travel/rate/speed (`18 09 01 <v>`, `18 0a 01 <v>`); `18 07` cal ctrl; `18 08 01 00` cal bitmap (`buf[8..30]`, status `0`=ok, `1`=run, `2`=fail, else idle/unknown).
- **RGB & System**:
  - `0x07` KB light (18 modes `0..=17`, write `buf[5]=0x0e`, `buf[62..64]=epoch_ms&0xFFFF` BE, `mode=0` forces `colorful=0`) — **live verified** (`Static #00ff88` → restored `Breath 5/5 3/5 #ff0000 colorful=true dirOpt=5`).
  - `0x08` side light (6 modes `0..=5`, write `buf[5]=0x0d`) — read works, writes ignored on `7153_AUSXHERGB`.
  - `0x09` custom per-key RGB: 8 pages (`7×54B + 1×18B`, 6×22 row-major) followed by `0x07` mode `17`.
  - `0x14` system: get sleep `[01 14 02 00 00 01]` (do NOT filter RX `buf[5]`; `60s / 1800s` verified), set sleep (`10..=3600` / `60..=7200`, `light <= deep`), Win Lock (`buf[13..17]`), factory reset (`[01 14 00 00 00 01 01]`, requires `confirm: true`).
- **Full WebHID + Sim parity**: `index.html` implements `0x07`/`0x08`/`0x09`/`0x14` byte-for-byte across Native/Server, WebHID, and `?sim=1`.

## 3. LEOBOG Gm3 Mouse (`258A:0138` / `0136`, `MI_01&Col07`)
520B Feature Reports (`REPORT_ID = 0x09`), write checksum `buf[1] = sum(buf[2..]) & 0xFF` (`0x05`/`0x07`/`0x09` replies echo header checksum `sum(buf[2..8])`).
- Live-verified: `ping` (`0x07`), `psd` (`0x05`, PAW3311 `3311-2`), `battery` (`0x09`, `76%`), `config` (`0x44`/`0x04` 400B, stage 2 `1200→1400→1200`), `keymap` (`0x41`/`0x01`, wire descriptors `[0x01, 1..5, 0x01, 0x00]`).
- API contracts: `POST /api/mouse/apply-config` uses `Gm3LedOptionPatch` (omitting `flags`/`colors[1..7]` preserves hardware bytes verbatim; explicit `flags` overwrites `0..=127`). `POST /api/mouse/apply-buttons` enforces Left Click (`b0==1 && (b1==1 || b1==0x11)`) and merges `<40B` onto live 40B keymap. `disconnect` acquires `BusyGuard`.

## 4. Universal SOCD, Tray & Hz Testers (v1.1.0)
- **SOCD (`peripheroo-socd`)**: inspired by `Qiasfah/Null-Movement-Script` using scan codes (extended `E0` preserved). Uncontested keys pass through; auto-repeat on suppressed keys swallowed; release-before-press; duplicate/self pairs rejected; `synth_down` tracked so stopping never leaves stuck keys. Opt-in only (off by default on foreground start); emergency kill switch `Ctrl+Alt+Pause`.
- **Tray & Auto-start**: `peripheroo.exe` minimizes to Win32 notification tray on `X` based on `closeBehavior` (`ask` prompts `Yes/No/Cancel` on first close, saved to `socd.json` and editable in **Settings**). Second launch wakes the hidden window. `--background` starts silently in tray with saved SOCD pairs active; **Start SOCD silently with Windows** toggles `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\PeripherooSOCD` (off by default).
- **Hz Testers**: live polling-rate meters (`Current`, `Avg`, `Peak`, `Min Δt`, count, SVG bar graph) on **Keyboard** (`Hz Tester` tab, key event deltas), **Mouse** (`Hz Tester` tab, `pointerrawupdate` + coalesced events), and **Gamepad** (`Hz Tester` card, `gamepad.timestamp`).
- **Gamepad Tester**: 100% client-side Web Gamepad API (4 slots, raw meters, 32-bin circularity RMS, radial deadzone/curve shaping, dual-rumble, Xbox/PS SVG swap, JSON snapshot).

## 5. Verification Status (2026-12-27)
- `cargo test --workspace`: **all passed, 0 warnings** (`eyooso-hid` 2, `eyooso-protocol` 26, `eyooso-profile` 7, `eyooso-cli` 5, `eyooso-web` 11, `leobog-gm3` 8, `peripheroo-socd` 11).
- `tools/page-test` (`npm test`): **114/114 passed** (`test.mjs` 60/60, `gamepad.test.mjs` 54/54).
- `cargo build --release`: clean v1.1.0 build copied to `dist\`; `dist\eyooso.exe --version` → `eyooso 1.1.0`.
- Live smoke tests: `/api/socd/*` (`WH_KEYBOARD_LL` start/duplicate reject/AHK v2 export/stop) + `socd.json` preferences verified; browser audit at `1440×900` (`/?sim=1` + read-only `/`) passed 10/10 on v1.0.0 with 0 console errors.
- Preserved user baselines (2026-12-26): 14 custom KB keys (incl. `ESC` `QT=0.0`, `W/A/S/D` `0.2 RT 0.1`), `Breath 5/5 3/5 #ff0000`, Gm3 `1000 Hz / 2 ms / 800..12000 DPI`.

## 6. Safety & Hygiene Rules
- Never run `E-YOOSO.exe` / `OemDrv.exe` concurrently with hardware writes (Windows grants shared MI_02 handles).
- Always pair `18 02` opener + `18 <mode>` write with the same cell bitmap; read back after every write.
- Valid travel: `0.1–4.0 mm` (QT `0.0–4.0 mm`). Replay vendor-exact shapes only; never probe unknown vendor reports.
- Keep repo free of secrets, personal paths, and `file:///` links. Destructive resets require `confirm: true`.

## 7. Open / Deferred Items
- **On hold**: Universal Plug-and-Play v2 plan (`peripheroo-core`, parametric SVG keyboard/mouse layouts, OS settings, `WM_INPUT` polling meter, QMK/VIA, HID LampArray, HID++).
- **Manual smoke tests for v1.1.0**: test physical SOCD feel + `Ctrl+Alt+Pause` + first-time `X` popup + all 3 Hz Testers inside `peripheroo.exe`; test browser-direct WebHID chooser with Native/Server disconnected.
- **Release hygiene**: add `LICENSE` and `CHANGELOG.md`; review redistribution rights for vendor-extracted `keyboard-7153.png` and `mouse-gm3.png`.
- **Minor code follow-ups**: prune unused `tower-http`/`hex` in `eyooso-web/Cargo.toml` if unused; align `set_keys` `qt_*` rejection when `rapid_trigger: false`; Gm3 LED UI sliders cap at `0..9` (protocol allows `0..15`); key remap (`0x04/05/06/13`), Senior DKS/MT/TGL (`0x22`), and macro (`0x18`, Gm3 `0x43`) UIs remain local presets.
