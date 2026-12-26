// Frida verification for the eyooso-web driver: hook kernel32!WriteFile in the
// Rust server process and capture every 64-byte output report except the noisy
// 0x0F LED stream. Sends one string per packet (sandbox: send() takes a string,
// buffer bytes are read with NativePointer.readU8()).
//
// Expected capture for one set-cell operation (row r, col c, mode m, trig t, rel rel, qtP, qtR):
//   0121...1802<22B>   opener      (byte 6 = 0x02, pkt[7+c] |= 1<<r)
//   0121...1805<r><c>  select cell (row at byte 7, col at byte 8)
//   0121...18<m><22B>  write       (byte 6 = mode 0x00/0x01/0x0c/0x0d,
//                                   pkt[7+c] |= 1<<r, bytes 29..32 = t, rel, qtP, qtR)
//   0117...050101      commit (0x17 light sync)
send("eyooso verify script loaded");

try {
    var writeFile = Module.getGlobalExportByName('WriteFile');
    send("WriteFile @" + writeFile);

    var n = 0;

    Interceptor.attach(writeFile, {
        onEnter: function (args) {
            var size = args[2].toInt32();
            if (size !== 64) return;
            var p = args[1];
            var cmd;
            try { cmd = p.add(1).readU8(); } catch (e) { return; }
            if (cmd === 0x0F || cmd === 0x01) return; // LED stream / start packet
            n++;
            var hex = "";
            for (var i = 0; i < 64; i++) {
                hex += ("0" + p.add(i).readU8().toString(16)).slice(-2);
            }
            send("W#" + n + " " + hex);
        }
    });

    send("hooked");
} catch (e) {
    send("ERR " + e.message);
}
