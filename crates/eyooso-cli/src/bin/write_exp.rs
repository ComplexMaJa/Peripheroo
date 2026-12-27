//! One-shot legacy row-1 write-shape experiments against the magnetic keyboard.
//! Superseded by the verified 6x22 matrix model in `eyooso-protocol`.
//!
//! 2026-10-17 update: the real write model is now known (see AGENTS.md and
//! the lib.rs header): opener (`18 02`) and write (`18 00`) packets carry a
//! key-set bitmap — byte `key + 7` = 0x02 marks `key` as a target, trigger
//! at byte 29, reset at byte 30. The historical "marker@12/@14" bytes were
//! key-5 and key-7 bits of that bitmap.
//!
//! Scenarios 1..90 keep their old (now fully explained) shapes for
//! reference; `magnetic_open(7)` / `magnetic_write(t, r, 7)` reproduce them
//! byte-for-byte, and `open57`/`write57` reproduce the {5,7} shapes.
//! Scenarios 80+ use the corrected app-faithful flow:
//!   80: opener(key) + select + consume + write(key)   (per-key edit)
//!   81: bare write(key), no opener/select             (minimal packet)
//!   82: set {key, key+1} — both keys must change      (set semantics)
//!   83: restore batch (hardcoded: 5->1.0, 7->2.0, 3->2.0, 12->2.0, 20->2.0, 21->2.0)
//!
//! Usage: write_exp <MI_02-path> <scenario> <key> <trigger_mm> <reset_mm> [all]

use eyooso_hid::OpenDevice;
use eyooso_protocol::session::{self, Trace};
use eyooso_protocol::{magnetic_open, magnetic_select, magnetic_write};
use std::thread::sleep;
use std::time::Duration;

/// Legacy opener shape with bits for keys 5 and 7 (old "byte12=02" opener).
fn open57() -> [u8; 64] {
    session::pkt(0x21, &[(5, 0x18), (6, 0x02), (12, 0x02), (14, 0x02)])
}

/// Legacy write shape with bits for keys 5 and 7 (old "retarget" write).
fn write57(t: u8, r: u8) -> [u8; 64] {
    session::pkt(0x21, &[(5, 0x18), (6, 0x00), (12, 0x02), (14, 0x02), (29, t), (30, r)])
}

fn hexs(p: &[u8]) -> String {
    p.iter().map(|b| format!("{b:02x}")).collect()
}

fn send(dev: &OpenDevice, p: &[u8; 64]) -> anyhow::Result<()> {
    dev.write_output_report(p)?;
    println!("  tx {}", hexs(&p[..16]));
    Ok(())
}

fn stream(dev: &OpenDevice, n: usize) -> anyhow::Result<()> {
    for i in 0..n {
        send(dev, &session::led_stream((i % 8) as u8))?;
        sleep(Duration::from_millis(30));
    }
    Ok(())
}

/// Read up to `n` pending answers (no select) so a pending long answer is
/// consumed like E-YOOSO's app does when it displays the live value.
fn consume(dev: &OpenDevice, n: usize) -> anyhow::Result<usize> {
    let mut buf = [0u8; 64];
    let mut got = 0;
    for _ in 0..n {
        match dev.read_timeout(&mut buf, 150) {
            Ok(0) | Err(_) => break,
            Ok(m) => {
                got += 1;
                println!("  rx {}", hexs(&buf[..m.min(buf.len())]));
            }
        }
    }
    Ok(got)
}

fn commit(dev: &OpenDevice) -> anyhow::Result<()> {
    sleep(Duration::from_millis(300));
    send(dev, &session::pkt(0x17, &[(5, 0x01), (6, 0x01)]))?;
    sleep(Duration::from_millis(300));
    Ok(())
}

fn probe(dev: &OpenDevice, keys: &[u8]) {
    let mut tr = Trace::default();
    println!("--- read-back ---");
    for k in keys {
        match session::read_key(dev, *k, &mut tr) {
            Ok((t, r)) => println!("key {k:2}: {:.1}/{:.1} mm", t as f32 / 10.0, r as f32 / 10.0),
            Err(e) => println!("key {k:2}: ERR {e:#}"),
        }
    }
    for k in keys {
        select_probe(dev, 0x01, *k);
    }
}

