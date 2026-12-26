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

  // 2 — connect auto-initializes AND auto-reads all 61 keys
  $("connect").click();
  check("connect + init + auto-read-all completes",
        await until(() => state.connected && state.sessionReady && !state.busy && Object.keys(state.values).length === 61, 30000),
        "read " + Object.keys(state.values).length);
  check("device identity badge populated",
        /7153_AUSXHERGB/.test($("devBadge").textContent) && /4\.0mm/.test($("devBadge").textContent),
        $("devBadge").textContent);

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

  // 7 — WebHID report-id & normalization
  const raw63 = pkSelectRC(3, 2).subarray(1);
  check("stripped 63B report with reportId 0x01 prepends 0x01",
        hex(normalizeReport(raw63, 0x01)) === hex(pkSelectRC(3, 2)));
  const rawId = new Uint8Array(63); rawId[0] = 0x0d; rawId[4] = 4;
  check("non-0x21 report (0x0d) with reportId 0x01 also normalizes",
        normalizeReport(rawId, 0x01)[0] === 0x01 && normalizeReport(rawId, 0x01)[1] === 0x0d);
  check("reportId 0x00 raw 64B stays untouched",
        hex(normalizeReport(pkSelectRC(2, 2), 0x00)) === hex(pkSelectRC(2, 2)));

  // 8 — interference detection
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

  // 9 — disconnect
  $("disconnect").click();
  await until(() => !state.busy, 5000);
  check("disconnect clears session", !state.connected && !state.sessionReady);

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
