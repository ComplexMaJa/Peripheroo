// Frida script V6: Try multiple methods to read buffer contents
// The sandbox blocks Memory.readByteArray, but NativePointer methods might work

send({ status: "V6 starting..." });

try {
    const writeFileAddr = Module.getGlobalExportByName('WriteFile');
    send({ info: "WriteFile at " + writeFileAddr });

    var writeCount = 0;

    Interceptor.attach(writeFileAddr, {
        onEnter: function(args) {
            const size = args[2].toInt32();
            if (size !== 64) return;

            writeCount++;
            const bufPtr = args[1];
            
            // Try method 1: NativePointer.readByteArray
            var hex = "";
            try {
                var arr = bufPtr.readByteArray(64);
                if (arr) {
                    var u8 = new Uint8Array(arr);
                    for (var i = 0; i < u8.length; i++) {
                        hex += ("0" + u8[i].toString(16)).slice(-2);
                    }
                }
            } catch (e1) {
                // Try method 2: read individual bytes
                try {
                    for (var i = 0; i < 64; i++) {
                        var b = bufPtr.add(i).readU8();
                        hex += ("0" + b.toString(16)).slice(-2);
                    }
                } catch (e2) {
                    // Try method 3: hexdump
                    try {
                        hex = hexdump(bufPtr, { length: 64 });
                    } catch (e3) {
                        hex = "unreadable: " + e3.message;
                    }
                }
            }

            // Check if it's a 0x21 command
            var isMagnetic = false;
            try {
                var firstByte = bufPtr.readU8();
                var secondByte = bufPtr.add(1).readU8();
                isMagnetic = (firstByte === 0x01 && secondByte === 0x21);
            } catch (e) {}

            if (isMagnetic || hex !== "unreadable") {
                send({
                    type: "write",
                    count: writeCount,
                    hex: hex,
                    isMagnetic: isMagnetic
                });
            }
        }
    });

    send({ status: "WriteFile hooked with multi-method reader" });
} catch (e) {
    send({ error: "Setup failed: " + e.message });
}
