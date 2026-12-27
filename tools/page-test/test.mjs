// Offline DOM harness for the 7153_AUSXHERGB eyooso web console.
//
// Boots the real <script> against the real markup in linkedom with the
// built-in simulated keyboard (?sim=1), then verifies layout, auto-read of
// all 61 keys at their true (row, col) matrix addresses, Rapid Trigger badges,
// single & batch writes across ALL 5 rows (including previously broken
// keys like SPACE, ENTER, RCTRL, W, A, S, D), WebHID report normalization,
// interference handling, and XML/JSON profile round-trip.

import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import vm from "node:vm";
import { parseHTML, DOMParser } from "linkedom";

const here = dirname(fileURLToPath(import.meta.url));
const pagePath = join(here, "..", "..", "crates", "eyooso-web", "static", "index.html");
const html = readFileSync(pagePath, "utf8");
const scriptMatch = html.match(/<script>([\s\S]*?)<\/script>/);
if (!scriptMatch) throw new Error("no <script> block found in index.html");

const { window, document } = parseHTML(html);
const setGlobal = (name, value) =>
  Object.defineProperty(globalThis, name, { value, configurable: true, writable: true });
setGlobal("window", window);
setGlobal("document", document);
setGlobal("DOMParser", DOMParser);
setGlobal("navigator", {});
setGlobal("location", { search: "?sim=1" });
setGlobal("fetch", async () => { throw new Error("fetch unavailable in harness"); });
setGlobal("confirm", () => true);
setGlobal("getComputedStyle", () => ({ getPropertyValue: () => "" }));

for (const sel of document.querySelectorAll("select")) {
  Object.defineProperty(sel, "value", {
    configurable: true,
    get() {
      const opt = sel.querySelector("option[selected]") || sel.querySelector("option");
      return opt ? opt.value : "";
    },
    set(v) {
      for (const opt of sel.querySelectorAll("option")) {
        if (opt.value === v) opt.setAttribute("selected", "");
        else opt.removeAttribute("selected");
      }
    },
  });
}

vm.runInThisContext(scriptMatch[1], { filename: "index.html#script" });