/// READ-ONLY: one `18 05 <mode> <arg>` select, then print whatever answers.
/// Answers are `01 21 00 00 00 04 05 <b7> <t> <r> [01 01]`; byte 7 is the
/// answer family (0x00 = live key, 0x0c = staged/extended echo).
fn select_probe(dev: &OpenDevice, mode: u8, arg: u8) {
    let p = session::pkt(0x21, &[(5, 0x18), (6, 0x05), (7, mode), (8, arg)]);
    if dev.write_output_report(&p).is_err() {
        println!("  mode {mode:02x} arg {arg:02x}: tx failed");
        return;
    }
    let mut buf = [0u8; 64];
    for _ in 0..4 {
        match dev.read_timeout(&mut buf, 120) {
            Ok(0) | Err(_) => break,
            Ok(m) => {
                if m >= 12 && buf[1] == 0x21 && buf[5] == 0x04 {
                    println!(
                        "  mode {mode:02x} arg {arg:02x} -> fam={:02x} {:.1}/{:.1} b10={:02x} b11={:02x}",
                        buf[7],
                        buf[8] as f32 / 10.0,
                        buf[9] as f32 / 10.0,
                        buf[10],
                        buf[11]
                    );
                } else {
                    println!("  mode {mode:02x} arg {arg:02x} -> rx {}", hexs(&buf[..m.min(buf.len())]));
                }
            }
        }
    }
}

/// E-YOOSO's exact startup: the extra `21/18-04`, `18-0a`, `18-09` packets
/// (onboard download queries) that our startup suite skips.
fn eylike_init(dev: &OpenDevice) -> anyhow::Result<()> {
    let mut evil = [0u8; 64];
    evil[0] = 0x01;
    evil[1] = 0x21;
    evil[5] = 0x18;
    let packets: Vec<[u8; 64]> = vec![
        session::pkt(0x0D, &[]),
        session::pkt(0x15, &[]),
        session::pkt(0x07, &[(2, 0x01)]),
        session::pkt(0x08, &[(2, 0x01)]),
        session::pkt(0x0A, &[]),
        {
            let mut p = evil;
            p[6] = 0x04;
            p
        },
        {
            let mut p = evil;
            p[6] = 0x0A;
            p
        },
        {
            let mut p = evil;
            p[6] = 0x09;
            p
        },
        session::pkt(0x02, &[]),
        session::pkt(0x0E, &[]),
        session::pkt(0x14, &[(2, 0x02), (4, 0x01)]),
        session::pkt(0x17, &[(5, 0x01), (6, 0x01)]),
        session::pkt(0x01, &[(5, 0x01)]),
    ];
    let mut buf = [0u8; 64];
    for p in &packets {
        dev.write_output_report(p)?;
        println!("  tx {}", hexs(&p[..8]));
        sleep(Duration::from_millis(120));
        for _ in 0..4 {
            match dev.read_timeout(&mut buf, 100) {
                Ok(0) | Err(_) => break,
                Ok(m) => println!("  rx {}", hexs(&buf[..m.min(buf.len())])),
            }
        }
    }
    Ok(())
}

/// E-YOOSO's 10-packet LED animation cycle, unprinted, ~35/s.
fn ey_stream(dev: &OpenDevice, n: usize) -> anyhow::Result<()> {
    for i in 0..n {
        let idx = (i % 10) as u8;
        let p = match idx {
            8 => session::pkt(0x0F, &[(2, 0x01), (3, 0x00), (4, 0x36)]),
            9 => session::pkt(0x0F, &[(2, 0x01), (3, 0x01), (4, 0x2d)]),
            k => session::led_stream(k),
        };
        dev.write_output_report(&p)?;
        sleep(Duration::from_millis(28));
    }
    Ok(())
}

