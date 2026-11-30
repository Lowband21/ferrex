//! WASAPI shared-output mix format, rather than the device's advertised maximum.

use super::{AudioOutputLayout, sane_channels};
use ::windows::Win32::{
    Media::Audio::{
        IAudioClient, IMMDeviceEnumerator, MMDeviceEnumerator, eMultimedia,
        eRender,
    },
    System::Com::{
        CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
        CoTaskMemFree, CoUninitialize,
    },
};

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe {
            CoUninitialize();
        }
    }
}

pub(super) fn probe() -> Option<AudioOutputLayout> {
    // This probe owns a fresh worker thread, so it owns the matching COM lifetime.
    // The endpoint and client are released before Apartment uninitializes COM.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok().ok()?;
        let _apartment = Apartment;
        let devices: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let device =
            devices.GetDefaultAudioEndpoint(eRender, eMultimedia).ok()?;
        let route_id = device.GetId().ok().and_then(|id| {
            let value = id.to_string().ok();
            CoTaskMemFree(Some(id.0.cast()));
            value
        });
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None).ok()?;
        let format = client.GetMixFormat().ok()?;
        if format.is_null() {
            return None;
        }
        let channels = sane_channels(u32::from((*format).nChannels));
        CoTaskMemFree(Some(format.cast()));
        Some(AudioOutputLayout { channels, route_id })
    }
}
