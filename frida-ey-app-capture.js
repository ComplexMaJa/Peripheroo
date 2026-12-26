// Capture E-YOOSO.exe HID traffic for the write-targeting investigation.
// Logs:
//   W#<n> <hex>  - 64-byte WriteFile output reports (LED stream 0x0F skipped)
//   R#<n> <hex>  - ReadFile completions (device answers as the app consumes them)
//   F#<n> <hex>  - HidD_SetFeature calls (if any)
// Bytes are read one-by-one with NativePointer.readU8() (sandbox constraint).
send("ey-app-capture loaded");

var nw = 0, nr = 0, nf = 0;

function hexish(ptr, len) {
    var hex = "";
    try {
        for (var i = 0; i < len; i++) hex += ("0" + ptr.add(i).readU8().toString(16)).slice(-2);
    } catch (e) {
        hex = "ERR";
    }
    return hex;
}

try {
    var writeFile = Module.getGlobalExportByName('WriteFile');
    Interceptor.attach(writeFile, {
        onEnter: function (args) {
            var size = args[2].toInt32();
            if (size !== 64) return;
            var p = args[1];
            var cmd;
            try { cmd = p.add(1).readU8(); } catch (e) { return; }
            if (cmd === 0x0F) return; // LED stream, ~35/s
            nw++;
            send("W#" + nw + " " + hexish(p, 64));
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
            if (got <= 0 || got > 128) return;
            nr++;
            send("R#" + nr + " " + hexish(this.buf, got));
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
            if (len <= 0 || len > 128) return;
            nf++;
            send("F#" + nf + " " + hexish(args[1], len));
        }
    });
    send("HidD_SetFeature hooked");
} catch (e) {
    send("ERR SetFeature: " + e.message);
}