fn check_mm(mm: f32) -> anyhow::Result<u8> {
    if !(session::MM_MIN..=session::MM_MAX).contains(&mm) {
        anyhow::bail!("mm must be {}..={} (got {mm})", session::MM_MIN, session::MM_MAX);
    }
    Ok(session::mm_to_x10(mm))
}

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 6 {
        eprintln!("usage: write_exp <MI_02-path> <scenario> <key> <trigger_mm> <reset_mm> [all]");
        std::process::exit(2);
    }
    let path = &args[1];
    let scenario: u8 = args[2].parse()?;
    let key: u8 = args[3].parse()?;
    let t = check_mm(args[4].parse::<f32>()?)?;
    let r = check_mm(args[5].parse::<f32>()?)?;

    let dev = OpenDevice::open_path(path)?;
    dev.set_nonblocking(false)?;
    let mut tr = Trace::default();
    if scenario < 50 {
        session::init_session(&dev, &mut tr)?;
    } else {
        println!("--- E-YOOSO-like init (incl. 21/18-04/0a/09) ---");
        eylike_init(&dev)?;
        ey_stream(&dev, 4)?;
    }
    println!(
        "--- scenario {scenario}: key {key} -> {:.1}/{:.1} mm ---",
        t as f32 / 10.0,
        r as f32 / 10.0
    );

    match scenario {
        1 => {
            // Repeat of the earlier failing run: no consume, stream between.
            stream(&dev, 2)?;
            send(&dev, &magnetic_open(7))?;
            sleep(Duration::from_millis(30));
            send(&dev, &magnetic_select(key))?;
            sleep(Duration::from_millis(100));
            stream(&dev, 4)?;
            sleep(Duration::from_millis(200));
            send(&dev, &magnetic_write(t, r, 7))?;
        }
        20 => {
            // E-YOOSO flow: select, consume the long answer, then write(00).
            stream(&dev, 2)?;
            send(&dev, &magnetic_open(7))?;
            sleep(Duration::from_millis(30));
            send(&dev, &magnetic_select(key))?;
            let got = consume(&dev, 6)?;
            println!("  ({got} answers consumed)");
            sleep(Duration::from_millis(300));
            send(&dev, &magnetic_write(t, r, 7))?;
        }
        21 => {
            // Same, but write with byte12=0x02 (the "group write" candidate).
            stream(&dev, 2)?;
            send(&dev, &magnetic_open(7))?;
            sleep(Duration::from_millis(30));
            send(&dev, &magnetic_select(key))?;
            let got = consume(&dev, 6)?;
            println!("  ({got} answers consumed)");
            sleep(Duration::from_millis(300));
            send(&dev, &write57(t, r))?;
        }
        22 => {
            // Adjacent, no consume: isolate "consume" alone.
            stream(&dev, 2)?;
            send(&dev, &magnetic_open(7))?;
            sleep(Duration::from_millis(30));
            send(&dev, &magnetic_select(key))?;
            sleep(Duration::from_millis(50));
            send(&dev, &magnetic_write(t, r, 7))?;
        }
        24 => {
            // Read key 7 first (full read path), then select+consume+write.
            let mut trr = Trace::default();
            let v = session::read_key(&dev, 7, &mut trr)?;
            println!("  pre-read key 7 = {:.1}/{:.1}", v.0 as f32 / 10.0, v.1 as f32 / 10.0);
            stream(&dev, 2)?;
            send(&dev, &magnetic_open(7))?;
            sleep(Duration::from_millis(30));
            send(&dev, &magnetic_select(key))?;
            let got = consume(&dev, 6)?;
            println!("  ({got} answers consumed)");
            sleep(Duration::from_millis(300));
            send(&dev, &magnetic_write(t, r, 7))?;
        }
        30 => {
            // Init only: does the plain startup suite move any key?
            println!("  (no write performed)");
        }
        40 => {
            // Exact current web-driver shape (opener02 + gaps + write02).
            let mut trr = Trace::default();
            session::set_key(&dev, key, t, r, &mut trr)?;
            println!("  (session::set_key used)");
        }
        41 => {
            // opener02 + select + consume + write02 (isolate the opener flag).
            stream(&dev, 2)?;
            send(&dev, &open57())?;
            println!("  (opener byte12=02)");
            sleep(Duration::from_millis(30));
            send(&dev, &magnetic_select(key))?;
            let got = consume(&dev, 6)?;
            println!("  ({got} answers consumed)");
            sleep(Duration::from_millis(300));
            send(&dev, &write57(t, r))?;
        }
        50 => {
            // E-YOOSO-like init + select + consume + write00.
            stream(&dev, 2)?;
            send(&dev, &magnetic_open(7))?;
            sleep(Duration::from_millis(30));
            send(&dev, &magnetic_select(key))?;
            let got = consume(&dev, 6)?;
            println!("  ({got} answers consumed)");
            sleep(Duration::from_millis(300));
            send(&dev, &magnetic_write(t, r, 7))?;
        }
        52 => {
            // Same, but ~3 s of continuous 10-shape stream before the write
            // (E-YOOSO's real select->write gap is 2.9..40 s of stream).
            stream(&dev, 2)?;
            send(&dev, &magnetic_open(7))?;
            sleep(Duration::from_millis(30));
            send(&dev, &magnetic_select(key))?;
            let got = consume(&dev, 6)?;
            println!("  ({got} answers consumed, then 3 s of stream)");
            ey_stream(&dev, 107)?;
            send(&dev, &magnetic_write(t, r, 7))?;
        }
        61 => {
            // opener02 + select + consume, NO write: does the key join the
            // write group (observable later via a 0x02 write probe)?
            stream(&dev, 2)?;
            send(&dev, &open57())?;
            println!("  (opener byte12=02)");
            sleep(Duration::from_millis(30));
            send(&dev, &magnetic_select(key))?;
            let got = consume(&dev, 6)?;
            println!("  ({got} answers consumed, no write)");
            sleep(Duration::from_millis(300));
        }
        62 => {
            // Bare byte12=02 write, no opener: group probe.
            stream(&dev, 2)?;
            send(&dev, &write57(t, r))?;
            println!("  (bare write byte12=02)");
        }
        63 => {
            // Bare byte12=00 write, no opener: latch probe.
            stream(&dev, 2)?;
            send(&dev, &magnetic_write(t, r, 7))?;
            println!("  (bare write byte12=00)");
        }
        90 => {
            // Long-open session: opener02 + select(key) + consume, then keep
            // the session alive for ~90 s with the app-like stream and
            // heartbeats. Tests whether the device lazily commits the edit
            // selection to its persistent write group.
            stream(&dev, 2)?;
            send(&dev, &open57())?;
            println!("  (opener byte12=02)");
            sleep(Duration::from_millis(30));
            send(&dev, &magnetic_select(key))?;
            let got = consume(&dev, 6)?;
            println!("  ({got} answers consumed; holding session ~90 s)");
            let mut buf = [0u8; 64];
            let iters = 3214usize; // ~90 s at 28 ms
            for i in 0..iters {
                let idx = (i % 10) as u8;
                let p = match idx {
                    8 => session::pkt(0x0F, &[(2, 0x01), (3, 0x00), (4, 0x36)]),
                    9 => session::pkt(0x0F, &[(2, 0x01), (3, 0x01), (4, 0x2d)]),
                    k => session::led_stream(k),
                };
                dev.write_output_report(&p)?;
                if i > 0 && i % 339 == 0 {
                    dev.write_output_report(&session::pkt(0x01, &[(5, 0x01)]))?;
                }
                if i > 0 && i % 1071 == 0 {
                    dev.write_output_report(&session::pkt(0x17, &[(5, 0x01), (6, 0x01)]))?;
                }
                if i % 32 == 0 {
                    for _ in 0..3 {
                        match dev.read_timeout(&mut buf, 10) {
                            Ok(0) | Err(_) => break,
                            Ok(m) => println!("  [t={:.0}s] rx {}", (i as f32 * 0.028), hexs(&buf[..m.min(buf.len())])),
                        }
                    }
                }
                sleep(Duration::from_millis(28));
            }
            println!("  (session held; closing)");
        }
        53 => {
            // Strict lockstep: opener -> consume its ack -> select ->
            // consume the long answer -> write00. Matches the app's USB
            // exchange order seen in a reference USBPcap capture (ack IN packet arrived
            // before the select was sent).
            stream(&dev, 2)?;
            send(&dev, &magnetic_open(7))?;
            let mut buf = [0u8; 64];
            let mut got_ack = false;
            for _ in 0..20 {
                match dev.read_timeout(&mut buf, 50) {
                    Ok(0) | Err(_) => {}
                    Ok(m) => {
                        println!("  ack rx {}", hexs(&buf[..m.min(buf.len())]));
                        got_ack = true;
                        break;
                    }
                }
            }
            println!("  (opener ack consumed before select: {got_ack})");
            sleep(Duration::from_millis(50));
            send(&dev, &magnetic_select(key))?;
            let got = consume(&dev, 6)?;
            println!("  ({got} answers consumed)");
            sleep(Duration::from_millis(300));
            send(&dev, &magnetic_write(t, r, 7))?;
        }
        71 => {
            // Warm-up write (select 7 + write00 3.0), then the second-edit
            // flow (opener02 + select K + write00 2.8): does the second edit
            // retarget once a write has happened in this session?
            stream(&dev, 2)?;
            send(&dev, &magnetic_open(7))?;
            sleep(Duration::from_millis(30));
            send(&dev, &magnetic_select(7))?;
            let got = consume(&dev, 6)?;
            println!("  ({got} answers consumed; warm-up write to 7 = 3.0)");
            sleep(Duration::from_millis(200));
            send(&dev, &magnetic_write(0x1e, 0x1e, 7))?;
            sleep(Duration::from_millis(400));
            send(&dev, &open57())?;
            println!("  (opener byte12=02)");
            sleep(Duration::from_millis(30));
            send(&dev, &magnetic_select(key))?;
            let got = consume(&dev, 6)?;
            println!("  ({got} answers consumed; target write {key} = 2.8)");
            sleep(Duration::from_millis(300));
            send(&dev, &magnetic_write(0x1c, 0x1c, 7))?;
        }
        80 => {
            // THE FIX (app-faithful per-key edit): opener with the key's
            // bitmap bit, select + consume, then write with the same bit.
            stream(&dev, 2)?;
            send(&dev, &magnetic_open(key))?;
            println!("  (opener bit {} for key {key})", key as usize + 7);
            sleep(Duration::from_millis(30));
            send(&dev, &magnetic_select(key))?;
            let got = consume(&dev, 6)?;
            println!("  ({got} answers consumed)");
            sleep(Duration::from_millis(300));
            send(&dev, &magnetic_write(t, r, key))?;
            println!("  (write bit {} for key {key})", key as usize + 7);
        }
        81 => {
            // Minimal: bare write with only the key's bitmap bit.
            stream(&dev, 2)?;
            send(&dev, &magnetic_write(t, r, key))?;
            println!("  (bare write bit {})", key as usize + 7);
        }
        82 => {
            // Set semantics: one write with bits {key, key+1} must update
            // both keys to the same values.
            let k2 = key
                .checked_add(1)
                .filter(|&k| 7usize + k as usize <= 63)
                .ok_or_else(|| anyhow::anyhow!("scenario 82 key out of bounds (got {key})"))?;
            stream(&dev, 2)?;
            let mut op = magnetic_open(key);
            op[k2 as usize + 7] = 0x02;
            send(&dev, &op)?;
            println!("  (opener bits {} + {})", key as usize + 7, k2 as usize + 7);
            sleep(Duration::from_millis(30));
            send(&dev, &magnetic_select(key))?;
            let got = consume(&dev, 6)?;
            println!("  ({got} answers consumed)");
            sleep(Duration::from_millis(300));
            let mut w = magnetic_write(t, r, key);
            w[k2 as usize + 7] = 0x02;
            send(&dev, &w)?;
            println!("  (write bits {} + {})", key as usize + 7, k2 as usize + 7);
        }
        83 => {
            // Restore batch (hardcoded, one write per key, full probe after).
            let restore: [(u8, f32); 7] = [(2, 2.0), (3, 2.0), (5, 1.0), (7, 2.0), (12, 2.0), (20, 2.0), (21, 2.0)];
            for (k, v) in restore {
                let x = session::mm_to_x10(v);
                println!("  restore key {k} -> {v:.1}mm");
                stream(&dev, 2)?;
                send(&dev, &magnetic_open(k))?;
                sleep(Duration::from_millis(30));
                send(&dev, &magnetic_select(k))?;
                let _ = consume(&dev, 6)?;
                sleep(Duration::from_millis(300));
                send(&dev, &magnetic_write(x, x, k))?;
                sleep(Duration::from_millis(400));
            }
        }
        91 => {
            // READ-ONLY select sweep (2026-10-24 app capture): identify what
            // the app's `18 05 <mode> <K>` selects address by fingerprinting
            // answers against the known per-key values. Bit values in writes
            // look like family selectors (0x02 = family 01, 0x20 = family
            // 05), so sweep every mode byte. No write packet is sent.
            println!("  (read-only select sweep, no writes)");
            for mode in 0x00u8..=0x08 {
                for arg in 0u8..=64 {
                    select_probe(&dev, mode, arg);
                }
            }
        }
        92 => {
            if 7usize + key as usize >= 64 {
                anyhow::bail!("scenario 92 key out of packet bounds (got {key})");
            }
            // 2026-10-24 model: `18 0c` writes (t, r, f1, f2) at bytes 29..32
            // of the key-set bitmap target (byte key + 7, value 0x02 -> the
            // key's record seen by `18 05 01 <K>`). Flags 01 01 = the shape
            // E-YOOSO writes on every 0c write (and the shape of the user's
            // six 0.2mm keys).
            stream(&dev, 2)?;
            send(&dev, &session::pkt(0x21, &[(5, 0x18), (6, 0x02), (7 + key as usize, 0x02)]))?;
            println!("  (opener bit {} for key {key})", key as usize + 7);
            sleep(Duration::from_millis(30));
            send(&dev, &session::pkt(0x21, &[(5, 0x18), (6, 0x05), (7, 0x01), (8, key)]))?;
            println!("  (select mode 01 key {key})");
            let got = consume(&dev, 6)?;
            println!("  ({got} answers consumed)");
            sleep(Duration::from_millis(300));
            send(
                &dev,
                &session::pkt(
                    0x21,
                    &[
                        (5, 0x18),
                        (6, 0x0c),
                        (7 + key as usize, 0x02),
                        (29, t),
                        (30, r),
                        (31, 0x01),
                        (32, 0x01),
                    ],
                ),
            )?;
            println!("  (18-0c write t={t:02x} r={r:02x} flags=01 01)");
            sleep(Duration::from_millis(300));
            select_probe(&dev, 0x01, key);
        }
        93 => {
            if 7usize + key as usize >= 64 {
                anyhow::bail!("scenario 93 key out of packet bounds (got {key})");
            }
            // Same flow with flags 00 00 (plain/fam-00 restore shape).
            stream(&dev, 2)?;
            send(&dev, &session::pkt(0x21, &[(5, 0x18), (6, 0x02), (7 + key as usize, 0x02)]))?;
            println!("  (opener bit {} for key {key})", key as usize + 7);
            sleep(Duration::from_millis(30));
            send(&dev, &session::pkt(0x21, &[(5, 0x18), (6, 0x05), (7, 0x01), (8, key)]))?;
            println!("  (select mode 01 key {key})");
            let got = consume(&dev, 6)?;
            println!("  ({got} answers consumed)");
            sleep(Duration::from_millis(300));
            send(
                &dev,
                &session::pkt(
                    0x21,
                    &[
                        (5, 0x18),
                        (6, 0x0c),
                        (7 + key as usize, 0x02),
                        (29, t),
                        (30, r),
                        (31, 0x00),
                        (32, 0x00),
                    ],
                ),
            )?;
            println!("  (18-0c write t={t:02x} r={r:02x} flags=00 00)");
            sleep(Duration::from_millis(300));
            select_probe(&dev, 0x01, key);
        }
        94 => {
            if 7usize + key as usize >= 64 {
                anyhow::bail!("scenario 94 key out of packet bounds (got {key})");
            }
            // The 0x20-bit variant: bitmap byte key + 7 = 0x20 writes the
            // key's second record (seen by `18 05 05 <K>`). App-exact shape
            // (capture W#19 opener [13]=20 alone, W#6 write with 0x20).
            stream(&dev, 2)?;
            send(&dev, &session::pkt(0x21, &[(5, 0x18), (6, 0x02), (7 + key as usize, 0x20)]))?;
            println!("  (opener 0x20 bit {} for key {key})", key as usize + 7);
            sleep(Duration::from_millis(30));
            send(&dev, &session::pkt(0x21, &[(5, 0x18), (6, 0x05), (7, 0x05), (8, key)]))?;
            println!("  (select mode 05 key {key})");
            let got = consume(&dev, 6)?;
            println!("  ({got} answers consumed)");
            sleep(Duration::from_millis(300));
            send(
                &dev,
                &session::pkt(
                    0x21,
                    &[
                        (5, 0x18),
                        (6, 0x0c),
                        (7 + key as usize, 0x20),
                        (29, t),
                        (30, r),
                        (31, 0x01),
                        (32, 0x01),
                    ],
                ),
            )?;
            println!("  (18-0c write t={t:02x} r={r:02x} flags=01 01, 0x20 record)");
            sleep(Duration::from_millis(300));
            select_probe(&dev, 0x05, key);
        }
        95 => {
            if 7usize + key as usize >= 64 {
                anyhow::bail!("scenario 95 key out of packet bounds (got {key})");
            }
            // Armed-only hypothesis (2026-10-24): `18 0c` writes apply to the
            // key set armed by the opener, leaving bytes 29..32 free for the
            // four fields (bits there would collide with the fields for keys
            // 22..25). Arm `key` via the opener, then write with NO bitmap
            // bits at all. If the value lands, the write bitmap is ignored
            // and the armed set is the target.
            stream(&dev, 2)?;
            send(&dev, &session::pkt(0x21, &[(5, 0x18), (6, 0x02), (7 + key as usize, 0x02)]))?;
            println!("  (opener bit {} for key {key}, arms the key)", key as usize + 7);
            sleep(Duration::from_millis(30));
            send(&dev, &session::pkt(0x21, &[(5, 0x18), (6, 0x05), (7, 0x01), (8, key)]))?;
            let got = consume(&dev, 6)?;
            println!("  (select key {key}, {got} answers consumed)");
            sleep(Duration::from_millis(300));
            send(
                &dev,
                &session::pkt(
                    0x21,
                    &[(5, 0x18), (6, 0x0c), (29, t), (30, r), (31, 0x00), (32, 0x00)],
                ),
            )?;
            println!("  (18-0c write t={t:02x} r={r:02x} flags=00 00, NO bitmap bits)");
            sleep(Duration::from_millis(300));
            select_probe(&dev, 0x01, key);
        }
        96 => {
            // Value-encoded bit-map probe (2026-10-24): bytes 29..40 are not
            // key bits (proven by the empty first pass and the carrier test),
            // so the bitmap diverges from key + 7 past key 21. For each
            // candidate bit byte 29..=63, arm that bit and write (bit-28,
            // bit-28) — 0.1..3.5mm, inside the safe range — so ONE read-all
            // afterwards reveals every bit -> key mapping at once (the value
            // names the bit). Flag-carrying records reject plain writes, so
            // the six 0.2 mm keys cannot be clobbered. Restore whatever the
            // probe touches afterwards.
            for bit in 29u8..=63 {
                let v = bit - 28;
                stream(&dev, 2)?;
                send(&dev, &session::pkt(0x21, &[(5, 0x18), (6, 0x02), (bit as usize, 0x02)]))?;
                sleep(Duration::from_millis(30));
                send(
                    &dev,
                    &session::pkt(
                        0x21,
                        &[(5, 0x18), (6, 0x00), (bit as usize, 0x02), (29, v), (30, v)],
                    ),
                )?;
                println!("  (probe bit {bit} with value {:.1}mm)", v as f32 / 10.0);
                sleep(Duration::from_millis(120));
            }
            println!("  (probe writes done — 'all' reads back the board)");
        }
        97 => {
            if 7usize + key as usize >= 64 {
                anyhow::bail!("scenario 97 key out of packet bounds (got {key})");
            }
            // Carrier test: arm and mark byte `key` as usual, but ALSO arm
            // and mark the known-good byte 10 (key 3) in the same packets.
            // If only key 3 changes, arming is limited to the low bytes and
            // high-bit keys need another arming route; if the target key
            // changes too, marking works there and the earlier failures had
            // another cause.
            stream(&dev, 2)?;
            send(&dev, &session::pkt(0x21, &[(5, 0x18), (6, 0x02), (10, 0x02), (7 + key as usize, 0x02)]))?;
            println!("  (opener bits 10 + {} for keys 3 + {key})", key as usize + 7);
            sleep(Duration::from_millis(30));
            send(&dev, &session::pkt(0x21, &[(5, 0x18), (6, 0x05), (7, 0x01), (8, key)]))?;
            let got = consume(&dev, 6)?;
            println!("  (select key {key}, {got} answers consumed)");
            sleep(Duration::from_millis(300));
            send(
                &dev,
                &session::pkt(
                    0x21,
                    &[
                        (5, 0x18),
                        (6, 0x00),
                        (10, 0x02),
                        (7 + key as usize, 0x02),
                        (29, t),
                        (30, r),
                    ],
                ),
            )?;
            println!("  (18-00 write t={t:02x} r={r:02x} with carrier bit 10)");
            sleep(Duration::from_millis(300));
            select_probe(&dev, 0x01, key);
            select_probe(&dev, 0x01, 3);
        }
        98 => {
            if key > 34 {
                anyhow::bail!("scenario 98 requires key <= 34 (got {key})");
            }
            // All-arm single-mark probe: arm EVERY key-set byte (7..63) in
            // the opener, then write a plain `18 00` carrying only the bit
            // at byte 29+key with value (key-28)mm. If some key changes, its
            // bit byte is 29+key and the earlier probes failed on ARMING;
            // if nothing changes, byte 29+key marks nothing at all.
            stream(&dev, 2)?;
            let mut op = [0u8; 64];
            op[0] = 0x01;
            op[1] = 0x21;
            op[5] = 0x18;
            op[6] = 0x02;
            for b in 7usize..=63 {
                op[b] = 0x02;
            }
            send(&dev, &op)?;
            println!("  (opener arms every byte 7..63)");
            sleep(Duration::from_millis(30));
            let bit = 29 + key;
            send(
                &dev,
                &session::pkt(
                    0x21,
                    &[(5, 0x18), (6, 0x00), (bit as usize, 0x02), (29, key), (30, key)],
                ),
            )?;
            println!("  (write marks only byte {bit}, value {:.1}mm)", key as f32 / 10.0);
            sleep(Duration::from_millis(300));
        }
        _ => {
            eprintln!("unknown scenario");
            std::process::exit(2);
        }
    }

    commit(&dev)?;
    let mut seen = std::collections::HashSet::new();
    let probes: Vec<u8> = if args.len() >= 7 && args[6] == "all" {
        (1..=61).collect()
    } else {
        [key, 3, 5, 7].iter().filter(|k| seen.insert(**k)).copied().collect()
    };
    probe(&dev, &probes);
    Ok(())
}
