# Peripheroo (E-YOOSO & LEOBOG Gm3) — Agent Handoff

## 1. What this is

Rust replacement for the E-YOOSO magnetic-axis keyboard software
(`C:\Program Files (x86)\E-YOOSO MAGNETIC AXIS KEYBOARD\E-YOOSO.exe` + `witmodSdk.dll`,
Qt5 C++ app by Witmod) and LEOBOG Gm3 mouse software (`OemDrv.exe`).
Workspace: `peripheroo` (`d:\Code\peripheroo`, Cargo workspace, **7 crates**:
`eyooso-hid`, `eyooso-protocol`, `eyooso-profile`, `eyooso-cli`, `eyooso-web`,
`peripheroo-desktop`, `leobog-gm3`). All crates are currently `version = "0.1.0"`.
Release binaries (built into `target\release\`, optionally copied to `dist\`):
`peripheroo.exe` (native `tao`+`wry` desktop app), `eyooso-web.exe` (Axum +
embedded WebHID page on `127.0.0.1:3030`), and `eyooso.exe` (CLI).

## 2. Hardware facts (verified live 2026-12-26)

- Keyboard enumerates as `0416:7372` (M484 family), 6 HID interfaces.
  Config interface is **MI_02, usage page `FF1B:0091`** (vendor-specific).
- Live identity: `"M484,20,KB,FR,7153_AUSXHERGB,V1.11.04"`, build date
  `"Apr 11 2024,11:20:58"`, token `"<32-char device token>"`,
  max travel `4.0mm` (`0x28`), speed `3`, rate `8`.
- Physical layout: **`KeyInfo_7153_AUSXHERGB.config`** (61-key 60% ANSI; bottom row
  `LCTRL LWIN LALT SPACE RALT FN MENU RCTRL`). The old web UI erroneously used the
  68-key `7186_AUSHERGB` config.
- Transport: **64-byte output reports** (report ID `0x01` first byte), 64-byte
  input reports. USB endpoints OUT `0x04`, IN `0x83`. No HID feature reports.

## 3. Protocol, command `0x21` (6×22 matrix — solved 2026-12-26)

Disassembly of `E-YOOSO.exe` + `witmodSdk.dll` (`dumpbin /disasm:bytes`) and Qt
resource extraction (`qt_resource_data` base `0x21f7ac`) revealed the complete
protocol and solved the two-month actuation targeting bug:

- `witmodSdk.dll` (`CWitmodHid_HidWriteBuff` at `10008360`) translates internal
  command `0x29` → wire command `0x21`.
- **6×22 matrix, NOT flat `1..61` key ids:**
  - `E-YOOSO.exe` `0046E042` / `0046E2D0`: loops `col = 0..21`, `row = 0..5`,
    packs `pkt[7 + col] |= (1 << row)`.
  - `E-YOOSO.exe` `0046E900`: `18 05 <row> <col>` puts `row` at byte 7, `col` at byte 8.
  - Why the old flat model broke: `18 05 01 <K>` overflowed row 1's 22-column stride
    into later rows (`24 = (2,2) W`, `46..48 = (3,2..4) A/S/D`, `55..56 = (3,11..12) ;/'`,
    `43 = (2,21)` and `45 = (3,1)` empty gaps). Old `byte 7 = 0x02` was `(1,0) ESC`;
    old `byte 13 = 0x20` was `(5,6) SPACE`; old "flags `01 01`" at answer bytes 10/11
    were `QuickTriggerPressNum = 0.1mm`, `QuickTriggerReleaseNum = 0.1mm`.
