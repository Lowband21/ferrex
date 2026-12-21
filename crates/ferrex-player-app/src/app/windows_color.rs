//! Display feedback for Ferrex's window on Windows.
//!
//! Windows reports whether a display is in HDR mode through its DXGI output
//! (`IDXGIOutput6::GetDesc1`: colour space and luminance) and the white level
//! it gives SDR content there (`DisplayConfigGetDeviceInfo`). DWM composites
//! an fp16 scRGB swapchain on such a display, where 1.0 is 80 nits. Keep the
//! UI and diffuse white at Windows' SDR white, so the controls match the
//! desktop, and tone map highlights to the display's reported peak.
//!
//! The decisions are plain functions, built and tested on every platform; the
//! session that reads them from Windows is built for Windows alone.
#[cfg(target_os = "windows")]
use std::time::{Duration, Instant};

#[cfg(target_os = "windows")]
use windows::Win32::Devices::Display::{
    DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL,
    DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
    DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_MODE_INFO,
    DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SDR_WHITE_LEVEL,
    DISPLAYCONFIG_SOURCE_DEVICE_NAME, DisplayConfigGetDeviceInfo,
    GetDisplayConfigBufferSizes, QDC_ONLY_ACTIVE_PATHS, QueryDisplayConfig,
};
#[cfg(target_os = "windows")]
use windows::Win32::Foundation::{ERROR_SUCCESS, HWND};
#[cfg(target_os = "windows")]
use windows::Win32::Graphics::Dxgi::Common::DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020;
#[cfg(target_os = "windows")]
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_OUTPUT_DESC1, IDXGIFactory1, IDXGIOutput6,
};
#[cfg(target_os = "windows")]
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MONITORINFOEXW, MonitorFromWindow,
};
#[cfg(target_os = "windows")]
use windows::core::Interface as _;

use super::output_color::OutputColorTarget;

/// scRGB's 1.0, and Windows' default SDR white level.
const SCRGB_WHITE: f32 = 80.0;
/// A peak for an HDR display whose EDID reports none: the common HDR10
/// mastering level. mpv tone maps to it; the display maps the rest.
const UNREPORTED_PEAK: f32 = 1000.0;
#[cfg(target_os = "windows")]
const SAMPLE_INTERVAL: Duration = Duration::from_millis(250);

/// What Windows reports for the display that holds the window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct DisplayReport {
    /// The display is in HDR mode (its output's colour space is HDR10).
    pub(super) hdr_mode: bool,
    /// The white level Windows composites SDR content at, in nits.
    pub(super) sdr_white_nits: Option<f32>,
    /// The display's peak luminance, as its EDID reports it, in nits.
    pub(super) max_luminance: f32,
}

#[cfg(target_os = "windows")]
pub(super) struct WindowsColorSession {
    hwnd: isize,
    monitor: Option<isize>,
    factory: Option<IDXGIFactory1>,
    report: Option<DisplayReport>,
    hdr_video: bool,
    last: OutputColorTarget,
    last_sample: Option<Instant>,
}

#[cfg(target_os = "windows")]
impl WindowsColorSession {
    pub(super) fn new(hwnd: isize) -> Self {
        Self {
            hwnd,
            monitor: None,
            factory: None,
            report: None,
            hdr_video: false,
            last: OutputColorTarget::unknown(),
            last_sample: None,
        }
    }

    pub(super) fn poll(
        &mut self,
        hdr_video: bool,
    ) -> Option<OutputColorTarget> {
        let now = Instant::now();
        // SAFETY: the window handle identifies Ferrex's live window; the call
        // only reads which monitor holds it.
        let monitor = unsafe {
            MonitorFromWindow(
                HWND(self.hwnd as *mut _),
                MONITOR_DEFAULTTONEAREST,
            )
        };
        let monitor = (!monitor.is_invalid()).then_some(monitor.0 as isize);
        // Never throttle a move to another monitor or a change of video.
        let changed = monitor != self.monitor || hdr_video != self.hdr_video;
        if !changed
            && self
                .last_sample
                .is_some_and(|last| now.duration_since(last) < SAMPLE_INTERVAL)
        {
            return None;
        }
        self.last_sample = Some(now);
        self.monitor = monitor;
        self.hdr_video = hdr_video;

        let report = monitor.and_then(|monitor| self.read(monitor));
        if changed || report != self.report {
            match report {
                Some(report) => log::info!(
                    "FERREX_COLOR event=windows_display monitor=0x{:x} hdr_mode={} sdr_white_nits={:?} max_luminance={} hdr_video={hdr_video}",
                    monitor.unwrap_or_default(),
                    report.hdr_mode,
                    report.sdr_white_nits,
                    report.max_luminance,
                ),
                None => log::info!(
                    "FERREX_COLOR event=windows_display monitor={monitor:?} unknown=true hdr_video={hdr_video}"
                ),
            }
        }
        self.report = report;

        let mut target = report
            .map_or_else(OutputColorTarget::unknown, |report| {
                output_for_display(report, hdr_video)
            });
        target.identity = monitor.map(|monitor| monitor as u64);
        target.generation = self.last.generation;
        if !changed && self.last == target {
            return None;
        }
        target.generation = target.generation.wrapping_add(1);
        self.last = target;
        Some(target)
    }