const harness = `
(async () => {
  const failures = [];
  const lines = [];
  const check = (name, cond, detail) => {
    const suffix = cond ? "" : (detail ? "  [" + detail + "]" : "");
    lines.push((cond ? "PASS " : "FAIL ") + name + suffix);
    if (!cond) failures.push(name + suffix);
  };
  const until = async (cond, ms) => {
    const end = Date.now() + ms;
    while (!cond() && Date.now() < end) await new Promise(r => setTimeout(r, 15));
    return cond();
  };
  const \$ = id => document.getElementById(id);

  // 1 — boot & 7153_AUSXHERGB layout
  check("brand title is Peripheroo", /Peripheroo/.test(document.title));
  check("sim mode auto-selected from ?sim=1", $("mode").value === "sim");
  check("light theme active by default", document.documentElement.getAttribute("data-theme") === "light");
  applyTheme("dark");
  check("dark theme switches cleanly", document.documentElement.getAttribute("data-theme") === "dark");
  applyTheme("light");
  setBoardView("keymap");
  check("keymap view toggle sets data-view=keymap", $("boardStage").getAttribute("data-view") === "keymap");
  setBoardView("heatmap");
  check("heatmap view toggle sets data-view=heatmap", $("boardStage").getAttribute("data-view") === "heatmap");
  setBoardView("photo");
  check("photo view toggle sets data-view=photo", $("boardStage").getAttribute("data-view") === "photo");
  check("all 6 keyboard feature tabs exist",
        ["actuation","lighting","keymap","senior","macros","performance"].every(t => !!$("kbtab-" + t)));
  check("lighting apply button and card exist and apply cleanly", (() => {
    $("rgbBright").value = "4"; $("rgbBright").oninput();
    const dirtyBefore = !$("lightDirtyBadge").classList.contains("hidden");
    $("lightApplyBtn").click();
    const cleanAfter = $("lightDirtyBadge").classList.contains("hidden");
    return dirtyBefore && cleanAfter && $("lightStatusPill").textContent.includes("Saved");
  })());
  check("exact 18 E-YOOSO KB lighting modes and 6 side modes present",
        document.querySelectorAll("#rgbModeGrid button").length === 18 &&
        document.querySelectorAll("#sideMode option").length === 6,
        "kb=" + document.querySelectorAll("#rgbModeGrid button").length + " side=" + document.querySelectorAll("#sideMode option").length);
  check("LEOBOG Gm3 mouse section has photo, 5 hotspots, 6 DPI stages, 10 LED modes",
        !!document.querySelector('img[src="/assets/mouse-gm3.png"]') &&
        document.querySelectorAll(".gm3-hotspot").length === 5 &&
        document.querySelectorAll("#dpiStages .list-row").length === 6 &&
        document.querySelectorAll("#mLightMode option").length === 10);
  setSection("mouse");
  check("mouse section toggles visible", !$("sec-mouse").classList.contains("hidden") && $("sec-keyboard").classList.contains("hidden"));
  setSection("gamepad");
  check("gamepad section toggles visible", !$("sec-gamepad").classList.contains("hidden"));
  setSection("keyboard");
  const caps = [...document.querySelectorAll(".keycap")];
  check("exactly 61 keys rendered (no inert 7186 keys)", caps.length === 61, "got " + caps.length);
  check("zero read-only keycaps (all 61 writable)", document.querySelectorAll(".keycap.ro").length === 0);
  const rowSums = [...document.querySelectorAll(".krow")].map(row =>
    [...row.querySelectorAll(".keycap")].reduce((s, el) => s + parseFloat(el.style.flexGrow), 0));
  check("every row totals exactly 15.00u",
        rowSums.length === 5 && rowSums.every(s => Math.abs(s - 15) < 1e-6),
        rowSums.join(","));

  // Verify bottom row matches 7153_AUSXHERGB photo: CTRL WIN ALT SPACE ALT FN MENU CTRL
  const bottom = [...document.querySelectorAll(".krow")[4].querySelectorAll(".keycap")]
    .map(el => el.querySelector(".leg").textContent.trim() + "@" + el.dataset.rc);
  check("bottom row matches 7153_AUSXHERGB",
        bottom.join(",") === "LCTRL@5,0,LWIN@5,1,LALT@5,2,SPACE@5,6,RALT@5,9,FN@5,10,MENU@5,11,RCTRL@5,12",
        bottom.join(","));

  // 1b — lighting defaults, swatch sync, native branding, XSS escaping, mouse & import guards
  check("lightSleep boots to valid option matching seconds (60)",
        $("lightSleep").value === "60" &&
        [...$("lightSleep").querySelectorAll("option")].some(o => o.value === $("lightSleep").value),
        $("lightSleep").value);
  check("rgbColor.oninput syncs matching swatch active class", (() => {
    $("rgbColor").value = "#58c7b6";
    $("rgbColor").oninput();
    const hit = document.querySelector('#rgbSwatches button[data-color="#58c7b6"]');
    const ok = !!hit && hit.classList.contains("active");
    $("rgbColor").value = "#ff0000";
    $("rgbColor").oninput();
    return ok;
  })());
  check("lightReadBtn and system utilities start disabled before connect",
        $("lightReadBtn").disabled && $("perfSleepApply").disabled && $("perfSleepRead").disabled &&
        $("perfFactoryResetBtn").disabled && $("winLockToggle").disabled);
  check("native branding switches server option label cleanly", (() => {
    const srvOpt = $("mode").querySelector('option[value="server"]');
    const webOk = srvOpt.textContent === "Server (hidapi)" && transports.server.label === "server driver";
    window.__PERIPHEROO_NATIVE__ = true;
    applyNativeBranding();
    const natOk = srvOpt.textContent === "Native (hidapi)" && transports.server.label === "native driver";
    delete window.__PERIPHEROO_NATIVE__;
    applyNativeBranding();
    return webOk && natOk && srvOpt.textContent === "Server (hidapi)";
  })());
  check("escHtml prevents XSS in profile library, remaps, senior keys, and macros", (() => {
    savedProfiles = [{ name: '<img src=x onerror="1">', keys: [{ key: 1 }], created: new Date().toISOString() }];
    renderProfileLibrary();
    const profSafe = $("profLibrary").querySelectorAll("img").length === 0 && $("profLibrary").textContent.includes("<img");
    savedProfiles = [];
    renderProfileLibrary();

    keyRemaps = { "2,2": { type: "app", val: '<b class="xss">calc</b>' } };
    renderRemapList();
    const remapSafe = $("remapList").querySelectorAll(".xss").length === 0 && $("remapList").textContent.includes("<b");
    keyRemaps = {};
    renderRemapList();

    seniorKeys = [{ type: "MT", key: "W", tap: '<i class="xss">A</i>', hold: "B", ms: 100 }];
    renderSeniorList();
    const seniorSafe = $("seniorList").querySelectorAll(".xss").length === 0;
    seniorKeys = [];
    renderSeniorList();

    macros = [{ name: '<em class="xss">M</em>', repeat: "1", steps: [{ kind: "down", key: '<u class="xss">K</u>' }] }];
    activeMacroIdx = 0;
    renderMacros();
    const macroSafe = $("macroList").querySelectorAll(".xss").length === 0 && $("macroSteps").querySelectorAll(".xss").length === 0;
    macros = structuredClone(DEFAULT_MACROS);
    renderMacros();

    return profSafe && remapSafe && seniorSafe && macroSafe;
  })());
  check("mouse dirty flag, led_options preservation, stage deletion & DPI clamp", (() => {
    markMouseDirty(false);
    $("mbAction").value = "dpi";
    $("mbAction").onchange();
    const dirtyOk = !$("mouseDirtyBadge").classList.contains("hidden");
    $("mbAction").value = "left";
    $("mbAction").onchange();
    markMouseDirty(false);

    mouseState.ledOptions = [{
      mode_id: 3, name: "Colorful Tail", brightness: 4, speed: 7, colorful: true, flags: 7,
      colors: ["#ff0000", "#00ff00", "#0000ff", "#ffff00", "#00ffff", "#ff00ff", "#ffffff"],
    }];
    mouseState.ledMode = 0; mouseState.ledBright = 1; mouseState.ledSpeed = 2; mouseState.ledColorful = false; mouseState.ledColor = "#000000";
    $("mLightMode").value = "3";
    $("mLightMode").onchange();
    const modeLoadOk = mouseState.ledMode === 3 && mouseState.ledBright === 4 && mouseState.ledSpeed === 7 &&
      mouseState.ledColorful === true && mouseState.ledColor === "#ff0000" &&
      $("mLightBright").value === "4" && $("mLightSpeed").value === "7" && $("mLightColor").value === "#ff0000";
    mouseState.ledColor = "#112233";
    const patchedOpt = buildGm3LedOptionPatch();
    const optOk = modeLoadOk && patchedOpt.flags === 7 && patchedOpt.colors.length === 7 &&
      patchedOpt.colors[0] === "#112233" && patchedOpt.colors[1] === "#00ff00" && patchedOpt.colors[6] === "#ffffff";

    mouseState.ledOptions = [];
    const uncachedOpt = buildGm3LedOptionPatch();
    const uncachedOk = !("flags" in uncachedOpt) && uncachedOpt.colors[0] === "#112233";

    mouseState.stages = [
      { x: 400, y: 400, color: "#ff0000" },
      { x: 800, y: 800, color: "#00ff00" },
      { x: 1600, y: 1600, color: "#0000ff" },
    ];
    mouseState.activeStage = 2;
    renderMouse();
    document.querySelector('#dpiStages button[data-rm="0"]').click();
    const stageOk = mouseState.stages.length === 2 && mouseState.activeStage === 1 && mouseState.stages[1].x === 1600;
    const clampOk = gm3ClampDpi("abc") === 800 && gm3ClampDpi(99999) === 12000 && gm3ClampDpi(10) === 100;
    mouseState.rawButtons = [[1, 1, 1, 0], [1, 2, 1, 0], [1, 3, 1, 0], [1, 4, 1, 0], [1, 5, 1, 0], [8, 0xaa, 0, 6]];
    ingestGm3Payload({ config: { polling_hz: 1000, lod_code: 0, debounce_ms: 2, sleep_min: 5, led_mode: 0, stages: [{ x: 800, y: 800, color: "#ff0000" }], active_stage: 0 }, buttons: null });
    const rawClearedOk = mouseState.rawButtons.length === 0;
    const nanCfg = normalizeLightCfg({ mode: 2, brightness: "bad", speed: NaN, color: "#ff0000" }, 17, 5);
    const nanCfgOk = nanCfg.brightness === 5 && nanCfg.speed === 3;
    mouseState.stages = structuredClone(DEFAULT_MOUSE_STAGES);
    mouseState.activeStage = 0;
    mouseState.ledMode = 0;
    mouseState.ledColor = "#ff0000";
    mouseState.ledOptions = [];
    renderMouse();
    return dirtyOk && optOk && uncachedOk && stageOk && clampOk && rawClearedOk && nanCfgOk;
  })());

  // 2 — connect auto-initializes AND auto-reads all 61 keys
  $("connect").click();
  check("connect + init + auto-read-all completes",
        await until(() => state.connected && state.sessionReady && !state.busy && Object.keys(state.values).length === 61, 30000),
        "read " + Object.keys(state.values).length);
  check("device identity badge populated",
        /7153_AUSXHERGB/.test($("devBadge").textContent) && /4\.0mm/.test($("devBadge").textContent),
        $("devBadge").textContent);
  check("all hardware utility controls enabled on connect",
        !$("lightReadBtn").disabled && !$("perfSleepApply").disabled && !$("perfSleepRead").disabled &&
        !$("perfFactoryResetBtn").disabled && !$("winLockToggle").disabled);
  check("sim connect reads live lighting and sleep timers",
        $("lightStatusPill").textContent === "Live hardware" &&
        $("kbSleep").value === "60" && $("lightSleep").value === "60" && $("kbDeepSleep").value === "1800",
        $("lightStatusPill").textContent + " sleep=" + $("kbSleep").value + "/" + $("kbDeepSleep").value);

  // 3 — verify real live board snapshot mapped to TRUE keys!
  const expect = {
    "1,0":  { mode: 0x0c, t: 20, r: 20, qp: 0, qr: 0 }, // ESC
    "2,2":  { mode: 0x0c, t: 2,  r: 2,  qp: 1, qr: 1 }, // W
    "3,2":  { mode: 0x0c, t: 2,  r: 2,  qp: 1, qr: 1 }, // A
    "3,3":  { mode: 0x0c, t: 2,  r: 2,  qp: 1, qr: 1 }, // S
    "3,4":  { mode: 0x0c, t: 2,  r: 2,  qp: 1, qr: 1 }, // D
    "3,11": { mode: 0x0c, t: 2,  r: 2,  qp: 1, qr: 1 }, // ;
    "3,12": { mode: 0x0c, t: 2,  r: 2,  qp: 1, qr: 1 }, // '
    "4,0":  { mode: 0x0c, t: 20, r: 20, qp: 1, qr: 1 }, // LSHIFT
    "4,2":  { mode: 0x0c, t: 3,  r: 3,  qp: 1, qr: 1 }, // Z
    "4,3":  { mode: 0x0c, t: 3,  r: 3,  qp: 1, qr: 1 }, // X
    "4,4":  { mode: 0x0c, t: 2,  r: 2,  qp: 1, qr: 1 }, // C
    "4,5":  { mode: 0x00, t: 15, r: 15, qp: 0, qr: 0 }, // V
    "5,0":  { mode: 0x0c, t: 2,  r: 2,  qp: 1, qr: 1 }, // LCTRL
    "5,6":  { mode: 0x0c, t: 20, r: 20, qp: 1, qr: 1 }, // SPACE
  };
  const bad = [];
  for (const [rc, w] of Object.entries(expect)) {
    const got = state.values[rc];
    if (!got || got.mode !== w.mode || got.t !== w.t || got.r !== w.r || got.qp !== w.qp || got.qr !== w.qr) {
      bad.push(rc + "=" + JSON.stringify(got));
    }
  }
  check("every snapshot key matches its true (row, col) and RT values",
        bad.length === 0, bad.join("; "));
  check("W shows RT badge and 0.2mm",
        document.querySelector('.keycap[data-rc="2,2"]').classList.contains("rt-on") &&
        /0\.2/.test(document.querySelector('.keycap[data-rc="2,2"] .val').textContent));
  check("V shows plain 1.5mm without RT badge",
        !document.querySelector('.keycap[data-rc="4,5"]').classList.contains("rt-on") &&
        /1\.5/.test(document.querySelector('.keycap[data-rc="4,5"] .val').textContent));
  document.querySelector('.keycap[data-rc="1,0"]').click();
  check("ESC (1,0) preserves QT 0.0 in Inspector",
        $("rtToggle").checked && $("qtPress").value === "0.0" && $("qtRel").value === "0.0" && $("rangeWarn").classList.contains("hidden"),
        "qt=" + $("qtPress").value + "/" + $("qtRel").value);
  const cal = await transports.sim.calibrated();
  check("calibrated query returns status 0 and 61 cells",
        cal.status === 0 && cal.cells.length === 61,
        JSON.stringify({ status: cal.status, count: cal.cells.length }));
  const rSet = await transports.sim.setRate(4);
  const sSet = await transports.sim.setSpeed(2);
  check("sim polling rate & scan speed write + verify",
        rSet.verified && rSet.value === 4 && sSet.verified && sSet.value === 2,
        JSON.stringify({ rSet, sSet }));

  // 4 — write across ALL rows including previously unreachable SPACE (5,6), ENTER (3,14), RCTRL (5,12)
  document.querySelector('.keycap[data-rc="5,12"]').click();
  $("trig").value = "1.4";
  $("sepToggle").checked = true;
  $("reset").value = "1.8";
  $("rtToggle").checked = true;
  $("qtPress").value = "0.2";
  $("qtRel").value = "0.3";
  syncInspectorUi();
  check("mode computes 0x0d for separate + RT", $("insMode").textContent.includes("0x0d"), $("insMode").textContent);
  $("writeKey").click();
  await until(() => !state.busy, 15000);
  const rc512 = state.values["5,12"];
  check("RCTRL (5,12) writes mode 0x0d and verifies",
        rc512 && rc512.mode === 0x0d && rc512.t === 14 && rc512.r === 18 && rc512.qp === 2 && rc512.qr === 3,
        JSON.stringify(rc512));
  check("neighbor P (2,10) untouched", state.values["2,10"].t === 20 && state.values["2,10"].mode === 0x00);

  // 5 — batch write via Select WASD
  $("selWasd").click();
  check("Select WASD selects 4 cells", state.multi.size === 4);
  $("trig").value = "0.5";
  $("sepToggle").checked = false;
  $("reset").value = "0.5";
  $("rtToggle").checked = true;
  $("qtPress").value = "0.2";
  $("qtRel").value = "0.2";
  syncInspectorUi();
  $("applyBulk").click();
  await until(() => !state.busy, 15000);
  const wasdOk = ["2,2", "3,2", "3,3", "3,4"].every(rc => {
    const v = state.values[rc];
    return v && v.mode === 0x0c && v.t === 5 && v.r === 5 && v.qp === 2 && v.qr === 2;
  });
  check("batch write updated all 4 WASD cells", wasdOk);
  check("neighbor F (3,5) untouched by WASD batch", state.values["3,5"].t === 20 && state.values["3,5"].mode === 0x00);

  // 6 — XML round-trip preserves row, col, mode, rapidTrigger, qtPress, qtRelease
  const p = collectProfile();
  const xml = buildProfileXml("rt profile", p.keys);
  const back = parseProfileXml(xml);
  check("XML round-trip preserves 61 keys", back.keys.length === 61);
  const bw = back.keys.find(k => k.row === 5 && k.col === 12);
  check("XML round-trip preserves RCTRL separate+RT fields",
        bw && bw.mode === 0x0d && bw.trigger === 1.4 && bw.reset === 1.8 && bw.rapidTrigger && bw.qtPress === 0.2 && bw.qtRelease === 0.3,
        JSON.stringify(bw));

  // 7 — WebHID report-id, normalization & lighting/system wire packets (matching lighting.rs)
  const raw63 = pkSelectRC(3, 2).subarray(1);
  check("stripped 63B report with reportId 0x01 prepends 0x01",
        hex(normalizeReport(raw63, 0x01)) === hex(pkSelectRC(3, 2)));
  const rawId = new Uint8Array(63); rawId[0] = 0x0d; rawId[4] = 4;
  check("non-0x21 report (0x0d) with reportId 0x01 also normalizes",
        normalizeReport(rawId, 0x01)[0] === 0x01 && normalizeReport(rawId, 0x01)[1] === 0x0d);
  const rawLight = new Uint8Array(63); rawLight[0] = 0x07; rawLight[4] = 0x0c;
  check("lighting/system reports (0x07/0x14) normalize cleanly",
        normalizeReport(rawLight, 0x01)[0] === 0x01 && normalizeReport(rawLight, 0x01)[1] === 0x07 &&
        normalizeReport(pkQuerySleep(), 0x00)[1] === 0x14);
  check("reportId 0x00 raw 64B stays untouched",
        hex(normalizeReport(pkSelectRC(2, 2), 0x00)) === hex(pkSelectRC(2, 2)));

  // Wire-packet byte-for-byte checks against lighting.rs
  const kbRx = new Uint8Array([0x01, 0x07, 0x00, 0x00, 0x00, 0x0c, 0x02, 0x04, 0x02, 0xff, 0x00, 0x00, 0x00, 0x00, 0x00, 0x05, 0x01, 0x00]);
  const kbParsed = parseKbLightAnswer(kbRx);
  const kbTx = pkKbLightWrite(kbParsed, 0x1234);
  check("KB light query/parse/write match lighting.rs RX[03]",
        kbParsed && kbParsed.mode === 2 && kbParsed.brightness === 5 && kbParsed.speed === 3 &&
        kbParsed.color === "#ff0000" && kbParsed.dirOpt === 5 && kbParsed.colorful === true &&
        hex(kbTx.subarray(0, 18)) === "01 07 00 00 00 0e 02 04 02 ff 00 00 00 00 00 05 01 00" &&
        kbTx[62] === 0x12 && kbTx[63] === 0x34 &&
        pkKbLightWrite({ ...kbParsed, mode: 0, colorful: 1 }, 0)[16] === 0);
  const sideRx = new Uint8Array([0x01, 0x08, 0x00, 0x00, 0x00, 0x0c, 0x02, 0x03, 0x03, 0xff, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00]);
  const sideParsed = parseSideLightAnswer(sideRx);
  const sideTx = pkSideLightWrite(sideParsed, 0xabcd);
  check("Side light parse/write match lighting.rs RX[04]",
        sideParsed && sideParsed.brightness === 4 && sideParsed.speed === 4 &&
        sideTx[1] === 0x08 && sideTx[5] === 0x0d && sideTx[62] === 0xab && sideTx[63] === 0xcd);
  const cPages = buildCustomLightPages(0, { "2,2": "#112233", "5,12": "#aabbcc" });
  const cOffW = (2 * 22 + 2) * 3;
  const cPageW = Math.floor(cOffW / 54), cInW = cOffW % 54;
  let cBadRejected = false;
  try { pkCustomLightPage(0, 8, new Uint8Array(3)); } catch { cBadRejected = true; }
  let cUnalignedRejected = false;
  try { pkCustomLightPage(0, 0, new Uint8Array(5)); } catch { cUnalignedRejected = true; }
  check("custom RGB chunks into 8 pages (7x54B + 1x18B) and validates page/align",
        cPages.length === 8 && cPages.slice(0, 7).every(p => p[1] === 0x09 && p[5] === 54) &&
        cPages[7][4] === 7 && cPages[7][5] === 18 &&
        cPages[cPageW][6 + cInW] === 0x11 && cPages[cPageW][6 + cInW + 1] === 0x22 && cPages[cPageW][6 + cInW + 2] === 0x33 &&
        cBadRejected && cUnalignedRejected);
  const sleepRx = new Uint8Array([0x01, 0x14, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x3c, 0x07, 0x08]);
  const slParsed = parseSleepAnswer(sleepRx);
  const slTx = pkSetSleep(60, 1800, 0);
  check("sleep parse/write, win-lock, and factory reset match lighting.rs RX[23]",
        slParsed && slParsed.lightSleepSec === 60 && slParsed.deepSleepSec === 1800 &&
        hex(slTx.subarray(0, 13)) === "01 14 01 00 00 01 00 00 00 00 3c 07 08" &&
        hex(pkSetWinLock(1, 0, 1, 0).subarray(0, 17)) === "01 14 00 00 00 01 00 00 00 00 00 00 00 01 00 00 01" &&
        hex(pkFactoryReset().subarray(0, 7)) === "01 14 00 00 00 01 01");

  // 7b — strict profile XML/key validation
  let badXmlRejected = 0;
  for (const badXml of [
    '<MagneticProfile><keys><row>2</row><col>2</col><actuation_x10>999</actuation_x10></keys></MagneticProfile>',
    '<MagneticProfile><keys><row>2</row><col>2</col><mode>99</mode><actuation_x10>20</actuation_x10></keys></MagneticProfile>',
    '<MagneticProfile><keys><row></row><col>2</col><actuation_x10>20</actuation_x10></keys></MagneticProfile>',
    '<MagneticProfile><keys><row>2</row><col>2</col><rapid_trigger>true</rapid_trigger><qt_press_x10>abc</qt_press_x10></keys></MagneticProfile>',
  ]) {
    try { parseProfileXml(badXml); } catch { badXmlRejected++; }
  }
  check("parseProfileXml rejects OOB travel, invalid mode, blank row, non-int QT", badXmlRejected === 4, "rejected=" + badXmlRejected);

  // 8 — interference detection (runs before factory reset so (3,3) is still 0.5mm from batch write)
  const simDev = window.__sim;
  const origSend = simDev.sendReport.bind(simDev);
  let strayed = false;
  let nConst = 0;
  simDev.sendReport = async (id, data) => {
    const isSel = (id === 1 && data[4] === 0x18 && data[5] === 0x05);
    if (isSel && data[6] === 3 && data[7] === 3 && !strayed) {
      strayed = true;
      simDev._emit(pkt(0x21, [[5, 4], [6, 5], [7, 0], [8, 0x25], [9, 0x25]]));
    }
    if (isSel && data[6] === 3 && data[7] === 5) {
      simDev._emit(pkt(0x21, [[5, 4], [6, 5], [7, 0], [8, 0x30 + (++nConst)], [9, 0x30 + nConst]]));
    }
    return origSend(id, data);
  };
  const rInter = await transports.sim.readCells([{ row: 3, col: 3 }, { row: 3, col: 5 }]);
  simDev.sendReport = origSend;
  check("single stray answer recovered via 3rd read",
        rInter.keys[0].t === 5 && rInter.keys[0].suspect === true,
        JSON.stringify(rInter.keys[0]));
  check("constant interference fails loudly as unstable",
        !!rInter.keys[1].error && /unstable/.test(rInter.keys[1].error),
        JSON.stringify(rInter.keys[1]));

  // 8b — live lighting, custom RGB, sleep, win-lock & factory reset round-trips in sim mode
  lightState.mode = "Static"; lightState.bright = 4; lightState.speed = 2; lightState.color = "#00ff88"; lightState.rainbow = true;
  syncLightingInputs();
  $("lightApplyBtn").click();
  await until(() => !state.busy, 10000);
  check("sim lighting apply pushes 0x07/0x08 and verifies (static forces colorful=0)",
        $("lightStatusPill").textContent === "Live hardware · verified" &&
        window.__sim.kbLight.mode === 0 && window.__sim.kbLight.brightness === 4 && window.__sim.kbLight.colorful === 0);

  lightState.mode = "Custom"; lightState.bright = 3; lightState.custom = { "2,2": "#445566" };
  syncLightingInputs();
  $("lightApplyBtn").click();
  await until(() => !state.busy, 10000);
  check("sim custom RGB writes 8 pages and switches KB light to mode 17",
        window.__sim.customPages.size === 8 && window.__sim.kbLight.mode === 17 &&
        $("lightStatusPill").textContent === "Live hardware · applied");

  $("winLockToggle").checked = true;
  $("winLockToggle").onchange();
  await until(() => !state.busy, 10000);
  const wlOn = window.__sim.winLock.win === 1;
  $("winLockToggle").checked = false;
  $("winLockToggle").onchange();
  await until(() => !state.busy, 10000);
  check("sim winLockToggle updates device live", wlOn && window.__sim.winLock.win === 0);

  $("kbSleep").value = "300"; $("kbDeepSleep").value = "600";
  $("perfSleepApply").click();
  await until(() => !state.busy, 10000);
  check("sim perfSleepApply updates and syncs lightSleep",
        window.__sim.lightSleepSec === 300 && window.__sim.deepSleepSec === 600 && $("lightSleep").value === "300");

  $("perfFactoryResetBtn").click();
  await until(() => !state.busy, 10000);
  check("sim factory reset executes 0x14 01 01 and restores defaults",
        window.__sim.factoryResets === 1 && window.__sim.lightSleepSec === 60 && window.__sim.cells.get("2,2").t === 20);

  // 9 — disconnect
  $("disconnect").click();
  await until(() => !state.busy, 5000);
  check("disconnect clears session and disables hardware utility controls + resets lightStatusPill",
        !state.connected && !state.sessionReady &&
        $("lightReadBtn").disabled && $("perfSleepApply").disabled && $("perfSleepRead").disabled &&
        $("perfFactoryResetBtn").disabled && $("winLockToggle").disabled &&
        $("lightStatusPill").textContent === "Live preview · local preset",
        $("lightStatusPill").textContent);

  // 10 — universal SOCD (Null Movement) UI, validation & AHK v2 export
  seniorKeys.length = 0;
  addSocdPairs([["A", "D", "last"], ["W", "S", "last"]]);
  const socdDupErr = validateSocdPairsClient([...getSocdPairs(), { a: "A", b: "Q", mode: "last", enabled: true }]);
  const socdSelfErr = validateSocdPairsClient([{ a: "W", b: "W", mode: "last", enabled: true }]);
  const ahkOut = buildAhkV2Fallback(getSocdPairs());
  await applySocdLive(true);
  const socdWasOn = socdLiveEnabled && /ACTIVE · 2 pairs/.test($("socdStatusPill").textContent);
  await applySocdLive(false);
  check("universal SOCD validates duplicates, exports AHK v2 scancodes, and toggles live",
        getSocdPairs().length === 2 &&
        socdDupErr && /already used/.test(socdDupErr) &&
        socdSelfErr && /same key/.test(socdSelfErr) &&
        ahkOut.includes("#Requires AutoHotkey v2") &&
        ahkOut.includes("SC01E") && ahkOut.includes("SC020") &&
        ahkOut.includes("SC011") && ahkOut.includes("SC01F") &&
        ahkOut.includes("^!Pause::ExitApp") &&
        socdWasOn && !socdLiveEnabled && $("socdStatusPill").textContent === "OFF");

  // 11 — v1.1.0 Hz testers (KB, Mouse, Gamepad) & closeBehavior setting
  mouseHz.reset();
  mouseHz.active = true;
  [10, 11, 12, 13, 14].forEach(ts => mouseHz.pushTs(ts));
  mouseHz.active = false;
  check("v1.1.0 Hz testers compute accurate 1000 Hz and exist in all 3 device menus",
        $("kbHzToggle") && $("mouseHzToggle") && $("gpHzToggle") && $("optCloseBehavior") &&
        $("mouseHzCur").textContent === "1000 Hz" && $("mouseHzCount").textContent === "4");

  return { lines, failures };
})()
`;

const result = await vm.runInThisContext(harness, { filename: "harness.js" });
for (const line of result.lines) console.log(line);
if (result.failures.length) {
  console.error(`\n${result.failures.length} check(s) FAILED`);
  process.exit(1);
}
console.log(`\nall ${result.lines.length} checks passed`);