- **Exact packets** (`[01 21 00 00 00 18 <sub> ...]`):
  - `18 02 <22B matrix>` — session opener / arm matrix bits (`0046DEE0`). Armed bits
    persist in NVM across processes and power cycles; writes apply to `marked ∩ armed`.
  - `18 05 <row> <col>` — select cell. Answer:
    `01 21 00 00 00 04 05 <mode> <trig> <rel> <qt_p> <qt_r>` (0.1 mm units).
    Answers carry no cell id; pairing is temporal, so read-back uses quiet-drain +
    double-read confirmation (3rd-read tie-break; `unstable` if no majority).
  - `18 <mode> <22B matrix>` — write bytes `29..=32 = [trig, rel, qt_p, qt_r]`:
    - `0x00`: linked trigger/reset, Rapid Trigger OFF
    - `0x01`: separate trigger/reset, Rapid Trigger OFF
    - `0x0c`: linked trigger/reset, Rapid Trigger ON (`qt_p == qt_r`)
    - `0x0d`: separate trigger/reset, Rapid Trigger ON (independent `qt_p`, `qt_r`)
    (Verified in `E-YOOSO.exe` `004D1150` & `004D0300` and live hardware.)
  - `18 03` — reset / exit calibration (`00478600`).
  - `18 04` / `18 0a` / `18 09` — query max travel (`0x28`), speed (`3`), rate (`8`);
    `18 09 01 <val>` / `18 0a 01 <val>` set rate/speed.
  - `18 06` — exit sensitivity mode (`0046E7C0`).
  - `18 07 <status>` — calibration control (`0046F470`).
  - `18 08 01 00` — query calibrated keys bitmap (`buf[8..30]`, `0046FCD0`).
    Status handler (`0046180F` → `0046F8E0`): `0` = `"The key calibration successful"`,
    `1` = `"The key calibration runing"`, `2` = `"The key calibration failed"`,
    other = `"Unknow"` (live device returns `status=4, cells=0` when idle).
- **Exact `7153_AUSXHERGB` 61-key matrix** (every row sums to 15.00u):
  - Row 1 (`0x02`, 14): `0:ESC, 1:1..12:=, 14:BKSP` (col 13 empty)
  - Row 2 (`0x04`, 14): `0:TAB, 1:Q..12:], 14:\` (col 13 empty)
  - Row 3 (`0x08`, 13): `0:CAPS, 2:A..12:', 14:ENTER` (cols 1, 13 empty)
  - Row 4 (`0x10`, 12): `0:LSHIFT, 2:Z..11:/, 12:RSHIFT` (col 1 empty)
  - Row 5 (`0x20`, 8): `0:LCTRL, 1:LWIN, 2:LALT, 6:SPACE, 9:RALT, 10:FN, 11:MENU, 12:RCTRL`
  - Row 0 empty on 61-key ANSI.
- **Vendor config directory**: `%APPDATA%\E-YOOSO\UserConfig\`
  contains `WitmodConfig.ini`, `SeniorKeyConfig.xml`, `appProfile_Default.xml`, and
  two empty `appProfile_Magnetic.xml` files under `7153_AUSXHERGB\<device-uid>\`.

## 4. Verification status

### 2026-12-26 baseline (last executed)
- **Rust tests**: `cargo test --workspace` green (26/26 total: `eyooso-protocol` 19/19,
  `eyooso-profile` 4/4, `leobog-gm3` 3/3, zero warnings).
- **DOM regression harness**: `tools/page-test` (`npm test`) — **93/93 passed**
  (`test.mjs` 39/39, `gamepad.test.mjs` 54/54).
- **Release build**: `dist\eyooso.exe`, `dist\eyooso-web.exe`, and `dist\peripheroo.exe`
  matched `target\release\` prior to the 2026-12-27 audit.

### 2026-12-27 V1.0 audit pass (code reviewed; commands **pending execution** in `d:\Code\peripheroo`)
- `eyooso-hid`, `eyooso-protocol`, `eyooso-profile`, `eyooso-cli`:
  FF1B preference, empty/zero-len buffer guards, `custom_light_page` page/alignment
  checks, `quiet_drain` + `wait_ms`/len clamps, `magnetic_write_cells` mode/travel
  bounds, `mm_to_x10` NaN/Inf guard, `from_xml` BOM + `validate()`, CLI `resolve_qt`
  (separate `0x0d` QT preserved, `--qt-*` rejected when RT off), `pcap.rs` overflow/27B
  USBPcap v1 header fixes, `write_exp.rs` bounds guards. New unit tests added in all 4 crates.
- `leobog-gm3`, `eyooso-web/src/mouse.rs`:
  non-ASCII `parse_hex_rgb` panic fix, lossless `Gm3LedOptionPatch` (omitted `flags`/colors
  preserved verbatim; explicit `flags` overwrites `0..=127`), strict config/stage/DPI/LED
  validation, `MAX_PAYLOAD_LEN = 512` + short-reply rejection in `xfer`, RAII `BusyGuard`
  (incl. `disconnect`), 40B keymap merge preserving bytes `20..40`, `verify_config_patch`
  covering LOD/active_stage/led_options, `warnings[]` and partial-failure cache handling.
  New unit tests added in both files.
- `eyooso-web/src/{lib,main}.rs`, `peripheroo-desktop`:
  RAII `Arc<OpGuard>` + `disconnect` race fix, `parse_rgb_hex` non-ASCII fix, NaN/Inf
  checks, `resolve_target_cell` / `resolve_rt_fields`, strict `parse_custom_light_grid`
  and `validate_sleep` (`10..=3600` / `60..=7200`, `light <= deep`), batch caps,
  loopback `Host`/`Origin`/`Sec-Fetch-Site` security middleware + headers,
  `window.__PERIPHEROO_NATIVE__ = true` + dark-theme init script, single-instance mutex,
  error log/`MessageBoxW`, clipboard/navigation/download guards, graceful shutdown.
  New unit tests added in `eyooso-web/src/lib.rs`.
- `eyooso-web/static/index.html`, `tools/page-test/test.mjs`:
  Native/WebHID/Sim parity for `0x07`/`0x08`/`0x09` (8 pages + mode `17`)/`0x14`,
  `Native (hidapi)` branding, `#lightSleep` seconds unification + `#kbSleep` sync,
  `#rgbColor` swatch sync, `refreshControls()` utility button states, `#mLightMode`
  cached `ledOptions` loading, `rawButtons` clear on disconnect/`buttons: null`,
  `#perfSpeedApply` NaN guard, `escHtml` XSS fixes, strict XML/JSON import validation,
  `loadLS` shape guards, macro recorder safety, delayed blob `revokeObjectURL`, and
  banner/grid responsive layout fixes. New DOM checks added in `test.mjs`.