    fn read(&mut self, monitor: isize) -> Option<DisplayReport> {
        let monitor = HMONITOR(monitor as *mut _);
        let desc = self.output_desc(monitor)?;
        Some(DisplayReport {
            hdr_mode: desc.ColorSpace
                == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020,
            sdr_white_nits: sdr_white_level(monitor),
            max_luminance: desc.MaxLuminance,
        })
    }

    /// The DXGI output of `monitor`. A factory goes stale when displays,
    /// adapters or HDR modes change; make a new one then.
    fn output_desc(&mut self, monitor: HMONITOR) -> Option<DXGI_OUTPUT_DESC1> {
        // SAFETY: plain DXGI queries on objects this session owns.
        unsafe {
            if self
                .factory
                .as_ref()
                .is_none_or(|factory| !factory.IsCurrent().as_bool())
            {
                self.factory = CreateDXGIFactory1::<IDXGIFactory1>()
                    .inspect_err(|error| {
                        log::warn!("FERREX_COLOR event=dxgi_factory_failed error={error}")
                    })
                    .ok();
            }
            let factory = self.factory.as_ref()?;
            for adapter in
                (0..).map_while(|index| factory.EnumAdapters1(index).ok())
            {
                for output in
                    (0..).map_while(|index| adapter.EnumOutputs(index).ok())
                {
                    let Ok(output) = output.cast::<IDXGIOutput6>() else {
                        continue;
                    };
                    if let Ok(desc) = output.GetDesc1()
                        && desc.Monitor == monitor
                    {
                        return Some(desc);
                    }
                }
            }
        }
        None
    }
}

/// The SDR white level Windows applies on `monitor`, in nits.
#[cfg(target_os = "windows")]
fn sdr_white_level(monitor: HMONITOR) -> Option<f32> {
    let mut info = MONITORINFOEXW {
        monitorInfo: MONITORINFO {
            cbSize: size_of::<MONITORINFOEXW>() as u32,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: `info` is a MONITORINFOEXW whose size field says so; the
    // display-configuration calls fill buffers of the sizes they returned and
    // headers whose sizes and adapter identities name their own structures.
    unsafe {
        if !GetMonitorInfoW(monitor, &mut info.monitorInfo).as_bool() {
            return None;
        }
        let mut path_count = 0;
        let mut mode_count = 0;
        if GetDisplayConfigBufferSizes(
            QDC_ONLY_ACTIVE_PATHS,
            &mut path_count,
            &mut mode_count,
        ) != ERROR_SUCCESS
        {
            return None;
        }
        let mut paths =
            vec![DISPLAYCONFIG_PATH_INFO::default(); path_count as usize];
        let mut modes =
            vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count as usize];
        if QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
            &mut path_count,
            paths.as_mut_ptr(),
            &mut mode_count,
            modes.as_mut_ptr(),
            None,
        ) != ERROR_SUCCESS
        {
            return None;
        }
        paths.truncate(path_count as usize);
        for path in &paths {
            let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                    size: size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                    adapterId: path.sourceInfo.adapterId,
                    id: path.sourceInfo.id,
                },
                ..Default::default()
            };
            if DisplayConfigGetDeviceInfo(&mut source.header) != 0
                || !same_device(&source.viewGdiDeviceName, &info.szDevice)
            {
                continue;
            }
            let mut white = DISPLAYCONFIG_SDR_WHITE_LEVEL {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL,
                    size: size_of::<DISPLAYCONFIG_SDR_WHITE_LEVEL>() as u32,
                    adapterId: path.targetInfo.adapterId,
                    id: path.targetInfo.id,
                },
                ..Default::default()
            };
            if DisplayConfigGetDeviceInfo(&mut white.header) != 0 {
                return None;
            }
            return sdr_white_nits(white.SDRWhiteLevel);
        }
    }
    None
}

