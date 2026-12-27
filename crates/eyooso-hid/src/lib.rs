//! HID transport replacing witmodSdk.dll HID layer.
//!
//! Observed (static strings, E-YOOSO install):
//! - witmodSdk dynamically loads hid.dll: HidD_SetFeature/GetFeature,
//!   HidP_GetCaps, CreateFileA/ReadFile/WriteFile, SetupDi* enumeration.
//! - E-YOOSO.exe calls CWitmodHid_OpenPath/Close/HidWriteBuff/HidReadBuff.
//! This crate exposes the same shape over `hidapi`.

use anyhow::{Context, Result};

/// Known VID/PID pairs from witmodSdk.dll `supportHidList`.
pub const SUPPORTED_DEVICES: &[(u16, u16, &str)] = &[
    (0x1FC9, 0xE8C7, "QN9080 Keyboard"),
    (0x1FC9, 0xE8D8, "QN9080 Dongle"),
    (0x4A4C, 0xE987, "JL Keyboard"),
    (0x4A4C, 0xE988, "JL Dongle"),
    (0x0416, 0x7372, "M484"),
    (0x1FC9, 0x0091, "S5516"),
    // 7186_AUSHERGB / 7153_AUSHERGB family enumerates under the M484 / JL
    // identities above; add exact VID/PID here once USBPcap confirms yours.
];

/// Known HID model names from witmodSdk.dll `hidInfoList`.
pub const KNOWN_MODELS: &[&str] = &["7153_AUSHERGB", "7186_AUSHERGB", "7153_AUSXHERGB"];

/// Most witmod feature reports observed in the wild are 64 bytes.
/// Confirm per-device with `eyooso probe`.
pub const DEFAULT_FEATURE_LEN: usize = 64;

pub struct DeviceInfo {
    pub vid: u16,
    pub pid: u16,
    pub path: String,
    pub manufacturer: Option<String>,
    pub product: Option<String>,
    pub serial: Option<String>,
    pub release: u16,
    pub interface: i32,
    pub usage_page: u16,
    pub usage: u16,
}

pub fn list_supported() -> Result<Vec<DeviceInfo>> {
    list_matching(SUPPORTED_DEVICES)
}

/// Enumerate all HID devices matching any `(vid, pid, _)` entry.
pub fn list_matching(pairs: &[(u16, u16, &str)]) -> Result<Vec<DeviceInfo>> {
    let api = hidapi::HidApi::new().context("HidApi::new")?;
    let mut out = Vec::new();
    for d in api.device_list() {
        if pairs
            .iter()
            .any(|(v, p, _)| *v == d.vendor_id() && *p == d.product_id())
        {
            out.push(DeviceInfo {
                vid: d.vendor_id(),
                pid: d.product_id(),
                path: d.path().to_string_lossy().into_owned(),
                manufacturer: d.manufacturer_string().map(|s| s.to_owned()),
                product: d.product_string().map(|s| s.to_owned()),
                serial: d.serial_number().map(|s| s.to_owned()),
                release: d.release_number(),
                interface: d.interface_number(),
                usage_page: d.usage_page(),
                usage: d.usage(),
            });
        }
    }
    Ok(out)
}

/// Auto-discover the vendor config interface (preferring usage page 0xFF1B,
/// falling back to MI_02). Returns the device path or an error explaining what
/// was found.
pub fn find_config_device() -> Result<String> {
    let devs = list_supported()?;
    find_config_device_in(&devs)
}

fn find_config_device_in(devs: &[DeviceInfo]) -> Result<String> {
    let cfg = devs
        .iter()
        .find(|d| d.usage_page == 0xFF1B)
        .or_else(|| devs.iter().find(|d| d.interface == 2));
    match cfg {
        Some(d) => Ok(d.path.clone()),
        None => {
            let found: Vec<String> = devs
                .iter()
                .map(|d| format!("if={} up={:04X}:{:04X}", d.interface, d.usage_page, d.usage))
                .collect();
            if found.is_empty() {
                anyhow::bail!("no E-YOOSO keyboard found (is it plugged in?)");
            }
            anyhow::bail!(
                "no config interface (MI_02/FF1B) found; interfaces: {}",
                found.join(", ")
            )
        }
    }
}

fn alloc_feature_buf(report_id: u8, len: usize) -> Result<Vec<u8>> {
    if len == 0 {
        anyhow::bail!("get_feature_report: length must be > 0 (id=0x{report_id:02X})");
    }
    let mut buf = vec![0u8; len];
    buf[0] = report_id;
    Ok(buf)
}

pub struct OpenDevice {
    dev: hidapi::HidDevice,
}