- **Live hardware CLI verification**:
  - `device-info auto`: exact identity/build/token/`4.0mm`/speed `3`/rate `8`.
  - `calibrated auto`: `status=4 (idle / unknown) cells=0`.
  - `read-all auto`: 61/61 clean reads matching live board state (14 customized keys,
    47 default `0x00 2.0/2.0 rt=off`).
  - Mode transitions on `Q (2,1)`: `0x00 → 0x01 (1.6/2.2) → 0x0c (1.4 RT 0.2/0.2) →
    0x0d (1.2/1.8 RT 0.2/0.3) → 0x00 (2.0/2.0)` — all verified.
  - Cross-row writes + restores to `0x00 2.0/2.0 rt=off`: `BKSP (1,14)`, `F (3,5)`,
    `RSHIFT (4,12)`, `RALT (5,9)`, `RCTRL (5,12)` — all verified.
- **Live hardware `eyooso-web.exe` API verification**:
  - `/api/layout`, `/api/connect`, `/api/init`, `/api/status`, `/api/calibrated`,
    `/api/read-keys {all:true}` (61/61, `errors=0`, 14 customized keys matched),
    `/api/set-key` (`Q 0x0d` verified + restored `0x00`),
    `/api/set-keys` (`{Q, E} 0x0c` `2/2` verified + restored `0x00`),
    `/api/disconnect` — all passed.
- **User's 14 customized keys (preserved untouched)**:
  `ESC (1,0) 0x0c 2.0/2.0 qt=(0.0,0.0)`, `W (2,2) 0x0c 0.2 qt=0.1`,
  `A/S/D (3,2..4) 0x0c 0.2 qt=0.1`, `;/ ' (3,11..12) 0x0c 0.2 qt=0.1`,
  `LSHIFT (4,0) 0x0c 2.0 qt=0.1`, `Z/X (4,2..3) 0x0c 0.3 qt=0.1`,
  `C (4,4) 0x0c 0.2 qt=0.1`, `V (4,5) 0x00 1.5`,
  `LCTRL (5,0) 0x0c 0.2 qt=0.1`, `SPACE (5,6) 0x0c 2.0 qt=0.1`.

## 5. Tooling & REA status

- `dumpbin.exe /disasm:bytes` (Visual Studio MSVC build tools) used for static
  disassembly of `E-YOOSO.exe` and `witmodSdk.dll`.
- Disassembly & extracted Qt configs are kept outside the repository.
- `crates/eyooso-cli/src/bin/write_exp.rs` retains legacy row-1 helpers (`WRITE_MAX_KEY=21`)
  so it still compiles; do not use flat key indices for new code.