fn same_device(a: &[u16], b: &[u16]) -> bool {
    let trim = |name: &[u16]| {
        name.iter()
            .position(|&c| c == 0)
            .map_or(name.len(), |end| end)
    };
    a[..trim(a)] == b[..trim(b)]
}

/// `SDRWhiteLevel` is in thousandths of scRGB's 80 nits.
fn sdr_white_nits(level: u32) -> Option<f32> {
    let nits = level as f32 * SCRGB_WHITE / 1000.0;
    (SCRGB_WHITE..=10_000.0).contains(&nits).then_some(nits)
}

/// The output for a display and the content playing. Extended range only for
/// HDR video on a display in HDR mode with highlight range above SDR white.
pub(super) fn output_for_display(
    report: DisplayReport,
    hdr_video: bool,
) -> OutputColorTarget {
    let mut target = OutputColorTarget::unknown();
    target.known = true;
    if !report.hdr_mode || !hdr_video {
        return target;
    }
    let white = report.sdr_white_nits.unwrap_or(SCRGB_WHITE);
    let peak = if report.max_luminance.is_finite() && report.max_luminance > 0.0
    {
        report.max_luminance.min(10_000.0)
    } else {
        UNREPORTED_PEAK
    };
    if peak <= white {
        return target;
    }
    target.hdr = true;
    target.reference_white_nits = white.floor();
    target.peak_nits = peak.floor();
    target.headroom = target.peak_nits / target.reference_white_nits;
    target
}

#[cfg(test)]
mod tests {
    use super::*;

    fn display(hdr_mode: bool, white: Option<f32>, peak: f32) -> DisplayReport {
        DisplayReport {
            hdr_mode,
            sdr_white_nits: white,
            max_luminance: peak,
        }
    }

    #[test]
    fn sdr_displays_and_sdr_video_stay_sdr() {
        let sdr = output_for_display(display(false, None, 400.0), true);
        assert!(sdr.known && !sdr.hdr);
        assert_eq!(sdr.peak_nits, 80.0);
        let browsing =
            output_for_display(display(true, Some(200.0), 1000.0), false);
        assert!(browsing.known && !browsing.hdr);
    }

    #[test]
    fn hdr_video_on_an_hdr_display_uses_windows_white_and_the_reported_peak() {
        let target =
            output_for_display(display(true, Some(240.0), 1015.5), true);
        assert!(target.hdr);
        assert_eq!(target.reference_white_nits, 240.0);
        assert_eq!(target.peak_nits, 1015.0);
        assert!((target.headroom - 1015.0 / 240.0).abs() < 1e-4);
    }

    #[test]
    fn unreported_white_and_peak_take_documented_defaults() {
        let target = output_for_display(display(true, None, 0.0), true);
        assert!(target.hdr);
        assert_eq!(target.reference_white_nits, 80.0);
        assert_eq!(target.peak_nits, 1000.0);
        let nan = output_for_display(display(true, None, f32::NAN), true);
        assert_eq!(nan.peak_nits, 1000.0);
    }

    #[test]
    fn a_peak_at_or_below_sdr_white_gives_no_highlight_range() {
        let target =
            output_for_display(display(true, Some(300.0), 300.0), true);
        assert!(target.known && !target.hdr);
    }

    #[test]
    fn sdr_white_level_converts_from_thousandths_of_80_nits() {
        assert_eq!(sdr_white_nits(1000), Some(80.0));
        assert_eq!(sdr_white_nits(2500), Some(200.0));
        assert_eq!(sdr_white_nits(0), None);
        assert_eq!(sdr_white_nits(u32::MAX), None);
    }

    #[test]
    fn gdi_device_names_compare_up_to_their_terminator() {
        let a: Vec<u16> = "\\\\.\\DISPLAY1\0\0junk".encode_utf16().collect();
        let b: Vec<u16> = "\\\\.\\DISPLAY1\0".encode_utf16().collect();
        let c: Vec<u16> = "\\\\.\\DISPLAY12\0".encode_utf16().collect();
        assert!(same_device(&a, &b));
        assert!(!same_device(&b, &c));
    }
}
