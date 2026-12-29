//! Loudness numbers from WASAPI peak meters (`IAudioMeterInformation`). Only
//! meters are read: no capture or loopback stream is opened and no audio sample
//! is ever seen. Used from the media worker thread, which initialised COM.
#![allow(unsafe_code)]

use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, HANDLE};
use windows::Win32::Media::Audio::Endpoints::{IAudioEndpointVolume, IAudioMeterInformation};
use windows::Win32::Media::Audio::{
    DEVICE_STATE_ACTIVE, IAudioSessionControl2, IAudioSessionManager2, IMMDevice,
    IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator, eMultimedia, eRender,
};
use windows::Win32::Storage::Packaging::Appx::GetPackageFamilyName;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::core::{Interface, PWSTR};

use super::media_levels::{loudness, process_matches};

/// Meters are looked up again after this long, which picks up a new default
/// device and audio sessions that started or ended.
const REFRESH: Duration = Duration::from_secs(2);

/// Where the numbers come from.
enum Source {
    /// The audio sessions of the playing app, unaffected by system volume.
    Sessions(Vec<(IAudioMeterInformation, ISimpleAudioVolume)>),
    /// The default output's meter: everything that plays on it.
    Endpoint(IAudioMeterInformation, IAudioEndpointVolume),
    /// No usable output.
    None,
}

/// Cached meters for one player.
#[derive(Default)]
pub(super) struct Meter {
    cached: Option<(String, Instant, Source)>,
}

impl Meter {
    /// The loudness now, 0..=100. None when there is no output or the sound is
    /// silent only because it is muted.
    pub(super) fn level(&mut self, app_id: &str) -> Option<u8> {
        let stale = self
            .cached
            .as_ref()
            .is_none_or(|(app, at, _)| app != app_id || at.elapsed() >= REFRESH);
        if stale {
            self.cached = Some((app_id.to_string(), Instant::now(), source(app_id)));
        }
        let (_, _, source) = self.cached.as_ref()?;
        let read = read(source);
        if read.is_none() && !matches!(source, Source::None) {
            // A device or session went away: look again next time.
            self.cached = None;
        }
        let (peak, muted) = read?;
        (peak > 0.0 || !muted).then(|| loudness(peak))
    }
}

/// `(peak, muted)`; the loudest of several sessions.
fn read(source: &Source) -> Option<(f32, bool)> {
    // SAFETY: COM calls on the thread that created these interfaces.
    unsafe {
        match source {
            Source::Sessions(sessions) => {
                let mut peak = None::<f32>;
                let mut muted = true;
                for (meter, volume) in sessions {
                    let Ok(value) = meter.GetPeakValue() else {
                        continue;
                    };
                    peak = Some(peak.map_or(value, |peak| peak.max(value)));
                    muted &= volume.GetMute().is_ok_and(|mute| mute.as_bool())
                        || volume.GetMasterVolume().is_ok_and(|level| level <= 0.0);
                }
                Some((peak?, muted))
            }
            Source::Endpoint(meter, volume) => Some((
                meter.GetPeakValue().ok()?,
                volume.GetMute().is_ok_and(|mute| mute.as_bool())
                    || volume
                        .GetMasterVolumeLevelScalar()
                        .is_ok_and(|level| level <= 0.0),
            )),
            Source::None => None,
        }
    }
}

/// The player's sessions on any active output, else the default output.
fn source(app_id: &str) -> Source {
    // SAFETY: plain COM object creation on the initialised worker thread.
    let devices: Option<IMMDeviceEnumerator> =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok() };
    let Some(devices) = devices else {
        return Source::None;
    };
    let sessions = sessions(&devices, app_id);
    if !sessions.is_empty() {
        return Source::Sessions(sessions);
    }
    // SAFETY: COM calls on the initialised worker thread.
    unsafe {
        let Ok(device) = devices.GetDefaultAudioEndpoint(eRender, eMultimedia) else {
            return Source::None;
        };
        match (
            device.Activate::<IAudioMeterInformation>(CLSCTX_ALL, None),
            device.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None),
        ) {
            (Ok(meter), Ok(volume)) => Source::Endpoint(meter, volume),
            _ => Source::None,
        }
    }
}

fn sessions(
    devices: &IMMDeviceEnumerator,
    app_id: &str,
) -> Vec<(IAudioMeterInformation, ISimpleAudioVolume)> {
    let mut found = Vec::new();
    // SAFETY: COM calls on the initialised worker thread.
    unsafe {
        let Ok(outputs) = devices.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) else {
            return found;
        };
        for index in 0..outputs.GetCount().unwrap_or(0) {
            if let Ok(device) = outputs.Item(index) {
                device_sessions(&device, app_id, &mut found);
            }
        }
    }
    found
}

fn device_sessions(
    device: &IMMDevice,
    app_id: &str,
    found: &mut Vec<(IAudioMeterInformation, ISimpleAudioVolume)>,
) {
    // SAFETY: COM calls on the initialised worker thread.
    unsafe {
        let Ok(list) = device
            .Activate::<IAudioSessionManager2>(CLSCTX_ALL, None)
            .and_then(|manager| manager.GetSessionEnumerator())
        else {
            return;
        };
        for index in 0..list.GetCount().unwrap_or(0) {
            let Ok(control) = list.GetSession(index) else {
                continue;
            };
            let Ok(pid) = control
                .cast::<IAudioSessionControl2>()
                .and_then(|control| control.GetProcessId())
            else {
                continue;
            };
            if belongs(pid, app_id)
                && let (Ok(meter), Ok(volume)) = (
                    control.cast::<IAudioMeterInformation>(),
                    control.cast::<ISimpleAudioVolume>(),
                )
            {
                found.push((meter, volume));
            }
        }
    }
}

/// Whether process `pid` is part of the player `app_id`.
fn belongs(pid: u32, app_id: &str) -> bool {
    if pid == 0 {
        return false;
    }
    // SAFETY: a query-only handle, closed below.
    let Ok(process) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) })
    else {
        return false;
    };
    let matches = process_matches(app_id, &image(process), family(process).as_deref());
    // SAFETY: the handle was opened above and is not used again.
    let _ = unsafe { CloseHandle(process) };
    matches
}

fn image(process: HANDLE) -> String {
    let mut buffer = [0u16; 1024];
    let mut length = 1024u32;
    // SAFETY: the buffer holds `length` units.
    let done = unsafe {
        QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &raw mut length,
        )
    };
    let length = if done.is_ok() { length as usize } else { 0 };
    String::from_utf16_lossy(&buffer[..length.min(buffer.len())])
}

/// The package family of a packaged app's process.
fn family(process: HANDLE) -> Option<String> {
    let mut buffer = [0u16; 256];
    let mut length = 256u32;
    // SAFETY: the buffer holds `length` units.
    let status =
        unsafe { GetPackageFamilyName(process, &raw mut length, Some(PWSTR(buffer.as_mut_ptr()))) };
    if status != ERROR_SUCCESS {
        return None;
    }
    // The length includes the terminating zero.
    let length = (length as usize).saturating_sub(1).min(buffer.len());
    Some(String::from_utf16_lossy(&buffer[..length]))
}