## 6. Safety rules

- Avoid running `E-YOOSO.exe` and this driver concurrently during writes; Windows
  opens MI_02 with shared read/write access, so another caller's `select` answers
  can collide with ours.
- Always send `18 02` opener + `18 <mode>` write with the same cell bitmap; never
  send multi-bit writes unless every targeted key should receive the same record.
- Writes persist in device NVM across power cycles; read back after every write.
- Valid travel range: `0.1–4.0 mm` (QT `0.0–4.0 mm`). Replay vendor-exact shapes only.
- Note: `E-YOOSO.exe` pushes its saved state on launch and its UI is optimistic.

## 7. Lighting, System & LEOBOG Gm3 Mouse (verified 2026-12-26)

- **E-YOOSO RGB Lighting (`crates/eyooso-protocol/src/lighting.rs`)**:
  - `witmodSdk.dll` maps internal `0x00..=0x1b` → wire `internal + 1` (`0x06 → 0x07` KB light,
    `0x07 → 0x08` side light, `0x08 → 0x09` custom per-key RGB, `0x13 → 0x14` system/sleep/reset).
  - Live KB light (`0x07 01` query, `0x07 0e` write + `ms_tag` BE at bytes `62..64`) **verified**:
    `Static #00ff88` write+read-back and restore to `Breath (mode=2) bri=5 spd=3 #ff0000 colorful=true dirOpt=5` passed.
  - Sleep query (`0x14 02 00 00 01`) **verified**: `lightSleepSec=60, deepSleepSec=1800`.
  - Side light (`0x08`): read succeeds (`mode=2 bri=4 spd=4`), write leaves `7153_AUSXHERGB` unchanged (no programmable side strip on 60% chassis).
  - Custom per-key RGB (`0x09`): 8 pages (7×54B + 1×18B) in 6×22 row-major order.
- **LEOBOG Gm3 Mouse (`crates/leobog-gm3/src/lib.rs`, `258A:0138` wireless / `0136` wired)**:
  - `MI_01&Col07`, 520-byte `HidD_SetFeature`/`GetFeature` Report ID `0x09`, `buf[1] = sum(buf[2..]) & 0xFF`
    (note: `0x05`/`0x07`/`0x09` responses echo the header checksum `sum(buf[2..8])`).
  - Live-verified: `ping` (`0x07`), `psd` (`0x05` = `04 00 00 00 00 23`, PAW3311 `3311-2`),
    `battery` (`0x09` = `76%`), `config` (`0x44`/`0x04` 400B, stage 2 `1200 → 1400 → 1200` verified!),
    and `keymap` (`0x41`/`0x01`, wire descriptors `[0x01, 1..5, 0x01, 0x00]`).
  - Baseline mouse state preserved: `1000 Hz`, `2 ms` debounce, `5 min` sleep, active stage `0`
    (`800, 1200, 2400, 4800, 7200, 12000` DPI).
  - API contract (2026-12-27): `POST /api/mouse/apply-config` uses `Gm3LedOptionPatch`
    (all fields except `mode_id` optional; omitting `flags` or trailing `colors` preserves
    hardware bytes; explicit `flags` in `0..=127` overwrites bits). `POST /api/mouse/apply-buttons`
    accepts `20..=40B` (`%4==0`, enforces Left Click `b0==1 && (b1==1 || b1==0x11)`) and
    merges `<40B` writes onto the live 40B keymap so bytes `len..40` are preserved.
    `POST /api/mouse/disconnect` acquires `BusyGuard`.
- **Keyboard lighting/system wire notes (WebHID + Rust parity)**:
  - `0x09` custom RGB uploads 8 pages (`7×54B + 1×18B`, 6×22 row-major) followed by
    `0x07` mode `17` (`bri=1..5`, `spd=3`, RGB white, `dirOpt=0`, `colorful=0`).
  - `0x14` sleep query response does NOT filter on `buf[5]` (live RX[23] has `buf[5]=0x00`);
    server validates `lightSleepSec` `10..=3600`, `deepSleepSec` `60..=7200`, `light <= deep`.