impl OpenDevice {
    pub fn open_path(path: &str) -> Result<Self> {
        use std::ffi::CString;
        let api = hidapi::HidApi::new().context("HidApi::new")?;
        let c = CString::new(path).context("path contains nul")?;
        let dev = api
            .open_path(&c)
            .with_context(|| format!("open_path {path}"))?;
        Ok(Self { dev })
    }

    /// Mirrors CWitmodHid_SetNonblocking.
    pub fn set_nonblocking(&self, on: bool) -> Result<()> {
        self.dev
            .set_blocking_mode(!on)
            .context("set_blocking_mode")?;
        Ok(())
    }

    /// Equivalent of HidD_SetFeature (witmodSdk HidWriteBuff path).
    pub fn send_feature_report(&self, data: &[u8]) -> Result<()> {
        if data.is_empty() {
            anyhow::bail!("send_feature_report: empty buffer");
        }
        let id = data[0];
        let len = data.len();
        self.dev
            .send_feature_report(data)
            .with_context(|| format!("send_feature_report id=0x{id:02X} len={len}"))?;
        Ok(())
    }

    /// Equivalent of HidD_GetFeature (witmodSdk HidReadBuff path).
    /// Returns Err on failure; use `try_get_feature` for sweeps.
    pub fn get_feature_report(&self, report_id: u8, len: usize) -> Result<Vec<u8>> {
        let mut buf = alloc_feature_buf(report_id, len)?;
        let n = self
            .dev
            .get_feature_report(&mut buf)
            .with_context(|| format!("get_feature_report id=0x{report_id:02X} len={len}"))?;
        buf.truncate(n);
        Ok(buf)
    }

    /// Non-failing variant for read-only sweeps: None on error/empty/len==0.
    pub fn try_get_feature(&self, report_id: u8, len: usize) -> Option<Vec<u8>> {
        let mut buf = alloc_feature_buf(report_id, len).ok()?;
        match self.dev.get_feature_report(&mut buf) {
            Ok(0) | Err(_) => None,
            Ok(n) => {
                buf.truncate(n);
                Some(buf)
            }
        }
    }

    pub fn write_output_report(&self, data: &[u8]) -> Result<usize> {
        if data.is_empty() {
            anyhow::bail!("write_output_report: empty buffer");
        }
        let id = data[0];
        let len = data.len();
        self.dev
            .write(data)
            .with_context(|| format!("write id=0x{id:02X} len={len}"))
    }

    pub fn read_input_report(&self, buf: &mut [u8]) -> Result<usize> {
        if buf.is_empty() {
            anyhow::bail!("read_input_report: empty buffer");
        }
        self.dev.read(buf).context("read")
    }

    pub fn read_timeout(&self, buf: &mut [u8], ms: i32) -> Result<usize> {
        if buf.is_empty() {
            anyhow::bail!("read_timeout: empty buffer");
        }
        self.dev.read_timeout(buf, ms).context("read_timeout")
    }

    pub fn device_info(&self) -> Result<(Option<String>, Option<String>, Option<String>)> {
        Ok((
            self.dev.get_manufacturer_string().context("manufacturer")?,
            self.dev.get_product_string().context("product")?,
            self.dev.get_serial_number_string().context("serial")?,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_dev(path: &str, interface: i32, usage_page: u16, usage: u16) -> DeviceInfo {
        DeviceInfo {
            vid: 0x0416,
            pid: 0x7372,
            path: path.to_string(),
            manufacturer: None,
            product: None,
            serial: None,
            release: 0,
            interface,
            usage_page,
            usage,
        }
    }

    #[test]
    fn alloc_feature_buf_rejects_zero_and_sets_report_id() {
        assert!(alloc_feature_buf(0x09, 0).is_err());
        let b = alloc_feature_buf(0x09, 520).unwrap();
        assert_eq!(b.len(), 520);
        assert_eq!(b[0], 0x09);
        assert!(b[1..].iter().all(|&x| x == 0));
    }

    #[test]
    fn find_config_device_in_prefers_ff1b_then_if2() {
        let err_empty = find_config_device_in(&[]).unwrap_err();
        assert!(format!("{err_empty:#}").contains("no E-YOOSO"));

        let devs = vec![
            mk_dev("if2-other", 2, 0x0001, 0x0006),
            mk_dev("if3-ff1b", 3, 0xFF1B, 0x0091),
        ];
        assert_eq!(find_config_device_in(&devs).unwrap(), "if3-ff1b");

        let fallback = vec![
            mk_dev("if0-kbd", 0, 0x0001, 0x0006),
            mk_dev("if2-fb", 2, 0xFF00, 0x0001),
        ];
        assert_eq!(find_config_device_in(&fallback).unwrap(), "if2-fb");

        let none = vec![mk_dev("if0-kbd", 0, 0x0001, 0x0006)];
        assert!(format!("{:#}", find_config_device_in(&none).unwrap_err()).contains("FF1B"));
    }
}
