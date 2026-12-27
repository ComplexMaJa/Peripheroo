use anyhow::Result;
use clap::{Parser, Subcommand};
use eyooso_hid::{find_config_device, list_supported, OpenDevice, SUPPORTED_DEVICES};
use eyooso_protocol::session::{self, Trace, KEY_COUNT, MM_MAX, MM_MIN};
use eyooso_protocol::{
    decode_report, find_key_by_id, find_key_by_label, find_key_by_rc, probe_features, Command,
    KeyRecord, KEYS_7153_AUSXHERGB, MATRIX_COLS, MATRIX_ROWS,
};
use std::collections::HashMap;

mod pcap;

#[derive(Parser)]
#[command(name = "eyooso", version, about = "E-YOOSO magnetic-axis HID driver (Rust)")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// List supported VID/PID and any attached devices
    List,
    /// Show HID string descriptors for one device path (or "auto")
    Info { path: String },
    /// Query device identity, firmware build date, max travel, speed, and rate
    DeviceInfo { path: String },
    /// Query calibrated keys bitmap (18 08 01 00, read-only)
    Calibrated { path: String },
    /// Read-only feature-report sweep (diagnostic; this family answers none)
    Probe {
        path: String,
        #[arg(long, default_value_t = 32)]
        max_id: u8,
        #[arg(long, default_value_t = 64)]
        len: usize,
    },
    /// Send a raw OUTPUT report from hex (replay captured bytes). Requires --yes.
    SendOutput {
        path: String,
        hex: String,
        #[arg(long, default_value_t = false)]
        yes: bool,
    },
    /// Decode captured report hex (no device I/O): names known cmd bytes
    Decode { hex: String },
    /// Print known command codes from E-YOOSO strings
    Commands,
    /// Listen to input reports for N seconds (default 10)
    Monitor {
        path: String,
        #[arg(long, default_value_t = 10)]
        secs: u64,
    },
    /// Read all 61 keys on 7153_AUSXHERGB using their true (row, col) matrix cells
    ReadAll { path: String },
    /// Read the full 6x22 (row, col) sensitivity matrix (read-only)
    ReadMatrix { path: String },
    /// Read specific keys (by label like W/A/S/D, "row,col" like 3,2, or id 1..=61)
    ReadKeys { path: String, keys: Vec<String> },
    /// Read one key's actuation & Rapid Trigger record
    GetActuation { path: String, key: String },
    /// Set actuation (and optional Rapid Trigger) on one key (or "row,col" / label). Requires --yes.
    SetKey {
        path: String,
        key: String,
        mm: f32,
        #[arg(long)]
        reset_mm: Option<f32>,
        /// Enable Rapid Trigger (mode 0x0c / 0x0d)
        #[arg(long, conflicts_with = "no_rt")]
        rt: bool,
        /// Disable Rapid Trigger (mode 0x00 / 0x01)
        #[arg(long, conflicts_with = "rt")]
        no_rt: bool,
        /// Rapid Trigger press sensitivity in mm (0.0..=4.0)
        #[arg(long)]
        qt_press: Option<f32>,
        /// Rapid Trigger release sensitivity in mm (0.0..=4.0)
        #[arg(long)]
        qt_release: Option<f32>,
        #[arg(long, default_value_t = false)]
        yes: bool,
        /// Print the raw packet trace
        #[arg(long, default_value_t = false)]
        trace: bool,
    },
    /// Print an example Magnetic profile as XML
    ProfileExample,
    /// Parse a USBPcap pcap: list devices, dump distinct interrupt-OUT payloads
    ParsePcap {
        path: String,
        #[arg(long, default_value = "0416")]
        vid: String,
        #[arg(long, default_value = "7372")]
        pid: String,
        #[arg(long, default_value_t = 40)]
        max: usize,
        #[arg(long)]
        bus: Option<u16>,
        #[arg(long)]
        dev: Option<u16>,
    },
}

fn resolve_path(path: &str) -> Result<String> {
    if path.eq_ignore_ascii_case("auto") {
        find_config_device()
    } else {
        Ok(path.to_string())
    }
}

