// Offline DOM checks for the Gamepad section (hardwaretester-style tester)
// in crates/eyooso-web/static/index.html.
//
// Boots the real <script> against the real markup in linkedom with ?sim=1 and a
// synthetic navigator.getGamepads() feed, then verifies slot strip, device name
// parsing, raw button/axis readouts, stick plots, circularity trace + error,
// deadzone/curve shaping, controller map fills, vibration controls, multi-pad
// fallback, slot switching and disconnect cleanup.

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

// Synthetic Gamepad API feed
const makeButtons = (values = {}) => {
  const arr = Array.from({ length: 17 }, () => ({ pressed: false, touched: false, value: 0 }));
  for (const [i, v] of Object.entries(values)) {
    const n = Number(i);
    arr[n] = { pressed: v >= 0.5 || v === true, touched: true, value: typeof v === "boolean" ? (v ? 1 : 0) : v };
  }
  return arr;
};
const makePad = (over = {}) => ({
  id: "Xbox Wireless Controller (STANDARD GAMEPAD Vendor: 045e Product: 0b13)",
  index: 0, connected: true, mapping: "standard", timestamp: 1234.5,
  axes: [0.38, -0.52, -0.24, 0.33, 0.12, 0.91],
  buttons: makeButtons({ 0: 1, 2: 1, 4: 1, 6: 0.42, 7: 0.86, 8: 1, 12: 1, 16: 1 }),
  ...over,
});
const vibCalls = [];
const makeActuator = (pad) => ({
  playEffect: async (type, opts) => { vibCalls.push({ type, opts }); pad.__lastVib = opts; return "complete"; },
  reset: async () => { vibCalls.push({ type: "reset" }); pad.__reset = true; return "complete"; },
});
globalThis.gpFeed = { list: [null, null, null, null] };
globalThis.makeButtons = makeButtons;
globalThis.makePad = makePad;
globalThis.makeActuator = makeActuator;
globalThis.vibCalls = vibCalls;
Object.defineProperty(globalThis.navigator, "getGamepads", { value: () => globalThis.gpFeed.list, configurable: true, writable: true });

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
  const \$ = id => document.getElementById(id);
  const slotsHtml = () => [...document.querySelectorAll("#gpSlots .gp-slot")];

  // 1 — idle boot: four empty slot cards, no stale panels
  check("boot renders 4 empty slot cards",
        slotsHtml().length === 4 && slotsHtml().every(s => s.classList.contains("empty")),
        "slots=" + slotsHtml().length);
  check("idle banner shows waiting state",
        \$("gpName").textContent === "No controller detected" && /Waiting/.test(\$("gpConnPill").textContent) && \$("gpRumbleBtn").disabled,
        \$("gpName").textContent + " | " + \$("gpConnPill").textContent);
  setSection("gamepad");
  check("gamepad section toggles visible", !\$("sec-gamepad").classList.contains("hidden"));
  await new Promise(r => setTimeout(r, 1000));
  check("circularity never reports NaN before any input", \$("lsCircErr").textContent === "Err —" && \$("rsCircErr").textContent === "Err —",
        \$("lsCircErr").textContent + " / " + \$("rsCircErr").textContent);
  check("raw panels hidden while no controller", \$("gpButtons").classList.contains("hidden") && \$("gpRawAxes").classList.contains("hidden"));

  // 2 — connect a standard Xbox pad
  const pad = makePad();
  pad.vibrationActuator = makeActuator(pad);
  gpFeed.list = [pad, null, null, null];
  gpPaintedKey = ""; gpFrame = null; gpPoll();
  check("connected: banner shows friendly name + raw hardware line",
        \$("gpName").textContent === "Xbox Wireless Controller" &&
        /STANDARD GAMEPAD Vendor: 045e Product: 0b13/.test(\$("gpSub").textContent),
        \$("gpName").textContent + " || " + \$("gpSub").textContent);
  check("connected: pill + vendor badge + mapping pill",
        /Connected/.test(\$("gpConnPill").textContent) && \$("gpVendorBadge").textContent === "045e:0b13" && \$("gpMappingPill").textContent === "Standard mapping",
        \$("gpConnPill").textContent + " | " + \$("gpVendorBadge").textContent + " | " + \$("gpMappingPill").textContent);
  check("connected: slot 1 active with live mini telemetry",
        slotsHtml()[0].classList.contains("active") && slotsHtml().slice(1).every(s => s.classList.contains("empty")) &&
        document.querySelectorAll("#gpSlotAx0 span").length === 6 && document.querySelectorAll("#gpSlotBt0 span").length === 17,
        "ax=" + document.querySelectorAll("#gpSlotAx0 span").length + " bt=" + document.querySelectorAll("#gpSlotBt0 span").length);
  check("connected: 17 raw button cells + 6 raw axis rows built",
        document.querySelectorAll("#gpButtons .gp-bbtn").length === 17 && document.querySelectorAll("#gpRawAxes .gp-ax").length === 6);
  check("readouts show raw 5-decimal axes + magnitude",
        \$("lsX").textContent === "0.38000" && \$("lsY").textContent === "-0.52000" && \$("rsX").textContent === "-0.24000" && \$("rsY").textContent === "0.33000" &&
        \$("lsMag").textContent === "0.64" && \$("rsMag").textContent === "0.41",
        [\$("lsX").textContent, \$("lsY").textContent, \$("lsMag").textContent, \$("rsMag").textContent].join(" | "));
  check("raw axis ticks carry negative-zero-free formatted values",
        \$("gpAx1v").textContent === "-0.52000" && \$("gpAx2v").textContent === "-0.24000" && \$("gpAx5v").textContent === "0.91000");
  check("raw button bars: pressed ones active with value-scaled height",
        \$("gpB0").classList.contains("active") && \$("gpB1v").textContent === "0.00" && !\$("gpB1").classList.contains("active") &&
        \$("gpB6v").textContent === "0.42" && \$("gpB6").classList.contains("active") && \$("gpB6bar").style.height === "42%" &&
        \$("gpB7bar").style.height === "86%" && \$("gpB16").classList.contains("active"),
        \$("gpB6bar").style.height + " " + \$("gpB7bar").style.height);
  check("trigger bars mirror B6 / B7 values",
        \$("ltVal").textContent === "0.42" && \$("rtVal").textContent === "0.86" && \$("ltBar").style.width === "42%" && \$("rtBar").style.width === "86%",
        \$("ltVal").textContent + "/" + \$("rtVal").textContent + " bars " + \$("ltBar").style.width + "/" + \$("rtBar").style.width);
  check("stick plots place dot + vector at raw axis position",
        \$("lsDot").getAttribute("cx") === "18.2" && \$("lsDot").getAttribute("cy") === "-25.0" &&
        \$("lsVec").getAttribute("x2") === "18.2" && \$("rsDot").getAttribute("cx") === "-11.5",
        \$("lsDot").getAttribute("cx") + "," + \$("lsDot").getAttribute("cy") + " / " + \$("rsDot").getAttribute("cx"));
  check("controller map fills mirror live buttons and stick magnitudes",
        gpArtFills.b0.style.fillOpacity === "1.00" && gpArtFills.b1.style.fillOpacity === "0.00" &&
        gpArtFills.b6.style.fillOpacity === "0.42" && gpArtFills.b7.style.fillOpacity === "0.86" &&
        gpArtFills.lsl.style.fillOpacity === "0.57" && gpArtFills.rsl.style.fillOpacity === "0.29",
        [gpArtFills.b0.style.fillOpacity, gpArtFills.b6.style.fillOpacity, gpArtFills.lsl.style.fillOpacity, gpArtFills.rsl.style.fillOpacity].join("/"));
  check("device info grid + vibration pill populated",
        \$("gpInfoIndex").textContent === "0" && \$("gpInfoMapping").textContent === "standard" &&
        \$("gpInfoVib").textContent === "Yes" && /1234\\.50/.test(\$("gpInfoStamp").textContent) &&
        \$("gpVibPill").textContent === "Available" && !\$("gpVibTestBtn").disabled && !\$("gpVibLoopBtn").disabled && \$("gpVibStopBtn").disabled);

  // 3 — deadzone & curve shaping applies to processed output only
  check("processed output applies 8% radial deadzone + linear curve",
        \$("lsOut").textContent === "x 0.36 · y -0.50 · |0.61|" && \$("rsOut").textContent === "x -0.21 · y 0.29 · |0.36|" &&
        \$("lsReadout").textContent === "x=0.38  y=-0.52  |0.64|" && \$("lsX").textContent === "0.38000",
        \$("lsOut").textContent + " || " + \$("rsOut").textContent);
  check("deadzone circle radius follows inner deadzone",
        Math.abs(parseFloat(\$("lsDz").getAttribute("r")) - 8 * 0.48) < 0.11 && \$("lsDz").getAttribute("r") === \$("rsDz").getAttribute("r"),
        \$("lsDz").getAttribute("r"));
  const restAxes = pad.axes.slice();
  pad.axes = [0.05, -0.03, 0.03, 0.02, 0, 0]; pad.timestamp += 1; gpPaintedKey = ""; gpFrame = null; gpPoll();
  check("sticks inside the 8% deadzone read zero processed output (raw untouched)",
        \$("lsOut").textContent === "x 0.00 · y 0.00 · |0.00|" && \$("rsOut").textContent === "x 0.00 · y 0.00 · |0.00|" && \$("lsX").textContent === "0.05000",
        \$("lsOut").textContent + " | " + \$("lsX").textContent);
  \$("gpDzIn").value = "20"; \$("gpDzIn").oninput();
  pad.axes = restAxes.slice(); pad.timestamp += 1; gpPaintedKey = ""; gpFrame = null; gpPoll();
  check("raising inner deadzone shrinks processed magnitude and grows the plot ring",
        \$("lsOut").textContent === "x 0.33 · y -0.45 · |0.56|" && \$("rsOut").textContent === "x -0.15 · y 0.21 · |0.26|" && \$("gpDzInVal").textContent === "20%" && Math.abs(parseFloat(\$("lsDz").getAttribute("r")) - 9.6) < 0.06,
        \$("lsOut").textContent + " | " + \$("rsOut").textContent + " | " + \$("lsDz").getAttribute("r"));
  check("deadzone sliders never collapse the curve (inner 20% keeps outer 100%)", gpState.dzIn === 20 && gpState.dzOut === 100);
  \$("gpDzIn").value = "8"; \$("gpDzIn").oninput();
  check("outer deadzone slider clamps above inner deadzone", (() => {
    \$("gpDzIn").value = "40"; \$("gpDzIn").oninput();
    \$("gpDzOut").value = "60"; \$("gpDzOut").oninput();
    const ok = gpState.dzOut === 60;
    \$("gpDzIn").value = "8"; \$("gpDzIn").oninput();
    \$("gpDzOut").value = "100"; \$("gpDzOut").oninput();
    return ok && gpState.dzIn === 8 && gpState.dzOut === 100;
  })());
  \$("gpCurve").value = "aggressive"; \$("gpCurve").onchange();
  gpPaintedKey = ""; gpFrame = null; gpPoll();
  check("aggressive curve boosts processed magnitude",
        \$("lsOut").textContent === "x 0.43 · y -0.59 · |0.73|" && \$("lsX").textContent === "0.38000", \$("lsOut").textContent);
  \$("gpCurve").value = "linear"; \$("gpCurve").onchange();
  check("curve path + deadzone marker redraw on change",
        /^M16\\.0 104\\.0 L/.test(\$("gpCurvePath").getAttribute("d") || "") && !!\$("gpCurveDzMark").getAttribute("x1"));

  // 4 — circularity trace, error and reset
  \$("gpCircBtn").click();
  check("circularity toggle updates button + aria-pressed + hint",
        gpState.circularity === true && \$("gpCircBtn").getAttribute("aria-pressed") === "true" && /Stop circularity/.test(\$("gpCircBtn").textContent) && /Spin both sticks/.test(\$("gpCircHint").textContent));
  pad.axes = [1, 0, 0, 0, 0, 0]; pad.timestamp += 1; gpPaintedKey = ""; gpFrame = null; gpPoll();
  check("a single full-deflection sample yields 0.0% error and one wedge",
        \$("lsCircErr").textContent === "Err 0.0%" && document.querySelectorAll("#lsCirc polygon").length === 1 && document.querySelectorAll("#rsCirc polygon").length === 0,
        \$("lsCircErr").textContent + " polys=" + document.querySelectorAll("#lsCirc polygon").length);
  // 1/16-turn sector centers hit the middle of the 32 polar bins. Axes are rounded to
  // 4 decimals inside the synthetic frame so 31.0001-style jumps never re-order events.
  for (let i = 0; i < 32; i++) {
    const a = (i / 32) * Math.PI * 2 + 0.02;
    pad.axes = [Math.round(Math.cos(a) * 900) / 1000, Math.round(Math.sin(a) * 900) / 1000,
                Math.round(Math.cos(a) * 800) / 1000, Math.round(Math.sin(a) * 800) / 1000, 0, 0];
    pad.timestamp += 1; gpPaintedKey = ""; gpFrame = null; gpPoll();
  }
  check("circularity trace fills all 32 polar bins for both sticks",
        document.querySelectorAll("#lsCirc polygon").length === 32 && document.querySelectorAll("#rsCirc polygon").length === 32,
        "L=" + document.querySelectorAll("#lsCirc polygon").length + " R=" + document.querySelectorAll("#rsCirc polygon").length);
  check("circularity error is RMS shortfall (~10% for 0.9, 20.0% for 0.8)",
        Math.abs(parseFloat(\$("lsCircErr").textContent.replace("Err ", "")) - 10) < 1 && \$("rsCircErr").textContent === "Err 20.0%",
        \$("lsCircErr").textContent + " / " + \$("rsCircErr").textContent);
  check("circularity hides the free-motion trail", \$("lsTrail").style.display === "none" && \$("rsTrail").style.display === "none");
  \$("gpCircBtn").click();
  check("turning circularity off clears trace + error and restores trail",
        gpState.circularity === false && document.querySelectorAll("#lsCirc polygon").length === 0 && \$("lsCircErr").textContent === "Err —" && \$("lsTrail").style.display === "");
  check("peak deflection is tracked across the sweep", /L 1\\.00 · R 0\\.80/.test(\$("gpPeakOut").textContent), \$("gpPeakOut").textContent);
  \$("gpResetDriftBtn").click();
  check("reset peak restores zero peaks", \$("gpPeakOut").textContent === "Peak deflection: L 0.00 · R 0.00");

  // 5 — vibration: test pulse, continuous toggle, stop, missing actuator
  \$("gpVibStrong").value = "100"; \$("gpVibStrong").oninput();
  \$("gpVibWeak").value = "70"; \$("gpVibWeak").oninput();
  check("rumble sliders persist into gpState", gpState.vibStrong === 100 && gpState.vibWeak === 70);
  vibCalls.length = 0;
  \$("gpVibTestBtn").click();
  check("Play test sends one dual-rumble pulse at configured strength + duration",
        vibCalls.length === 1 && vibCalls[0].type === "dual-rumble" &&
        vibCalls[0].opts.duration === 1000 && vibCalls[0].opts.strongMagnitude === 1 && vibCalls[0].opts.weakMagnitude === 0.7,
        JSON.stringify(vibCalls[0]));
  check("test mode marks button active and enables Stop", \$("gpVibTestBtn").classList.contains("active") && !\$("gpVibStopBtn").disabled);
  \$("gpVibStopBtn").click();
  check("Stop resets actuator and clears test state",
        pad.__reset === true && gpVib.mode === "idle" && !\$("gpVibTestBtn").classList.contains("active") && \$("gpVibStopBtn").disabled && \$("gpVibLoopBtn").getAttribute("aria-pressed") === "false",
        "mode=" + gpVib.mode + " pressed=" + \$("gpVibLoopBtn").getAttribute("aria-pressed"));
  vibCalls.length = 0;
  \$("gpVibTestBtn").click();
  \$("gpVibLoopBtn").click();
  check("Continuous clicked during a test pulse switches straight into continuous mode",
        gpVib.mode === "continuous" && vibCalls.filter(c => c.type === "dual-rumble").length === 2 && \$("gpVibTestBtn").classList.contains("active") === false && \$("gpVibLoopBtn").getAttribute("aria-pressed") === "true",
        "mode=" + gpVib.mode + " calls=" + vibCalls.filter(c => c.type === "dual-rumble").length);
  \$("gpVibLoopBtn").click();
  check("Continuous click again stops continuous mode", gpVib.mode === "idle" && \$("gpVibLoopBtn").getAttribute("aria-pressed") === "false");
  vibCalls.length = 0;
  \$("gpVibLoopBtn").click();
  check("Continuous starts a 1 s pulse and flips state on",
        gpVib.mode === "continuous" && vibCalls.length === 1 && vibCalls[0].opts.duration === 1000 && \$("gpVibLoopBtn").getAttribute("aria-pressed") === "true" && /on/.test(\$("gpVibLoopBtn").textContent));
  \$("gpVibLoopBtn").click();
  await new Promise(r => setTimeout(r, 1000));
  check("second Continuous click stops the interval (no extra pulses, actuator reset)",
        gpVib.mode === "idle" && vibCalls.filter(c => c.type === "dual-rumble").length === 1 && pad.__reset === true && \$("gpVibLoopBtn").getAttribute("aria-pressed") === "false",
        "pulses=" + vibCalls.filter(c => c.type === "dual-rumble").length);
  \$("gpVibLoopBtn").click();
  setSection("keyboard");
  check("leaving the gamepad section stops vibration", gpVib.mode === "idle" && \$("gpVibLoopBtn").getAttribute("aria-pressed") === "false");
  setSection("gamepad");
  // missing actuator
  pad.vibrationActuator = undefined; gpPaintedKey = ""; gpFrame = null; gpPoll();
  check("controller without vibrationActuator disables all vibration controls and explains it",
        \$("gpRumbleBtn").disabled && \$("gpVibTestBtn").disabled && \$("gpVibLoopBtn").disabled && \$("gpVibStopBtn").disabled && \$("gpVibPill").textContent === "Unavailable",
        \$("gpVibPill").textContent);
  pad.vibrationActuator = makeActuator(pad); gpPaintedKey = ""; gpFrame = null; gpPoll();

  // 6 — multi-pad: second controller, slot switching, disconnect fallback
  const pad2 = makePad({ index: 1, id: "Wireless Controller (STANDARD GAMEPAD Vendor: 054c Product: 0ce6)", axes: [0, 0, 0, 0], buttons: makeButtons({ 0: 1, 6: 0.1, 7: 0.2 }), timestamp: 99 });
  pad2.vibrationActuator = makeActuator(pad2);
  gpFeed.list = [pad, pad2, null, null];
  gpPaintedKey = ""; gpFrame = null; gpPoll();
  check("second pad appears in slot strip without losing active selection",
        slotsHtml().filter(s => !s.classList.contains("empty")).length === 2 && slotsHtml()[0].classList.contains("active") && gpActiveIndex === 0);
  check("inactive slot shows live button/axis ticks",
        document.querySelectorAll("#gpSlotAx1 span").length === 4 && document.querySelectorAll("#gpSlotBt1 span").length === 17 &&
        document.querySelectorAll("#gpSlotAx1 span")[0].style.opacity === "0.20" &&
        document.querySelectorAll("#gpSlotBt1 span")[0].style.opacity === "1.00" &&
        document.querySelectorAll("#gpSlotBt1 span")[1].style.opacity === "0.20" &&
        document.querySelectorAll("#gpSlotBt1 span")[6].style.opacity === "0.28" &&
        document.querySelectorAll("#gpSlotBt1 span")[7].style.opacity === "0.36",
        [document.querySelectorAll("#gpSlotAx1 span").length, document.querySelectorAll("#gpSlotBt1 span").length,
         document.querySelectorAll("#gpSlotAx1 span")[0].style.opacity,
         document.querySelectorAll("#gpSlotBt1 span")[0].style.opacity,
         document.querySelectorAll("#gpSlotBt1 span")[1].style.opacity,
         document.querySelectorAll("#gpSlotBt1 span")[6].style.opacity,
         document.querySelectorAll("#gpSlotBt1 span")[7].style.opacity].join("/"));
  slotsHtml()[1].click();
  check("clicking slot 2 switches the active controller to the PlayStation pad",
        gpActiveIndex === 1 && \$("gpName").textContent === "Wireless Controller" && \$("gpVendorBadge").textContent === "054c:0ce6" &&
        gpArtDpad.getAttribute("transform") === "translate(-54 -72)" && gpArtLStick.getAttribute("transform").startsWith("translate(54.0 72.0)") &&
        \$("gpArtLsRing").getAttribute("cx") === "162" && \$("gpArtLsRing").getAttribute("cy") === "230",
        \$("gpName").textContent + " dpad=" + gpArtDpad.getAttribute("transform") + " ls=" + gpArtLStick.getAttribute("transform"));
  check("PlayStation pad readouts + 3D stick vector follow the new pad",
        \$("lsX").textContent === "0.00000" && \$("rsX").textContent === "0.00000" && \$("lsOut").textContent === "x 0.00 · y 0.00 · |0.00|");
  pad.axes = restAxes.slice(); pad.timestamp += 1;
  slotsHtml()[0].click();
  check("switching back restores Xbox layout + raw values",
        gpActiveIndex === 0 && gpArtDpad.getAttribute("transform") === "translate(0 0)" && \$("lsX").textContent === "0.38000" && \$("gpVendorBadge").textContent === "045e:0b13" &&
        \$("gpArtLsRing").getAttribute("cx") === "108",
        \$("lsX").textContent + " dpad=" + gpArtDpad.getAttribute("transform") + " ring=" + \$("gpArtLsRing").getAttribute("cx"));
  gpFeed.list = [null, pad2, null, null];
  gpPaintedKey = ""; gpFrame = null; gpPoll();
  check("active pad disconnect falls back to remaining pad instead of showing idle",
        gpActiveIndex === 1 && \$("gpName").textContent === "Wireless Controller" && /Connected/.test(\$("gpConnPill").textContent) && gpSlotCount >= 4,
        "idx=" + gpActiveIndex + " name=" + \$("gpName").textContent);
  check("slot 1 turns into an empty card after disconnect", slotsHtml()[0].classList.contains("empty") && !slotsHtml()[0].classList.contains("active"));

  // 7 — non-standard mapping + stale UI cleanup on full disconnect
  const rawPad = makePad({ index: 0, id: "Twin USB Joystick", mapping: "", axes: [0.5, -0.5, 0.25, -0.25, 1, -1, 0, 0], buttons: makeButtons({ 1: 1, 3: 0.5 }) });
  gpFeed.list = [rawPad, null, null, null];
  gpPaintedKey = ""; gpFrame = null; gpPoll();
  check("non-standard mapping pad still renders raw buttons + all 8 axes",
        \$("gpMappingPill").textContent === "Non-standard" && document.querySelectorAll("#gpRawAxes .gp-ax").length === 8 &&
        document.querySelectorAll("#gpButtons .gp-bbtn").length === 17 && \$("gpName").textContent === "Twin USB Joystick",
        \$("gpMappingPill").textContent + " axes=" + document.querySelectorAll("#gpRawAxes .gp-ax").length);
  check("unparsed vendor id hides the badge", \$("gpVendorBadge").classList.contains("hidden"));
  gpFeed.list = [null, null, null, null];
  gpPaintedKey = ""; gpFrame = null; gpPoll();
  check("full disconnect resets banner, pill, plots, buttons, panels and nav dot",
        \$("gpName").textContent === "No controller detected" && /Waiting/.test(\$("gpConnPill").textContent) &&
        \$("lsX").textContent === "0.00000" && \$("lsDot").getAttribute("cx") === "0" && \$("gpPeakOut").textContent === "Peak deflection: L 0.00 · R 0.00" &&
        \$("gpButtons").classList.contains("hidden") && \$("gpRawAxes").classList.contains("hidden") &&
        !\$("navGpDot").classList.contains("on") && \$("navGpDot").classList.contains("tail") &&
        \$("gpRumbleBtn").disabled && slotsHtml().every(s => s.classList.contains("empty")),
        \$("gpConnPill").textContent + " | dot=" + \$("lsDot").getAttribute("cx") + " | nav=" + \$("navGpDot").className);

  // 8 — snapshot copy falls back to the packet log when Clipboard API is unavailable
  gpFeed.list = [pad, null, null, null];
  gpPaintedKey = ""; gpFrame = null; gpPoll();
  let clip = "";
  Object.defineProperty(navigator, "clipboard", { value: { writeText: async t => { clip = t; } }, configurable: true });
  await gpCopySnapshot();
  const snap = JSON.parse(clip);
  check("raw snapshot copies id, axes and 17 button objects as JSON",
        snap.id === pad.id && snap.mapping === "standard" && snap.axes.length === 6 && snap.buttons.length === 17 && snap.buttons[6].value === 0.42 && snap.buttons[0].pressed === true,
        clip.slice(0, 90));
  check("snapshot option extras stay explicit (mapping/vibration/timestamp)",
        snap.vibrationActuator === true && typeof snap.timestamp === "number" && "hand" in snap && "pose" in snap);

  return { lines, failures };
})()
`;

const result = await vm.runInThisContext(harness, { filename: "gamepad-harness.js" });
for (const line of result.lines) console.log(line);
if (result.failures.length) {
  console.error(`\n${result.failures.length} gamepad check(s) FAILED`);
  process.exit(1);
}
console.log(`\nall ${result.lines.length} gamepad checks passed`);
