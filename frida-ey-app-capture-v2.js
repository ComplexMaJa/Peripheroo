// Capture E-YOOSO.exe HID traffic for the keys 57-61 write investigation.
// Differences vs frida-ey-app-capture.js:
//   * logs WriteFile of EVERY size (v1 only logged 64-byte writes, which
//     would hide any longer report used to address keys 57-61)
//   * each message carries ms-since-load to correlate with UI clicks
// Logs:
//   W#<n> t=<ms> n=<len> <hex>  - WriteFile output reports (0x0F LED skipped)
//   R#<n> t=<ms> n=<len> <hex>  - ReadFile completions
//   F#<n> t=<ms> n=<len> <hex>  - HidD_SetFeature calls (if any)
// Bytes are read one-by-one with NativePointer.readU8() (sandbox constraint).
send("ey-app-capture-v2 loaded");
var t0 = Date.now();
var nw = 0, nr = 0, nf = 0, supW = 0, supR = 0;

function hexish(ptr, len) {
    var hex = "";
    try {
        for (var i = 0; i < len; i++) hex += ("0" + ptr.add(i).readU8().toString(16)).slice(-2);
    } catch (e) {
        hex = "ERR";
    }
    return hex;
}

function ts() {
    return "t=" + (Date.now() - t0);
}

try {
    var writeFile = Module.getGlobalExportByName('WriteFile');
    Interceptor.attach(writeFile, {
        onEnter: function (args) {
            var size = args[2].toInt32();
            if (size <= 0 || size > 512) return;
            var p = args[1];
            var cmd = -1;
            try { cmd = p.add(1).readU8(); } catch (e) {}
            if (cmd === 0x0F) return; // LED stream, ~35/s
            if (cmd === 0x01 || cmd === 0x17) { supW++; return; } // keepalives (~1/s, ~1/3s)
            nw++;
            send("W#" + nw + " " + ts() + " n=" + size + " +" + supW + "sup " + hexish(p, size));
            supW = 0;
        }
    });
    send("WriteFile hooked");
} catch (e) {
    send("ERR WriteFile: " + e.message);
}

try {
    var readFile = Module.getGlobalExportByName('ReadFile');
    Interceptor.attach(readFile, {
        onEnter: function (args) {
            this.buf = args[1];
            this.nreadPtr = args[3];
        },
        onLeave: function (retval) {
            if (retval.toInt32() === 0) return;
            var got = 0;
            try { got = this.nreadPtr.readU32(); } catch (e) { return; }
            if (got <= 0 || got > 512) return;
            if (got === 8) return; // boot keyboard reports
            var hex = hexish(this.buf, got);
            var rcmd = -1;
            try { rcmd = this.buf.add(1).readU8(); } catch (e) {}
            if (rcmd === 0x01) { supR++; return; } // ~1s heartbeat answers
            nr++;
            send("R#" + nr + " " + ts() + " n=" + got + " +" + supR + "sup " + hex);
            supR = 0;
        }
    });
    send("ReadFile hooked");
} catch (e) {
    send("ERR ReadFile: " + e.message);
}

try {
    var setFeature = Module.getGlobalExportByName('HidD_SetFeature');
    Interceptor.attach(setFeature, {
        onEnter: function (args) {
            var len = args[2].toInt32();
            if (len <= 0 || len > 512) return;
            nf++;
            send("F#" + nf + " " + ts() + " n=" + len + " " + hexish(args[1], len));
        }
    });
    send("HidD_SetFeature hooked");
} catch (e) {
    send("ERR SetFeature: " + e.message);
}
