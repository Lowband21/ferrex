//! SDL owns the exported window and all access to it is on the UI thread.
//! A decoder needs only a copy of the opaque name, never a window pointer.
use super::{Error, ffi::Api};
use std::{
    cell::Cell,
    ffi::{CStr, c_char},
    fmt,
};

/// One exported SDL video plane. Create after the SDL window has been
/// shown, and keep it alive through the decoder's release.
pub struct Display {
    api: &'static Api,
    handle: *const c_char,
    name: String,
    shown: Cell<Option<((u32, u32), [i32; 4], usize)>>,
}
impl fmt::Debug for Display {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Display").finish_non_exhaustive()
    }
}

impl Display {
    /// Export a video window on the calling SDL thread.
    pub fn open() -> Result<Self, Error> {
        let api = Api::get()?;
        // SAFETY: SDL retains the returned identifier until fx_close.
        let handle = unsafe { (api.window)() };
        if handle.is_null() {
            return Err(Error::Window);
        }
        // SAFETY: A non-null SDL name is a terminated C string.
        let name = unsafe { CStr::from_ptr(handle) }
            .to_str()
            .unwrap_or_default()
            .to_owned();
        let display = Self {
            api,
            handle,
            name,
            shown: Cell::new(None),
        };
        if display.name.is_empty() {
            return Err(Error::Window);
        }
        Ok(display)
    }
    /// Copy the exported name. Its lifetime is bounded by this SDL display.
    pub fn endpoint(&self) -> super::Endpoint {
        super::Endpoint(self.name.clone())
    }

    /// Fit the coded picture inside an Iced slot on the 1080p UI plane.
    /// Apply it again on every Load, even if the size hasn't changed.
    pub fn place(
        &self,
        output: &super::Output,
        slot: [i32; 4],
    ) -> Result<(), Error> {
        let Some((key, size)) = output.plane() else {
            return Ok(());
        };
        if output.shared.id != self.name {
            return Err(Error::Window);
        }
        let rect = fit(size, slot).ok_or(Error::Window)?;
        let state = (size, rect, key);
        if self.shown.get() == Some(state) {
            return Ok(());
        }
        let [x, y, w, h] = rect;
        // SAFETY: owned, thread-local SDL window with a validated region.
        if unsafe {
            (self.api.place)(
                self.handle,
                size.0 as i32,
                size.1 as i32,
                x,
                y,
                w,
                h,
            )
        } != 1
        {
            return Err(Error::Window);
        }
        self.shown.set(Some(state));
        Ok(())
    }
}

fn fit(
    (width, height): (u32, u32),
    [x, y, w, h]: [i32; 4],
) -> Option<[i32; 4]> {
    if x < 0
        || y < 0
        || w <= 0
        || h <= 0
        || w > 1920
        || h > 1080
        || x > 1920 - w
        || y > 1080 - h
        || width == 0
        || height == 0
    {
        return None;
    }
    let scale = (w as f64 / width as f64).min(h as f64 / height as f64);
    let dw = (scale * width as f64).round().max(1.) as i32;
    let dh = (scale * height as f64).round().max(1.) as i32;
    Some([x + (w - dw) / 2, y + (h - dh) / 2, dw, dh])
}

impl Drop for Display {
    fn drop(&mut self) {
        // SAFETY: Display cannot move to another thread.
        unsafe { (self.api.close)(self.handle) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fit_handles_wide_and_tall_frames_and_refuses_invalid_bounds() {
        assert_eq!(
            fit((3840, 2160), [0, 0, 1920, 1080]),
            Some([0, 0, 1920, 1080])
        );
        assert_eq!(
            fit((1280, 960), [0, 0, 1920, 1080]),
            Some([240, 0, 1440, 1080])
        );
        assert_eq!(
            fit((1920, 800), [20, 20, 960, 540]),
            Some([20, 90, 960, 400])
        );
        assert_eq!(fit((0, 1), [0, 0, 1, 1]), None);
        assert_eq!(fit((1, 1), [i32::MAX, 0, i32::MAX, 1]), None);
    }
}
