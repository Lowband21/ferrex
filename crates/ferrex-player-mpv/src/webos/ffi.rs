//! C bridge to the system decoder. The only library path is relative to
//! the running binary. The SDL functions stay on the window thread.
use super::{Error, events::report};
use libloading::Library;
use std::{
    ffi::{CStr, CString, c_char, c_int, c_void},
    sync::OnceLock,
};

type Report = extern "C" fn(c_int, i64, *const c_char, *mut c_void);
type Handle = *mut c_void;
pub(super) struct Api {
    pub window: unsafe extern "C" fn() -> *const c_char,
    pub place: unsafe extern "C" fn(
        *const c_char,
        c_int,
        c_int,
        c_int,
        c_int,
        c_int,
        c_int,
    ) -> c_int,
    pub close: unsafe extern "C" fn(*const c_char),
    limits: unsafe extern "C" fn(*const c_char, *mut i32) -> c_int,
    create: unsafe extern "C" fn() -> Handle,
    load: unsafe extern "C" fn(
        Handle,
        *const c_char,
        Report,
        *mut c_void,
    ) -> c_int,
    hdr: unsafe extern "C" fn(Handle, *const c_char) -> c_int,
    control: unsafe extern "C" fn(Handle, c_int) -> c_int,
    feed: unsafe extern "C" fn(Handle, *const c_char, *mut u8, usize) -> c_int,
    position: unsafe extern "C" fn(Handle) -> i64,
    free: unsafe extern "C" fn(Handle),
    _image: Library,
}

impl Api {
    pub fn get() -> Result<&'static Self, Error> {
        // LG can have callbacks in flight after Unload. Keep the image in
        // the process and route callbacks through a revocable numeric key.
        static API: OnceLock<Result<Api, Error>> = OnceLock::new();
        API.get_or_init(|| Self::open().map_err(|_| Error::Library))
            .as_ref()
            .map_err(|e| *e)
    }

    pub(super) fn limits(&self, codec: &CStr) -> Option<[u32; 3]> {
        let mut size = [0i32; 3];
        // SAFETY: name is terminated. The bridge writes three integers
        // synchronously. A missing table is different from a refused codec.
        let status =
            unsafe { (self.limits)(codec.as_ptr(), size.as_mut_ptr()) };
        match status {
            1 if size.iter().all(|n| *n > 0) => Some(size.map(|n| n as u32)),
            0 => Some([0; 3]),
            _ => None,
        }
    }

    fn open() -> Result<Self, Box<dyn std::error::Error>> {
        let mut path = std::env::current_exe()?;
        path.pop();
        path.push("lib/libferrex-webos.so");
        // SAFETY: only load the packaged sibling. These symbols are the
        // extern "C" declarations in nix/webos/bridge.cpp and the library
        // outlives every function pointer copied here.
        unsafe {
            let image = Library::new(path)?;
            Ok(Self {
                window: *image.get(b"fx_window\0")?,
                place: *image.get(b"fx_place\0")?,
                close: *image.get(b"fx_close\0")?,
                limits: *image.get(b"fx_limits\0")?,
                create: *image.get(b"fx_new\0")?,
                load: *image.get(b"fx_load\0")?,
                hdr: *image.get(b"fx_hdr\0")?,
                control: *image.get(b"fx_control\0")?,
                feed: *image.get(b"fx_feed\0")?,
                position: *image.get(b"fx_position\0")?,
                free: *image.get(b"fx_free\0")?,
                _image: image,
            })
        }
    }
}

#[repr(i32)]
pub(super) enum Control {
    Foreground = 1,
    Play,
    Pause,
    Eos,
    Background,
    Unload,
}

pub(super) struct Player {
    api: &'static Api,
    handle: Handle,
}
impl Player {
    pub fn new() -> Result<Self, Error> {
        let api = Api::get()?;
        // SAFETY: constructor has no arguments and returns a uniquely owned player.
        let handle = unsafe { (api.create)() };
        if handle.is_null() {
            return Err(Error::Library);
        }
        Ok(Self { api, handle })
    }
    pub fn load(&mut self, payload: &CStr, key: usize) -> bool {
        // SAFETY: no Rust reference crosses the callback boundary. The
        // library only echoes key and must never dereference it.
        unsafe {
            (self.api.load)(
                self.handle,
                payload.as_ptr(),
                report,
                std::ptr::without_provenance_mut(key),
            ) == 1
        }
    }
    pub fn hdr(&mut self, metadata: &CStr) -> bool {
        // SAFETY: just like Load, the synchronous call borrows a terminated
        // JSON string. Only the decoder's owner can invoke it.
        unsafe { (self.api.hdr)(self.handle, metadata.as_ptr()) == 1 }
    }
    pub fn control(&mut self, command: Control) -> bool {
        // SAFETY: all access to the live handle is serialized by its owner.
        unsafe { (self.api.control)(self.handle, command as c_int) == 1 }
    }
    pub fn position(&mut self) -> i64 {
        // SAFETY: see control().
        unsafe { (self.api.position)(self.handle) }
    }
    pub fn feed(
        &mut self,
        message: CString,
    ) -> Result<super::wire::Reply, Error> {
        let mut reply = [0u8; 512];
        // SAFETY: message and reply are live for Feed. The worker retains
        // the packet referenced in message through consumption or Unload.
        let count = unsafe {
            (self.api.feed)(
                self.handle,
                message.as_ptr(),
                reply.as_mut_ptr(),
                reply.len(),
            )
        };
        reply
            .get(..count as usize)
            .and_then(super::wire::reply)
            .ok_or(Error::Feed)
    }
}
impl Drop for Player {
    fn drop(&mut self) {
        // SAFETY: unique handle. The owner prevents destruction while
        // waiting for an asynchronous release.
        unsafe { (self.api.free)(self.handle) }
    }
}
