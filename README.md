<img width="1672" height="941" alt="image" src="https://github.com/user-attachments/assets/2cd10bbe-6d4e-4d7d-b82e-fdc2d29e1e57" />


# Peripheroo

Unified Rust driver, native desktop app, and local web console for:
- **E-YOOSO `7153_AUSXHERGB`** magnetic-axis keyboard (`0416:7372`, 61-key 60% ANSI) —
  actuation, Rapid Trigger, **live RGB lighting (`0x07`)**, custom per-key RGB (`0x09`),
  sleep timers & Win Lock (`0x14`), polling rate & scan speed.
- **LEOBOG Gm3** wireless/wired mouse (`258A:0138` / `258A:0136`, PAW3311 `3311-2`) —
  **live battery % (`0x09`)**, up to 6 DPI stages (X/Y independent + colors), polling rate
  (`125–1000 Hz`), debounce (`2–12 ms`), sleep timer, LED options (`0x44`/`0x04`),
  button keymap (`0x41`/`0x01`), and factory reset (`0x06`).
- **Gamepad** — live browser Gamepad API tester: 4-slot controller strip with per-pad
  activity ticks, labeled controller map, raw button/axis meters, stick plots,
  circularity test, peak tracking, vibration controls, and deadzone/curve preview.

Replaces the proprietary vendor apps (`E-YOOSO.exe` + `witmodSdk.dll` and `OemDrv.exe`)
with documented Rust protocol crates and a clean Light/Dark UI.

All 61 keyboard keys (**actuation, Rapid Trigger, and RGB `0x07`**) and the **LEOBOG Gm3
(`0x05`/`0x07`/`0x09`/`0x41`/`0x44`/`0x04`)** are **hardware-verified** (2026-12-26)
against static disassembly, Frida captures, and live connected devices.

## Layout

- `crates/eyooso-hid` — device discovery (`list_supported`, `list_matching`) + 64B output
  reports and 520B feature reports over `hidapi`.
- `crates/eyooso-protocol` — 6×22 matrix framing, `7153_AUSXHERGB` 61-key map,
  device info/calibration queries, verified session flows (`init_session_info`,
  `read_cell_checked`, `set_cell`, `set_cells`), and `lighting` module
  (RGB `0x07`, side light `0x08`, custom per-key RGB `0x09`, sleep/Win Lock/reset `0x14`).
- `crates/leobog-gm3` — LEOBOG Gm3 (`258A:0138`/`0136`, `MI_01&Col07`) 520-byte
  feature-report protocol (`0x09`), checksum, `Gm3Config` lossless 400-byte round-trip,
  battery, PSD, DPI stages, polling, debounce, sleep, LED options, keymap, macro, and reset.
- `crates/eyooso-profile` — `MagneticProfile` XML import/export (supports
  `row`, `col`, `mode`, `actuation_x10`, `reset_x10`, `rapid_trigger`,
  `qt_press_x10`, `qt_release_x10`).
- `crates/eyooso-cli` — `eyooso` CLI (`list`, `device-info`, `calibrated`,
  `read-all`, `read-keys`, `read-matrix`, `set-key`, `decode`, `monitor`, …).
- `crates/eyooso-web` — shared Axum router/assets (`eyooso_web::build_router`),
  loopback `Host`/`Origin`/`Sec-Fetch-Site` security middleware, RAII busy guards
  (`OpGuard` / `BusyGuard`), and the standalone web server binary
  (`eyooso-web.exe` on `http://127.0.0.1:3030`).
- `crates/peripheroo-desktop` — native Rust desktop app (`peripheroo.exe`, built
  with `tao` + `wry` / WebView2) wrapping the exact same backend and UI in a
  standalone window (ports `3031..3035` with ephemeral fallback, single-instance
  guard, `window.__PERIPHEROO_NATIVE__ = true`, startup error log/dialog at
  `%LOCALAPPDATA%\Peripheroo\error.log`, clipboard, download/navigation guards,
  and graceful shutdown).

## Quick start

