//! USBPcap (.pcap, DLT 249) parser: find the keyboard by VID/PID in
//! control-transfer device descriptors, then list distinct interrupt
//! OUT payloads (candidate config reports) in order of appearance.

use anyhow::{bail, Context, Result};
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DevKey {
    pub bus: u16,
    pub dev: u16,
}

pub struct Packet<'a> {
    #[allow(dead_code)]
    pub ts_us: u64,
    pub endpoint: u8,
    pub transfer: u8,
    pub bus: u16,
    pub dev: u16,
    pub data: &'a [u8],
}

fn u16le(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}

fn u32le(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

pub struct Capture<'a> {
    pub packets: Vec<Packet<'a>>,
}

pub fn parse(buf: &[u8]) -> Result<Capture<'_>> {
    if buf.len() < 24 {
        bail!("too small for pcap header");
    }
    if u32le(buf, 0) != 0xA1B2C3D4 {
        bail!("bad pcap magic (need LE microsecond)");
    }
    if u16le(buf, 20) != 249 {
        bail!("not DLT_USBPCAP (need 249, got {})", u16le(buf, 20));
    }
    let mut packets = Vec::new();
    let mut o = 24usize;
    while o + 16 <= buf.len() {
        let ts_us = u32le(buf, o) as u64 * 1_000_000 + u32le(buf, o + 4) as u64;
        let incl = u32le(buf, o + 8) as usize;
        o += 16;
        if o + incl > buf.len() {
            break;
        }
        let p = &buf[o..o + incl];
        o += incl;
        if p.len() < 28 {
            continue;
        }
        let hlen = u16le(p, 0) as usize;
        if hlen > p.len() || hlen < 24 {
            continue;
        }
        // Empirical USBPcap v1 layout (validated: hlen + datalen == caplen):
        // bus@17, dev@19, endpoint@21, transfer@22, datalen@23.
        // NOTE: unaligned u32/u16 reads are fine via from_le_bytes.
        let datalen = u32le(p, 23) as usize;
        if hlen + datalen != p.len() {
            continue;
        }
        packets.push(Packet {
            ts_us,
            endpoint: p[21],
            transfer: p[22],
            bus: u16le(p, 17),
            dev: u16le(p, 19),
            data: &p[hlen..],
        });
    }
    Ok(Capture { packets })
}

pub const TRANSFER_INTERRUPT: u8 = 1;
pub const TRANSFER_CONTROL: u8 = 2;

/// (bus, dev) -> (vid, pid) from GET_DESCRIPTOR device responses.
pub fn devices(cap: &Capture) -> HashMap<DevKey, (u16, u16)> {
    let mut out = HashMap::new();
    for p in &cap.packets {
        if p.transfer != TRANSFER_CONTROL || p.data.len() < 18 {
            continue;
        }
        // USBPcap control stage carries setup + data; the device descriptor
        // appears as 12 01 .. .. .. .. .. .. vid_lo vid_hi pid_lo pid_hi.
        for w in p.data.windows(18) {
            if w[0] == 0x12 && w[1] == 0x01 {
                let vid = u16::from_le_bytes([w[8], w[9]]);
                let pid = u16::from_le_bytes([w[10], w[11]]);
                if vid != 0 {
                    out.insert(
                        DevKey { bus: p.bus, dev: p.dev },
                        (vid, pid),
                    );
                }
            }
        }
    }
    out
}

#[derive(Debug)]
pub struct OutReport {
    pub first_index: usize,
    pub count: usize,
    pub bytes: Vec<u8>,
}

/// Distinct interrupt-OUT payloads to one device, in first-seen order.
pub fn interrupt_out(cap: &Capture, target: DevKey) -> Vec<OutReport> {
    directed_out(cap, target, TRANSFER_INTERRUPT, false)
}

/// Distinct control-OUT payloads (e.g. HidD_SetFeature) to one device.
pub fn control_out(cap: &Capture, target: DevKey) -> Vec<OutReport> {
    directed_out(cap, target, TRANSFER_CONTROL, false)
}

fn directed_out(cap: &Capture, target: DevKey, xfer: u8, _in: bool) -> Vec<OutReport> {
    let mut order: Vec<Vec<u8>> = Vec::new();
    let mut table: HashMap<Vec<u8>, (usize, usize)> = HashMap::new();
    for (i, p) in cap.packets.iter().enumerate() {
        if p.transfer != xfer
            || p.endpoint & 0x80 != 0
            || p.bus != target.bus
            || p.dev != target.dev
            || p.data.is_empty()
        {
            continue;
        }
        let e = table
            .entry(p.data.to_vec())
            .or_insert_with(|| {
                order.push(p.data.to_vec());
                (i, 0)
            });
        e.1 += 1;
    }
    order
        .into_iter()
        .map(|b| {
            let (fi, c) = table[&b];
            OutReport { first_index: fi, count: c, bytes: b }
        })
        .collect()
}

pub fn read_file(path: &str) -> Result<Vec<u8>> {
    std::fs::read(path).with_context(|| format!("read {path}"))
}