fn resolve_key(spec: &str) -> Result<(u8, u8, String)> {
    let s = spec.trim();
    if let Some((r_str, c_str)) = s.split_once(',') {
        let r: u8 = r_str.trim().parse()?;
        let c: u8 = c_str.trim().parse()?;
        if (r as usize) >= MATRIX_ROWS || (c as usize) >= MATRIX_COLS {
            anyhow::bail!("matrix cell ({r},{c}) out of range (rows 0..6, cols 0..22)");
        }
        let label = find_key_by_rc(r, c)
            .map(|k| k.label.to_string())
            .unwrap_or_else(|| format!("({r},{c})"));
        return Ok((r, c, label));
    }
    if let Some(def) = find_key_by_label(s) {
        return Ok((def.row, def.col, def.label.to_string()));
    }
    if let Ok(id) = s.parse::<u8>() {
        if let Some(def) = find_key_by_id(id) {
            return Ok((def.row, def.col, def.label.to_string()));
        }
        anyhow::bail!("key id must be 1..={KEY_COUNT} (got {id})");
    }
    anyhow::bail!("unknown key {spec:?} (use label like W/SPACE, \"row,col\" like 2,2, or id 1..={KEY_COUNT})")
}

fn check_mm(mm: f32) -> Result<u8> {
    if !(MM_MIN..=MM_MAX).contains(&mm) {
        anyhow::bail!("mm must be {MM_MIN}..={MM_MAX} (got {mm})");
    }
    Ok(session::mm_to_x10(mm))
}

fn check_qt_mm(mm: f32) -> Result<u8> {
    if !(0.0..=MM_MAX).contains(&mm) {
        anyhow::bail!("qt mm must be 0.0..={MM_MAX} (got {mm})");
    }
    Ok(session::mm_to_x10(mm))
}

fn parse_hex16(s: &str) -> Result<u16> {
    let s = s.trim();
    let s = s
        .strip_prefix("0x")
        .or_else(|| s.strip_prefix("0X"))
        .unwrap_or(s);
    Ok(u16::from_str_radix(s, 16)?)
}

fn resolve_qt(
    cur: KeyRecord,
    rapid: bool,
    qt_press: Option<f32>,
    qt_release: Option<f32>,
) -> Result<(u8, u8)> {
    if !rapid {
        if qt_press.is_some() || qt_release.is_some() {
            anyhow::bail!("--qt-press/--qt-release require Rapid Trigger (pass --rt)");
        }
        return Ok((0, 0));
    }
    let cur_rt = cur.rapid_trigger();
    let cur_separate_qt = cur_rt && cur.qt_press_x10 != cur.qt_release_x10;
    let p_val = match qt_press {
        Some(v) => check_qt_mm(v)?,
        None if cur_rt => cur.qt_press_x10,
        None => 1,
    };
    let r_val = match qt_release {
        Some(v) => check_qt_mm(v)?,
        None if cur_separate_qt => cur.qt_release_x10,
        None if qt_press.is_some() => p_val,
        None if cur_rt => cur.qt_release_x10,
        None => 1,
    };
    Ok((p_val, r_val))
}

fn fmt_rec(rec: KeyRecord) -> String {
    let rt = if rec.rapid_trigger() {
        format!(
            " rt=on qt={:.1}/{:.1}mm",
            rec.qt_press_x10 as f32 / 10.0,
            rec.qt_release_x10 as f32 / 10.0
        )
    } else {
        " rt=off".to_string()
    };
    format!(
        "mode=0x{:02x} trigger={:.1}mm reset={:.1}mm{rt}",
        rec.mode,
        rec.trigger_x10 as f32 / 10.0,
        rec.reset_x10 as f32 / 10.0
    )
}

