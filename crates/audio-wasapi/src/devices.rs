use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use windows::core::HSTRING;
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::{
    eConsole, eMultimedia, eRender, IAudioClient3, IMMDevice, IMMDeviceEnumerator,
    MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoTaskMemFree, CLSCTX_ALL, STGM_READ,
};

use crate::com::ComGuard;
use crate::format::MixFormat;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioDeviceInfo {
    pub id: String,
    pub name: String,
    pub is_default_console: bool,
    pub is_default_multimedia: bool,
    pub sample_rate: u32,
    pub channels: u16,
    pub bits_per_sample: u16,
    pub default_period_ms: f64,
    pub min_period_ms: f64,
    pub default_period_frames: u32,
    pub min_period_frames: u32,
    pub fundamental_period_frames: u32,
}

impl AudioDeviceInfo {
    pub fn display_label(&self) -> String {
        let mut tags = Vec::new();
        if self.is_default_console {
            tags.push("系统默认");
        }
        let tag_str = if tags.is_empty() {
            String::new()
        } else {
            format!("[{}] ", tags.join("/"))
        };
        format!(
            "{}{} ({}Hz {}ch, 最小周期 {:.2}ms)",
            tag_str, self.name, self.sample_rate, self.channels, self.min_period_ms
        )
    }
}

pub fn create_enumerator() -> Result<IMMDeviceEnumerator> {
    let enumerator: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
            .context("Failed to create MMDeviceEnumerator")?;
    Ok(enumerator)
}

pub fn open_device_by_id(id: &str) -> Result<IMMDevice> {
    let enumerator = create_enumerator()?;
    let h_id = HSTRING::from(id);
    let device = unsafe { enumerator.GetDevice(&h_id) }
        .with_context(|| format!("Failed to open audio device id={id}"))?;
    Ok(device)
}

fn get_device_id(dev: &IMMDevice) -> Result<String> {
    unsafe {
        let pwstr = dev.GetId().context("IMMDevice::GetId failed")?;
        let s = pwstr.to_string().unwrap_or_default();
        CoTaskMemFree(Some(pwstr.0 as *const _));
        Ok(s)
    }
}

fn get_device_name(dev: &IMMDevice) -> String {
    unsafe {
        let Ok(store) = dev.OpenPropertyStore(STGM_READ) else {
            return "Unknown Audio Device".to_string();
        };
        let Ok(prop) = store.GetValue(&PKEY_Device_FriendlyName) else {
            return "Unknown Audio Device".to_string();
        };
        prop.to_string()
    }
}

/// Lists all active Windows playback (`eRender`) endpoints along with their mix format
/// and `IAudioClient3` hardware minimum low-latency engine period.
pub fn list_output_devices() -> Result<Vec<AudioDeviceInfo>> {
    let _com = ComGuard::init_mta()?;
    let enumerator = create_enumerator()?;

    let default_console_id = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }
        .ok()
        .and_then(|d| get_device_id(&d).ok())
        .unwrap_or_default();

    let default_multimedia_id =
        unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia) }
            .ok()
            .and_then(|d| get_device_id(&d).ok())
            .unwrap_or_default();

    let collection = unsafe { enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) }
        .context("EnumAudioEndpoints failed")?;
    let count = unsafe { collection.GetCount() }.context("GetCount failed")?;

    let mut devices = Vec::with_capacity(count as usize);

    for i in 0..count {
        let Ok(dev) = (unsafe { collection.Item(i) }) else {
            continue;
        };
        let Ok(id) = get_device_id(&dev) else {
            continue;
        };
        let name = get_device_name(&dev);

        let (
            sample_rate,
            channels,
            bits_per_sample,
            default_period_frames,
            fundamental_period_frames,
            min_period_frames,
        ) = query_device_caps(&dev).unwrap_or((48000, 2, 32, 480, 480, 480));

        let sr_f = sample_rate.max(1) as f64;
        let default_period_ms = (default_period_frames as f64) * 1000.0 / sr_f;
        let min_period_ms = (min_period_frames as f64) * 1000.0 / sr_f;

        devices.push(AudioDeviceInfo {
            is_default_console: id == default_console_id,
            is_default_multimedia: id == default_multimedia_id,
            id,
            name,
            sample_rate,
            channels,
            bits_per_sample,
            default_period_ms,
            min_period_ms,
            default_period_frames,
            min_period_frames,
            fundamental_period_frames,
        });
    }

    // Sort default console device first, then alphabetically.
    devices.sort_by(|a, b| {
        b.is_default_console
            .cmp(&a.is_default_console)
            .then_with(|| a.name.cmp(&b.name))
    });

    Ok(devices)
}

fn query_device_caps(dev: &IMMDevice) -> Result<(u32, u16, u16, u32, u32, u32)> {
    unsafe {
        let client: IAudioClient3 = dev
            .Activate(CLSCTX_ALL, None)
            .context("Activate IAudioClient3 failed")?;
        let mix = MixFormat::get(&client).context("GetMixFormat failed")?;
        let parsed = mix.parse()?;

        let mut default_period = 0u32;
        let mut fundamental_period = 0u32;
        let mut min_period = 0u32;
        let mut max_period = 0u32;

        let period_res = client.GetSharedModeEnginePeriod(
            mix.as_ptr(),
            &mut default_period,
            &mut fundamental_period,
            &mut min_period,
            &mut max_period,
        );

        if period_res.is_err() || min_period == 0 {
            let fallback = (parsed.sample_rate / 100).max(1); // 10ms fallback
            return Ok((
                parsed.sample_rate,
                parsed.channels,
                parsed.bits_per_sample,
                fallback,
                fallback,
                fallback,
            ));
        }

        Ok((
            parsed.sample_rate,
            parsed.channels,
            parsed.bits_per_sample,
            default_period,
            fundamental_period,
            min_period,
        ))
    }
}
