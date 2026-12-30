//! CoreAudio's default output and its configured preferred speaker layout.

use super::{AudioOutputLayout, sane_channels};
use std::ffi::c_void;
use std::ptr;

#[link(name = "MediaAccessibility", kind = "framework")]
unsafe extern "C" {
    fn MAAudibleMediaCopyPreferredCharacteristics() -> *const c_void;
    static MAMediaCharacteristicDescribesVideoForAccessibility: *const c_void;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFArrayGetCount(array: *const c_void) -> isize;
    fn CFArrayGetValueAtIndex(
        array: *const c_void,
        index: isize,
    ) -> *const c_void;
    fn CFEqual(a: *const c_void, b: *const c_void) -> u8;
    fn CFRelease(value: *const c_void);
}

pub(super) fn prefers_audio_description() -> bool {
    // SAFETY: Copy returns an owned CFArray of CFStrings. Borrow only its
    // in-range values and release the array after the last comparison.
    unsafe {
        let values = MAAudibleMediaCopyPreferredCharacteristics();
        if values.is_null() {
            return false;
        }
        let wanted = (0..CFArrayGetCount(values)).any(|i| {
            CFEqual(
                CFArrayGetValueAtIndex(values, i),
                MAMediaCharacteristicDescribesVideoForAccessibility,
            ) != 0
        });
        CFRelease(values);
        wanted
    }
}

#[repr(C)]
struct Address {
    selector: u32,
    scope: u32,
    element: u32,
}
#[link(name = "CoreAudio", kind = "framework")]
unsafe extern "C" {
    fn AudioObjectGetPropertyDataSize(
        object: u32,
        address: *const Address,
        qualifier_size: u32,
        qualifier: *const c_void,
        size: *mut u32,
    ) -> i32;
    fn AudioObjectGetPropertyData(
        object: u32,
        address: *const Address,
        qualifier_size: u32,
        qualifier: *const c_void,
        size: *mut u32,
        data: *mut c_void,
    ) -> i32;
}

pub(super) fn probe() -> Option<AudioOutputLayout> {
    unsafe {
        let default_address = Address {
            selector: u32::from_be_bytes(*b"dOut"),
            scope: u32::from_be_bytes(*b"glob"),
            element: 0,
        };
        let mut device = 0_u32;
        let mut size = 4;
        if AudioObjectGetPropertyData(
            1,
            &default_address,
            0,
            ptr::null(),
            &mut size,
            (&mut device as *mut u32).cast(),
        ) != 0
            || size != 4
            || device == 0
        {
            return None;
        }
        let layout_address = Address {
            selector: u32::from_be_bytes(*b"srnd"),
            scope: u32::from_be_bytes(*b"outp"),
            element: 0,
        };
        let mut size = 0;
        if AudioObjectGetPropertyDataSize(
            device,
            &layout_address,
            0,
            ptr::null(),
            &mut size,
        ) != 0
            || !(12..=65536).contains(&size)
            || size % 4 != 0
        {
            return None;
        }
        // u32 storage preserves the alignment of AudioChannelLayout's header.
        let mut data = vec![0_u32; (size / 4) as usize];
        if AudioObjectGetPropertyData(
            device,
            &layout_address,
            0,
            ptr::null(),
            &mut size,
            data.as_mut_ptr().cast(),
        ) != 0
            || size < 12
            || size as usize > data.len() * 4
        {
            return None;
        }
        let channels = layout_channels(data[0], data[1], data[2], size)?;
        Some(AudioOutputLayout {
            channels: Some(channels),
            route_id: Some(format!("coreaudio:{device}")),
        })
    }
}

fn layout_channels(
    tag: u32,
    bitmap: u32,
    descriptions: u32,
    bytes: u32,
) -> Option<u32> {
    let channels = match tag {
        0 if descriptions <= 64 && bytes >= 12 + descriptions * 20 => {
            descriptions
        }
        0 => return None,
        0x0001_0000 => bitmap.count_ones(),
        _ => tag & 0xffff,
    };
    sane_channels(channels)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_layout_representation_is_checked_before_counting() {
        assert_eq!(layout_channels(0, 0, 6, 132), Some(6));
        assert_eq!(layout_channels(0, 0, 6, 12), None);
        assert_eq!(layout_channels(0x0001_0000, 0x3f, 0, 12), Some(6));
        assert_eq!(layout_channels((121 << 16) | 6, 0, 0, 12), Some(6));
        assert_eq!(layout_channels(0, 0, u32::MAX, 12), None);
    }
}