Download `peripheroo.exe`, `eyooso-web.exe`, and `eyooso.exe` from the GitHub
Releases page (or [build from source](#testing--build) into `target\release\`):

```powershell
# Native desktop app (opens a standalone Peripheroo window via WebView2)
.\peripheroo.exe

# Web console (server mode talks to the keyboard via Rust/hidapi)
.\eyooso-web.exe          # then open http://127.0.0.1:3030

# CLI (pass "auto" to auto-pick MI_02 / FF1B:0091)
.\eyooso.exe list
.\eyooso.exe device-info auto
.\eyooso.exe calibrated auto
.\eyooso.exe read-all auto
.\eyooso.exe read-keys auto W A S D "5,12"
.\eyooso.exe set-key auto Q 1.4 --reset-mm 1.8 --rt --qt-press 0.2 --qt-release 0.3 --yes
.\eyooso.exe set-key auto Q 2.0 --reset-mm 2.0 --no-rt --yes
```

`set-key` accepts a key label (`W`, `ESC`, `SPACE`, `RCTRL`, …), a `row,col`
matrix coordinate (`2,2`, `5,12`), or a layout id (`1..=61`).

Close `E-YOOSO.exe`, other `eyooso` processes, and disconnect other web tabs
before writing or switching transports — Windows grants shared handles on
MI_02 (`FF1B:0091`), so concurrent callers can collide on temporal select answers.

## Protocol, command `0x21` (6×22 magnetic matrix)

Transport: 64-byte **output reports** (report ID `0x01`) to vendor interface
**MI_02, usage page `FF1B:0091`** — no feature reports are used.
Inside `E-YOOSO.exe` this is command `0x29`; `witmodSdk.dll`
(`CWitmodHid_HidWriteBuff`) translates `0x29` → wire `0x21`.

Report shape: `[01 21 00 00 00 18 <sub> ...]`.

- **Matrix bitmap** (opener `18 02` and writes `18 <mode>`):
  22 column bytes at `pkt[7..29]` (`col = 0..21`), bit `1 << row` (`row = 0..5`)
  at `pkt[7 + col]`. Opener bits arm keys in device NVM; writes apply to
  `marked ∩ armed`.
- **Select / read**: `18 05 <row> <col>` (`row` at byte 7, `col` at byte 8).
  Answer: `01 21 00 00 00 04 05 <mode> <trig> <rel> <qt_p> <qt_r>` (0.1 mm units).
- **Write modes** (`pkt[6]`, bytes `29..=32` = `[trig, rel, qt_p, qt_r]`):
  - `0x00` — linked trigger/reset, Rapid Trigger OFF
  - `0x01` — separate trigger/reset, Rapid Trigger OFF
  - `0x0c` — linked trigger/reset, Rapid Trigger ON (`qt_p == qt_r`)
  - `0x0d` — separate trigger/reset, Rapid Trigger ON (independent `qt_p`, `qt_r`)
- **Write flow**: `18 02 <matrix>` → `18 05 <r> <c>` → `18 <mode> <matrix> [t r qp qr]`
  → `0x17` light-sync commit → double-read verify.
- **Queries**: `18 04` max travel (`0x28` = 4.0 mm), `18 0a` speed, `18 09` rate,
  `18 08 01 00` calibrated bitmap (`buf[8..30]`, status `0`=successful,
  `1`=running, `2`=failed, other=idle/unknown).
- **Other traffic**: `0x0D` identity/build date, `0x15` token, `0x0F` LED stream,
  `0x17` light-sync, `18 03` reset/exit calibration, `18 06` exit sensitivity mode,
  `18 07` calibration control.

Full protocol notes, reverse-engineering findings, and evidence live in
[AGENTS.md](AGENTS.md).

## Web UI

Three transports (header selector):

| Transport | What it does | Device access |
|---|---|---|
| **Native / Server (hidapi)** | Uses `/api/*` loopback backend (labeled **Native (hidapi)** inside `peripheroo.exe` via `window.__PERIPHEROO_NATIVE__`, **Server (hidapi)** in browsers) | Holds keyboard `MI_02` / mouse `MI_01&Col07` while connected |
| **WebHID (browser direct)** | Sends keyboard `0x21`/`0x07`/`0x08`/`0x09`/`0x14` reports directly via `sendReport(id, …)` | Browser holds `MI_02` (disconnect Native/Server first). Note: LEOBOG Gm3 WebHID button only probes `VID:PID`; live Gm3 tuning requires Native/Server `hidapi`. |
| **Simulated (`?sim=1`)** | Virtual `7153_AUSXHERGB` seeded with live snapshot (actuation, RT, lighting `0x07`/`0x08`/`0x09`, sleep/Win Lock/factory reset `0x14`) | none |

Features:

- Exact 61-key `7153_AUSXHERGB` layout (5 rows × 15.00u, no inert 7186 keys).
- Auto-reads all 61 keys, live lighting (`0x07`/`0x08`), and sleep timers (`0x14`)
  on Connect with double-read confirmation (3rd-read tie-break on stray answers;
  fails loudly as `unstable` on constant interference).
- Displays device identity badge (`7153_AUSXHERGB · V1.11.04 · 4.0mm`, tooltip with
  build date, speed, and rate).
- Full Rapid Trigger editing: linked/separate release point, RT toggle, QT Press
  and QT Release (supports `0.0–4.0 mm`), quick presets, amber vs teal RT gauges.
- Live RGB lighting (`0x07`, 18 modes), side light (`0x08`, 6 modes), custom
  per-key RGB (`0x09` 8-page upload + mode `17`), sleep timers (`10–3600 s` /
  `60–7200 s`), Win Lock, and factory reset (`0x14`) across Native/Server, WebHID,
  and Simulated modes.
- LEOBOG Gm3 hub (via Native/Server `hidapi`): live battery, 6 DPI stages
  (`100–12000`, step `100`, X/Y independent), polling (`125–1000 Hz`), debounce
  (`2–12 ms`), LOD, sleep (`1–60 min`), lossless per-mode `led_options` patching,
  button remapping (enforces Left Click, preserves bytes `20..40` on 5-button
  writes), and factory reset (`0x06`).
- Shift/Ctrl multi-select, `Select WASD` / `Select all` / `Clear sel`, and single-packet
  batch matrix writes (`/api/set-keys` / `setCells`).
- Profile **Export JSON** (v2), **Export XML** (`eyooso-profile` compatible), and
  **Import…** (strictly validated; groups identical mode/values into batched matrix writes).
- Key Config, Senior Keys (DKS/MT/TGL/SOCD), and Macros are local profile editors
  persisted in `localStorage` (firmware write UI pending).
- **Gamepad tester** (Web Gamepad API, no backend): 4-slot strip with live axes/buttons
  ticks, controller selector with auto-fallback on disconnect, friendly name + raw
  `VID:PID` badge, raw 7-segment button meters (`B0…Bn`) and center-origin axis meters,
  120 px stick plots with trail, polar circularity trace + RMS error, peak deflection,
  controller map (Xbox layout, PlayStation D-pad/stick swap, dimmed for non-standard
  pads), vibration test / continuous pulse / stop, one-click copy of the raw JSON
  snapshot, and an inner/outer deadzone + response-curve shaping preview.

## Testing & Build

```powershell
cargo check --workspace --all-targets
cargo test --workspace
cd tools\page-test; npm install; npm test
cd ..\..
cargo build --release
Copy-Item -Force target\release\eyooso.exe, target\release\eyooso-web.exe, target\release\peripheroo.exe dist\
```

- **2026-12-26 baseline (last executed)**: `cargo test --workspace` passed 26/26
  (`eyooso-protocol` 19/19, `eyooso-profile` 4/4, `leobog-gm3` 3/3) and
  `tools/page-test` passed 93 checks (`test.mjs` 39/39, `gamepad.test.mjs` 54/54).
- **2026-12-27 V1.0 audit additions (pending execution)**: additional unit tests
  were added across `eyooso-hid`, `eyooso-protocol`, `eyooso-profile`, `eyooso-cli`,
  `leobog-gm3`, and `eyooso-web` (`lib.rs` + `mouse.rs`), and additional DOM/wire-packet
  checks were added in `tools/page-test/test.mjs` (WebHID `0x07`/`0x08`/`0x09`/`0x14`
  parity, native branding, `escHtml` XSS safety, mouse `led_options` mode-switching
  & `rawButtons` handling, strict XML validation, disconnect reset). Run the commands
  above in `d:\Code\peripheroo` before tagging a release.

## Safety, Assets & V1.0 Release Checklist

- Writes persist in NVM across power cycles; CLI and web UI read back and verify
  every written cell automatically.
- Valid travel range is `0.1–4.0 mm` (QT `0.0–4.0 mm`). Avoid guessed bytes or
  rapid bursts — replay vendor-exact shapes only.
- `E-YOOSO.exe`'s UI is optimistic and its on-disk `appProfile_Magnetic.xml`
  files are empty; trust only device read-backs.
- `crates/eyooso-web/static/assets/keyboard-7153.png` and
  `crates/eyooso-web/static/assets/mouse-gm3.png` are device renders extracted from
  the vendor software (embedded via `include_bytes!` and served at
  `/assets/keyboard-7153.png` and `/assets/mouse-gm3.png`); review asset
  redistribution rights before publishing publicly if needed.
- **Before tagging V1.0**:
  - Run `cargo check --workspace --all-targets`, `cargo test --workspace`,
    `npm test` in `tools/page-test`, and `cargo build --release`.
  - Smoke-test live hardware: `peripheroo.exe` (Native mode lighting/custom/sleep/Win Lock,
    Gm3 mode switching + button save, JSON/XML export, dark theme, single-instance) and
    browser-direct WebHID chooser (with Native/Server disconnected).
  - Check `git status` for stray untracked files, add a `LICENSE` file and `CHANGELOG.md`
    if publishing publicly, and decide whether to bump all 7 crates from `0.1.0` to `1.0.0`.
