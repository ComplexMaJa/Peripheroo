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

/// Auto-discover the vendor config interface (MI_02, usage page 0xFF1B).
/// Returns the device path or an error explaining what was found.
pub fn find_config_device() -> Result<String> {
    let devs = list_supported()?;
    let cfg = devs
        .iter()
        .find(|d| d.usage_page == 0xFF1B || d.interface == 2);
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
        self.dev
            .send_feature_report(data)
            .context("send_feature_report")?;
        Ok(())
    }

    /// Equivalent of HidD_GetFeature (witmodSdk HidReadBuff path).
    /// Returns Err on failure; use `try_get_feature` for sweeps.
    pub fn get_feature_report(&self, report_id: u8, len: usize) -> Result<Vec<u8>> {
        let mut buf = vec![0u8; len];
        buf[0] = report_id;
        let n = self
            .dev
            .get_feature_report(&mut buf)
            .context("get_feature_report")?;
        buf.truncate(n);
        Ok(buf)
    }

    /// Non-failing variant for read-only sweeps: Ok(None) on error/empty.
    pub fn try_get_feature(&self, report_id: u8, len: usize) -> Option<Vec<u8>> {
        let mut buf = vec![0u8; len];
        buf[0] = report_id;
        match self.dev.get_feature_report(&mut buf) {
            Ok(0) | Err(_) => None,
            Ok(n) => {
                buf.truncate(n);
                Some(buf)
            }
        }
    }

    pub fn write_output_report(&self, data: &[u8]) -> Result<usize> {
        Ok(self.dev.write(data).context("write")?)
    }

    pub fn read_input_report(&self, buf: &mut [u8]) -> Result<usize> {
        Ok(self.dev.read(buf).context("read")?)
    }

    pub fn read_timeout(&self, buf: &mut [u8], ms: i32) -> Result<usize> {
        Ok(self.dev.read_timeout(buf, ms).context("read_timeout")?)
    }

    pub fn device_info(&self) -> Result<(Option<String>, Option<String>, Option<String>)> {
        Ok((
            self.dev.get_manufacturer_string().context("manufacturer")?,
            self.dev.get_product_string().context("product")?,
            self.dev.get_serial_number_string().context("serial")?,
        ))
    }
}
