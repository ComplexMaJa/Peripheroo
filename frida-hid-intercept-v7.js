// Frida script V7: Capture all non-LED-stream WriteFile calls
// Filters out 0x0F (LED stream ~35/s) and 0x01 (keepalive) to avoid flooding
// the message buffer. Captures 0x21 (magnetic), 0x17 (light-sync), 0x03 (scan),
// and any other command bytes.

send({ status: "V7 starting - filtered capture" });

try {
    const writeFileAddr = Module.getGlobalExportByName('WriteFile');
    send({ info: "WriteFile at " + writeFileAddr });

    var writeCount = 0;
    var captureCount = 0;

    Interceptor.attach(writeFileAddr, {
        onEnter: function(args) {
            const size = args[2].toInt32();
            if (size !== 64) return;

            writeCount++;
            const bufPtr = args[1];
            
            // Read first 2 bytes to check command type
            var cmdByte;
            try {
                cmdByte = bufPtr.add(1).readU8();
            } catch (e) { return; }

            // Skip LED stream (0x0F) and keepalive (0x01) — too noisy
            if (cmdByte === 0x0F || cmdByte === 0x01) return;

            captureCount++;

            // Read full 64-byte buffer using readU8 (works in sandbox)
            var hex = "";
            try {
                for (var i = 0; i < 64; i++) {
                    var b = bufPtr.add(i).readU8();
                    hex += ("0" + b.toString(16)).slice(-2);
                }
            } catch (e) {
                hex = "unreadable: " + e.message;
            }

            send({
                type: "write",
                count: writeCount,
                captureCount: captureCount,
                cmd: cmdByte,
                hex: hex
            });
        }
    });

    send({ status: "WriteFile hooked - filtering out 0x0F and 0x01" });
} catch (e) {
    send({ error: "Setup failed: " + e.message });
}