- **Desktop & Security (`peripheroo-desktop`, `eyooso-web`)**:
  - `peripheroo-desktop` injects `window.__PERIPHEROO_NATIVE__ = true` before page load
    and serves on `127.0.0.1:3031..3035` (ephemeral fallback).
  - `security_middleware` rejects non-loopback `Host`, non-loopback/null `Origin`, and
    `Sec-Fetch-Site` other than `same-origin`/`none` on `/api/*`, and sets
    `X-Content-Type-Options: nosniff`, `X-Frame-Options: DENY`,
    `Referrer-Policy: no-referrer`, and `Cache-Control: no-store` on `/api/*`.

## 8. Gamepad tester (web UI, 2026-12-26)

- 100% client-side in `crates/eyooso-web/static/index.html` (`#sec-gamepad`, JS block
  "Gamepad Tester"); no backend routes or assets. Single rAF polling loop
  (`gpLoop → gpPoll`), paused outside the Gamepad section; `setSection("gamepad")`
  forces a repaint, `setSection(other)` stops any continuous vibration.
- LocalStorage key `pr_gamepad` holds `{dzIn, dzOut, curve, vibStrong, vibWeak, vibMs,
  circularity}` (validated/clamped on load; exported in profile `extras.gpState`).
- Layout follows the hardwaretester.com/gamepad model in Peripheroo styling: 4-slot
  strip with live mini telemetry → live tester (stick plots, circularity toggle,
  triggers, raw B0..Bn meters, raw axes) → controller map + vibration + device info
  in the side column; deadzone/curve card below the tester.
- Circularity: 32 polar bins (11.25°) storing max radius while `|stick| > 0.2`;
  `Err = RMS(1 − r)` over touched bins; wedges are 55% accent polygons; `Err —`
  instead of NaN before any sample. Peak deflection resets via `Reset peak`
  (also clears circularity when active).
- Shaping: `gpShaped(x, y)` applies radial inner/outer deadzone + linear/aggressive
  (`n^0.65`) / precision (`n^1.7`) curve; tanh not used. Raw plots/readouts stay raw;
  only "Processed output" and the deadzone ring use `gpState`.
- Controller map lives in `#gpArt` (420×364 viewBox): `.art-base` outlines +
  `.art-live-shape[data-gp-fill]` overlays driven by `fill-opacity`; left stick knob
  group translates ±13 px; PlayStation ids (`/playstation|dualsense|dualshock/` or
  `/054c/`) swap D-pad (`translate(-54 -72)`) and left-stick/ring positions.
- Vibration: `dual-rumble` via `gp.vibrationActuator.playEffect`; Play test uses
  `vibMs` / `vibStrong` / `vibWeak`; Continuous pulses 1 s every 0.9 s; Stop, window
  blur, pad disconnect and leaving the section all call `reset()` and clear timers.
- Tests: `tools/page-test/gamepad.test.mjs` (54 checks) + `test.mjs` (39 checks) run by
  `npm test`.

## 9. Open items (V1.0 release readiness)

- Re-run `cargo check --workspace --all-targets`, `cargo test --workspace`,
  `npm test` in `tools/page-test`, and `cargo build --release` in `d:\Code\peripheroo`.
- Run `git status` and a quick secret/personal-path scan after reopening `d:\Code\peripheroo`.
- Add `LICENSE` and `CHANGELOG.md` (not currently present), and decide whether to bump
  all 7 crates from `0.1.0` to `1.0.0`.
- Review redistribution rights for vendor-extracted `keyboard-7153.png` and `mouse-gm3.png`.
- Manual live hardware smoke tests: `peripheroo.exe` (Native mode lighting/custom/sleep/Win Lock,
  Gm3 mode switch + button save, JSON/XML export, dark mode, single-instance) and browser-direct
  WebHID chooser (disconnect Native/Server first).
- Minor follow-ups: check `eyooso-web/Cargo.toml` for unused `tower-http`/`hex` deps;
  align `set_keys` rejection of `qt_* > 0` when `rapid_trigger: false` with `set_key`;
  note Gm3 lighting UI sliders cap at `0..9` while protocol allows `0..15`;
  consider separating `mouseDirty` for config vs buttons, reverting `#lightSleep` on write error,
  and displaying non-preset firmware sleep values if returned by hardware.
- Optional features: calibration start/stop UI (`18 07`), additional Witmod keymaps
  (`7186_AUSHERGB`, etc.) via `/api/layout`, CI `cargo clippy` / `fmt --check` / release workflow.