fn print_trace(tr: &Trace) {
    for n in &tr.notes {
        println!("  · {n}");
    }
    for (i, s) in tr.sent.iter().enumerate() {
        println!("  TX[{i:02}] {s}");
    }
    for (i, r) in tr.recv.iter().enumerate() {
        println!("  RX[{i:02}] {r}");
    }
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.cmd {
        Cmd::List => {
            println!("supported VID:PID:");
            for (v, p, n) in SUPPORTED_DEVICES {
                println!("  {v:04X}:{p:04X}  {n}");
            }
            println!("attached:");
            for d in list_supported()? {
                println!(
                    "  {:04X}:{:04X} if={} up={:04X}:{:04X} {} {:?} {:?} sn={:?}",
                    d.vid,
                    d.pid,
                    d.interface,
                    d.usage_page,
                    d.usage,
                    d.path,
                    d.manufacturer,
                    d.product,
                    d.serial,
                );
            }
        }
        Cmd::Info { path } => {
            let p = resolve_path(&path)?;
            let dev = OpenDevice::open_path(&p)?;
            let (mfr, prod, sn) = dev.device_info()?;
            println!("path: {p}\nmanufacturer: {mfr:?}\nproduct: {prod:?}\nserial: {sn:?}");
        }
        Cmd::DeviceInfo { path } => {
            let p = resolve_path(&path)?;
            let dev = OpenDevice::open_path(&p)?;
            dev.set_nonblocking(false)?;
            let mut tr = Trace::default();
            let info = session::init_session_info(&dev, &mut tr)?;
            println!("identity:   {:?}", info.identity);
            println!("build_date: {:?}", info.build_date);
            println!("token:      {:?}", info.token);
            println!(
                "max_travel: {}",
                info.max_travel_x10
                    .map(|v| format!("{:.1}mm", v as f32 / 10.0))
                    .unwrap_or_else(|| "unknown".into())
            );
            println!("speed:      {:?}", info.speed);
            println!("rate:       {:?}", info.rate);
        }
        Cmd::Calibrated { path } => {
            let p = resolve_path(&path)?;
            let dev = OpenDevice::open_path(&p)?;
            dev.set_nonblocking(false)?;
            let mut tr = Trace::default();
            session::init_session(&dev, &mut tr)?;
            let (status, cells) = session::query_calibrated(&dev, &mut tr)?;
            let status_text = match status {
                0 => "calibration successful",
                1 => "calibration running",
                2 => "calibration failed",
                _ => "idle / unknown",
            };
            println!("status={status} ({status_text}) cells={}", cells.len());
            for (r, c) in cells {
                let name = find_key_by_rc(r, c).map(|k| k.label).unwrap_or("?");
                println!("  r={r} c={c:2} {name}");
            }
        }
        Cmd::Probe { path, max_id, len } => {
            if len == 0 {
                anyhow::bail!("--len must be >= 1");
            }
            let p = resolve_path(&path)?;
            let dev = OpenDevice::open_path(&p)?;
            let hits = probe_features(&dev, max_id, len);
            if hits.is_empty() {
                println!(
                    "no feature reports answered 0..={max_id} (expected: this family is output-report initiated)"
                );
            }
            for (id, buf) in hits {
                println!("report {id:02X}: {}B {}", buf.len(), hex::encode(&buf));
            }
        }
        Cmd::SendOutput { path, hex, yes } => {
            if !yes {
                anyhow::bail!("refusing write without --yes (replay only captured E-YOOSO bytes)");
            }
            let bytes = hex::decode(hex.trim())?;
            if bytes.is_empty() {
                anyhow::bail!("empty hex report");
            }
            let p = resolve_path(&path)?;
            let dev = OpenDevice::open_path(&p)?;
            let n = dev.write_output_report(&bytes)?;
            println!("wrote {n} bytes");
        }
        Cmd::Decode { hex } => {
            let d = decode_report(&hex)?;
            println!(
                "report_id: 0x{:02X}\ncmd: 0x{:02X}{}\nlen: {}\npayload: {}",
                d.report_id,
                d.cmd,
                d.cmd_name.map(|n| format!(" ({n})")).unwrap_or_default(),
                d.len,
                hex::encode(&d.payload)
            );
        }
        Cmd::Commands => {
            for (id, desc) in Command::all() {
                println!("0x{id:02X}  {desc}");
            }
        }
        Cmd::Monitor { path, secs } => {
            use std::time::{Duration, Instant};
            let p = resolve_path(&path)?;
            let dev = OpenDevice::open_path(&p)?;
            dev.set_nonblocking(false)?;
            let end = Instant::now() + Duration::from_secs(secs);
            let mut buf = [0u8; 64];
            println!("listening {secs}s on {p} ... press keys");
            while Instant::now() < end {
                match dev.read_timeout(&mut buf, 200) {
                    Ok(0) => {}
                    Ok(n) => println!("input {n}B {}", hex::encode(&buf[..n.min(buf.len())])),
                    Err(e) => anyhow::bail!("read err: {e:#}"),
                }
            }
        }
        Cmd::ReadAll { path } => {
            let p = resolve_path(&path)?;
            let dev = OpenDevice::open_path(&p)?;
            dev.set_nonblocking(false)?;
            let mut tr = Trace::default();
            let info = session::init_session_info(&dev, &mut tr)?;
            if let Some(id) = info.identity {
                println!("# {id}");
            }
            let mut failures = 0usize;
            for k in KEYS_7153_AUSXHERGB {
                match session::read_cell_checked(&dev, k.row, k.col, &mut tr) {
                    Ok((rec, suspect)) => {
                        let flag = if suspect { " [suspect]" } else { "" };
                        println!(
                            "id={:2} r={} c={:2} {:6} {}{flag}",
                            k.id,
                            k.row,
                            k.col,
                            k.label,
                            fmt_rec(rec)
                        );
                    }
                    Err(e) => {
                        failures += 1;
                        println!("id={:2} r={} c={:2} {:6} ERR {e}", k.id, k.row, k.col, k.label);
                    }
                }
            }
            if failures > 0 {
                anyhow::bail!("{failures} key(s) failed to read");
            }
        }
        Cmd::ReadMatrix { path } => {
            let p = resolve_path(&path)?;
            let dev = OpenDevice::open_path(&p)?;
            dev.set_nonblocking(false)?;
            let mut tr = Trace::default();
            session::init_session(&dev, &mut tr)?;
            let mut buf = [0u8; 64];
            for row in 0u8..MATRIX_ROWS as u8 {
                for col in 0u8..MATRIX_COLS as u8 {
                    // Brief drain to avoid carrying a late answer across cells.
                    for _ in 0..2 {
                        match dev.read_timeout(&mut buf, 10) {
                            Ok(0) | Err(_) => break,
                            Ok(_) => {}
                        }
                    }
                    dev.write_output_report(&eyooso_protocol::magnetic_select_rc(row, col))?;
                    let deadline =
                        std::time::Instant::now() + std::time::Duration::from_millis(200);
                    let mut got = None;
                    loop {
                        let rem = deadline.saturating_duration_since(std::time::Instant::now());
                        if rem.is_zero() {
                            break;
                        }
                        let wait_ms = rem.as_millis().clamp(1, i32::MAX as u128) as i32;
                        match dev.read_timeout(&mut buf, wait_ms) {
                            Ok(0) => continue,
                            Ok(m) => {
                                let m = m.min(buf.len());
                                if let Some(rec) = eyooso_protocol::parse_answer_record(&buf[..m]) {
                                    got = Some((rec, m, buf));
                                    break;
                                }
                            }
                            Err(e) => anyhow::bail!("read: {e:#}"),
                        }
                    }
                    let label = find_key_by_rc(row, col).map(|k| k.label).unwrap_or("-");
                    match got {
                        Some((rec, m, raw)) => {
                            let extra = hex::encode(&raw[12..m.min(18)]);
                            if rec.mode != 0
                                || rec.trigger_x10 != 20
                                || rec.reset_x10 != 20
                                || rec.qt_press_x10 != 0
                                || rec.qt_release_x10 != 0
                                || (!extra.is_empty() && extra != "000000000000")
                            {
                                println!(
                                    "r={row} c={col:2} {label:6} {} extra={extra}",
                                    fmt_rec(rec)
                                );
                            } else {
                                println!("r={row} c={col:2} {label:6} mode=0x00 2.0/2.0 rt=off");
                            }
                        }
                        None => println!("r={row} c={col:2} {label:6} NO ANSWER"),
                    }
                }
            }
        }
        Cmd::ReadKeys { path, keys } => {
            if keys.is_empty() {
                anyhow::bail!("pass at least one key (label, row,col, or id 1..={KEY_COUNT})");
            }
            let p = resolve_path(&path)?;
            let dev = OpenDevice::open_path(&p)?;
            dev.set_nonblocking(false)?;
            let mut tr = Trace::default();
            session::init_session(&dev, &mut tr)?;
            let mut failures = 0usize;
            for spec in &keys {
                let (row, col, label) = resolve_key(spec)?;
                match session::read_cell_checked(&dev, row, col, &mut tr) {
                    Ok((rec, suspect)) => {
                        let flag = if suspect { " [suspect]" } else { "" };
                        println!("{label} ({row},{col}) {}{flag}", fmt_rec(rec));
                    }
                    Err(e) => {
                        failures += 1;
                        println!("{label} ({row},{col}) ERROR ({e})");
                    }
                }
            }
            if failures > 0 {
                anyhow::bail!("{failures} key(s) did not answer");
            }
        }
        Cmd::GetActuation { path, key } => {
            let (row, col, label) = resolve_key(&key)?;
            let p = resolve_path(&path)?;
            let dev = OpenDevice::open_path(&p)?;
            dev.set_nonblocking(false)?;
            let mut tr = Trace::default();
            session::init_session(&dev, &mut tr)?;
            let rec = session::read_cell(&dev, row, col, &mut tr)?;
            println!("{label} ({row},{col}) {}", fmt_rec(rec));
        }
        Cmd::SetKey {
            path,
            key,
            mm,
            reset_mm,
            rt,
            no_rt,
            qt_press,
            qt_release,
            yes,
            trace,
        } => {
            if !yes {
                anyhow::bail!("refusing write without --yes");
            }
            if no_rt && (qt_press.is_some() || qt_release.is_some()) {
                anyhow::bail!("--qt-press/--qt-release cannot be used with --no-rt");
            }
            let (row, col, label) = resolve_key(&key)?;
            let t = check_mm(mm)?;
            let r = match reset_mm {
                Some(rm) => check_mm(rm)?,
                None => t,
            };
            let p = resolve_path(&path)?;
            let dev = OpenDevice::open_path(&p)?;
            dev.set_nonblocking(false)?;
            let mut tr = Trace::default();
            session::init_session(&dev, &mut tr)?;
            let cur = session::read_cell(&dev, row, col, &mut tr)?;
            let rapid = if rt {
                true
            } else if no_rt {
                false
            } else {
                cur.rapid_trigger()
            };
            let (qp, qr) = resolve_qt(cur, rapid, qt_press, qt_release)?;
            let want = KeyRecord::new(t, r, rapid, qp, qr);
            session::set_cell(&dev, row, col, want, &mut tr)?;
            println!("wrote {label} ({row},{col}) {}", fmt_rec(want));
            let verify_err = match session::read_cell(&dev, row, col, &mut tr) {
                Ok(back) if back == want => {
                    println!("verified: {label} ({row},{col}) {}", fmt_rec(back));
                    None
                }
                Ok(back) => {
                    let msg = format!(
                        "NOT VERIFIED: {label} ({row},{col}) read {} (expected {})",
                        fmt_rec(back),
                        fmt_rec(want)
                    );
                    println!("{msg}");
                    Some(msg)
                }
                Err(e) => {
                    let msg = format!("verification read failed: {e}");
                    println!("{msg}");
                    Some(msg)
                }
            };
            if trace {
                print_trace(&tr);
            }
            if let Some(msg) = verify_err {
                anyhow::bail!("{msg}");
            }
        }
        Cmd::ProfileExample => {
            let p = eyooso_profile::MagneticProfile::example();
            println!("{}", eyooso_profile::to_xml(&p)?);
        }
        Cmd::ParsePcap {
            path,
            vid,
            pid,
            max,
            bus,
            dev,
        } => {
            let want_vid = parse_hex16(&vid)?;
            let want_pid = parse_hex16(&pid)?;
            let buf = pcap::read_file(&path)?;
            let cap = pcap::parse(&buf)?;
            println!("packets: {}", cap.packets.len());
            let devs = pcap::devices(&cap);
            let mut devlist: Vec<_> = devs.iter().collect();
            devlist.sort_by_key(|(k, _)| (k.bus, k.dev));
            for (k, (v, p)) in &devlist {
                println!("  bus={} dev={}  {v:04X}:{p:04X}", k.bus, k.dev);
            }
            let target = match (bus, dev) {
                (Some(b), Some(d)) => Some(pcap::DevKey { bus: b, dev: d }),
                _ => devlist
                    .iter()
                    .find(|(_, (v, p))| *v == want_vid && *p == want_pid)
                    .map(|(k, _)| **k),
            };
            let Some(t) = target else {
                println!("top interrupt-OUT talkers (bus dev ep count bytes):");
                let mut talk: HashMap<(u16, u16, u8), (usize, usize)> = HashMap::new();
                let mut xfer_hist: HashMap<u8, usize> = HashMap::new();
                let mut ep_hist: HashMap<u8, usize> = HashMap::new();
                let mut len_hist: HashMap<usize, usize> = HashMap::new();
                for p in &cap.packets {
                    *xfer_hist.entry(p.transfer).or_insert(0) += 1;
                    *ep_hist.entry(p.endpoint).or_insert(0) += 1;
                    *len_hist.entry(p.data.len()).or_insert(0) += 1;
                    if p.transfer == 1 && p.endpoint & 0x80 == 0 && !p.data.is_empty() {
                        let e = talk.entry((p.bus, p.dev, p.endpoint)).or_insert((0, 0));
                        e.0 += 1;
                        e.1 += p.data.len();
                    }
                }
                let mut x: Vec<_> = xfer_hist.into_iter().collect();
                x.sort();
                println!("  transfer histogram: {x:?}");
                let mut e: Vec<_> = ep_hist.into_iter().collect();
                e.sort_by_key(|(_, c)| std::cmp::Reverse(*c));
                println!("  top endpoints: {e:?}");
                let mut l: Vec<_> = len_hist.into_iter().collect();
                l.sort_by_key(|(_, c)| std::cmp::Reverse(*c));
                println!("  top data lens: {:?}", &l[..l.len().min(8)]);
                let mut v: Vec<_> = talk.into_iter().collect();
                v.sort_by_key(|(_, (c, _))| std::cmp::Reverse(*c));
                for ((b, d, e), (c, n)) in v.iter().take(12) {
                    println!("  bus={b} dev={d} ep={e:02X} count={c} bytes={n}");
                }
                anyhow::bail!(
                    "VID:PID {want_vid:04X}:{want_pid:04X} not found; rerun with --bus/--dev from talkers above"
                );
            };
            println!("target bus={} dev={}", t.bus, t.dev);
            let mut reps = pcap::interrupt_out(&cap, t);
            reps.sort_by_key(|r| r.first_index);
            println!("distinct OUT payloads: {}", reps.len());
            for r in reps.iter().take(max) {
                println!(
                    "idx={} count={} {}B {}",
                    r.first_index,
                    r.count,
                    r.bytes.len(),
                    hex::encode(&r.bytes)
                );
            }
            let creps = pcap::control_out(&cap, t);
            println!("distinct CONTROL-OUT payloads: {}", creps.len());
            for r in creps.iter().take(max) {
                println!(
                    "c idx={} count={} {}B {}",
                    r.first_index,
                    r.count,
                    r.bytes.len(),
                    hex::encode(&r.bytes[..r.bytes.len().min(80)])
                );
            }
            let mut inorder: Vec<Vec<u8>> = Vec::new();
            let mut intable: HashMap<Vec<u8>, (usize, usize)> = HashMap::new();
            for (i, p) in cap.packets.iter().enumerate() {
                if p.transfer != 1
                    || p.endpoint & 0x80 == 0
                    || p.bus != t.bus
                    || p.dev != t.dev
                    || p.data.is_empty()
                {
                    continue;
                }
                let e = intable.entry(p.data.to_vec()).or_insert_with(|| {
                    inorder.push(p.data.to_vec());
                    (i, 0)
                });
                e.1 += 1;
            }
            println!("distinct IN payloads: {}", inorder.len());
            let mut inn: Vec<_> = inorder
                .iter()
                .map(|b| {
                    let (fi, c) = intable[b];
                    (fi, c, b)
                })
                .collect();
            inn.sort_by_key(|(fi, _, _)| *fi);
            for (fi, c, b) in inn.iter().take(max) {
                println!("in idx={fi} count={c} {}B {}", b.len(), hex::encode(b));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_key_handles_labels_rc_and_ids() {
        assert_eq!(resolve_key("W").unwrap(), (2, 2, "W".into()));
        assert_eq!(resolve_key("spacebar").unwrap(), (5, 6, "SPACE".into()));
        assert_eq!(resolve_key("3,2").unwrap(), (3, 2, "A".into()));
        assert_eq!(resolve_key("0,0").unwrap(), (0, 0, "(0,0)".into()));
        assert_eq!(resolve_key("61").unwrap(), (5, 12, "RCTRL".into()));
        assert_eq!(resolve_key("0").unwrap(), (1, 10, "0".into()));
        assert!(resolve_key("6,0").is_err());
        assert!(resolve_key("0,22").is_err());
        assert!(resolve_key("62").is_err());
        assert!(resolve_key("00").is_err());
    }

    #[test]
    fn mm_and_hex16_validation() {
        assert_eq!(check_mm(0.1).unwrap(), 1);
        assert_eq!(check_mm(4.0).unwrap(), 40);
        assert!(check_mm(0.0).is_err());
        assert!(check_mm(4.1).is_err());
        assert!(check_mm(f32::NAN).is_err());
        assert!(check_mm(f32::INFINITY).is_err());

        assert_eq!(check_qt_mm(0.0).unwrap(), 0);
        assert_eq!(check_qt_mm(4.0).unwrap(), 40);
        assert!(check_qt_mm(-0.1).is_err());
        assert!(check_qt_mm(4.1).is_err());
        assert!(check_qt_mm(f32::NAN).is_err());

        assert_eq!(parse_hex16("0x0416").unwrap(), 0x0416);
        assert_eq!(parse_hex16("0X7372").unwrap(), 0x7372);
        assert_eq!(parse_hex16(" 0416 ").unwrap(), 0x0416);
        assert!(parse_hex16("0xZZZZ").is_err());
    }

    #[test]
    fn resolve_qt_preserves_separate_qt_and_rejects_when_rt_off() {
        let sep_rt = KeyRecord::new(2, 2, true, 2, 3);
        assert_eq!(resolve_qt(sep_rt, true, Some(0.4), None).unwrap(), (4, 3));
        assert_eq!(resolve_qt(sep_rt, true, None, Some(0.5)).unwrap(), (2, 5));

        let linked_rt = KeyRecord::new(2, 2, true, 2, 2);
        assert_eq!(resolve_qt(linked_rt, true, Some(0.4), None).unwrap(), (4, 4));

        let esc_zero = KeyRecord::new(20, 20, true, 0, 0);
        assert_eq!(resolve_qt(esc_zero, true, None, None).unwrap(), (0, 0));

        let normal = KeyRecord::normal(20, 20);
        assert_eq!(resolve_qt(normal, true, None, None).unwrap(), (1, 1));
        assert_eq!(resolve_qt(normal, false, None, None).unwrap(), (0, 0));
        assert!(resolve_qt(normal, false, Some(0.2), None).is_err());
        assert!(resolve_qt(normal, false, None, Some(0.2)).is_err());
    }
}
