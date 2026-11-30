//! PulseAudio introspection also covers PipeWire's Pulse compatibility service.
//! Dynamically loading the installed client library avoids a helper executable.

use super::{AudioOutputLayout, sane_channels};
use libloading::Library;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::ptr;
use std::time::{Duration, Instant};

type Pointer = *mut c_void;
type ServerCallback = unsafe extern "C" fn(Pointer, *const ServerInfo, Pointer);
type SinkCallback =
    unsafe extern "C" fn(Pointer, *const SinkInfo, c_int, Pointer);

#[repr(C)]
#[derive(Clone, Copy)]
struct SampleSpec {
    format: c_int,
    rate: u32,
    channels: u8,
}
// Only the stable prefixes of the append-only libpulse information records are read.
#[repr(C)]
struct ServerInfo {
    user_name: *const c_char,
    host_name: *const c_char,
    server_version: *const c_char,
    server_name: *const c_char,
    sample_spec: SampleSpec,
    default_sink_name: *const c_char,
}
#[repr(C)]
struct SinkInfo {
    name: *const c_char,
    index: u32,
    description: *const c_char,
    sample_spec: SampleSpec,
}

struct Api {
    mainloop_new: unsafe extern "C" fn() -> Pointer,
    mainloop_free: unsafe extern "C" fn(Pointer),
    mainloop_get_api: unsafe extern "C" fn(Pointer) -> Pointer,
    mainloop_iterate: unsafe extern "C" fn(Pointer, c_int, *mut c_int) -> c_int,
    context_new: unsafe extern "C" fn(Pointer, *const c_char) -> Pointer,
    context_connect:
        unsafe extern "C" fn(Pointer, *const c_char, u32, Pointer) -> c_int,
    context_disconnect: unsafe extern "C" fn(Pointer),
    context_unref: unsafe extern "C" fn(Pointer),
    context_state: unsafe extern "C" fn(Pointer) -> c_int,
    server_info:
        unsafe extern "C" fn(Pointer, ServerCallback, Pointer) -> Pointer,
    sink_info: unsafe extern "C" fn(
        Pointer,
        *const c_char,
        SinkCallback,
        Pointer,
    ) -> Pointer,
    operation_state: unsafe extern "C" fn(Pointer) -> c_int,
    operation_cancel: unsafe extern "C" fn(Pointer),
    operation_unref: unsafe extern "C" fn(Pointer),
}

impl Api {
    unsafe fn load(library: &Library) -> Option<Self> {
        // Each symbol signature follows the stable libpulse C ABI. The library
        // outlives all function pointers, context operations and callbacks.
        unsafe {
            Some(Self {
                mainloop_new: *library.get(b"pa_mainloop_new\0").ok()?,
                mainloop_free: *library.get(b"pa_mainloop_free\0").ok()?,
                mainloop_get_api: *library
                    .get(b"pa_mainloop_get_api\0")
                    .ok()?,
                mainloop_iterate: *library
                    .get(b"pa_mainloop_iterate\0")
                    .ok()?,
                context_new: *library.get(b"pa_context_new\0").ok()?,
                context_connect: *library.get(b"pa_context_connect\0").ok()?,
                context_disconnect: *library
                    .get(b"pa_context_disconnect\0")
                    .ok()?,
                context_unref: *library.get(b"pa_context_unref\0").ok()?,
                context_state: *library.get(b"pa_context_get_state\0").ok()?,
                server_info: *library
                    .get(b"pa_context_get_server_info\0")
                    .ok()?,
                sink_info: *library
                    .get(b"pa_context_get_sink_info_by_name\0")
                    .ok()?,
                operation_state: *library
                    .get(b"pa_operation_get_state\0")
                    .ok()?,
                operation_cancel: *library
                    .get(b"pa_operation_cancel\0")
                    .ok()?,
                operation_unref: *library.get(b"pa_operation_unref\0").ok()?,
            })
        }
    }
}

struct Connection<'a> {
    api: &'a Api,
    mainloop: Pointer,
    context: Pointer,
}
impl Drop for Connection<'_> {
    fn drop(&mut self) {
        unsafe {
            if !self.context.is_null() {
                (self.api.context_disconnect)(self.context);
                (self.api.context_unref)(self.context);
            }
            (self.api.mainloop_free)(self.mainloop);
        }
    }
}
impl Connection<'_> {
    fn tick(&self, deadline: Instant) -> bool {
        if Instant::now() >= deadline {
            return false;
        }
        // Nonblocking iteration; only the probe worker pauses between checks.
        let result = unsafe {
            (self.api.mainloop_iterate)(self.mainloop, 0, ptr::null_mut())
        };
        if result < 0 {
            return false;
        }
        std::thread::sleep(Duration::from_millis(5));
        true
    }
    fn finish(&self, operation: Pointer, deadline: Instant) -> bool {
        if operation.is_null() {
            return false;
        }
        let complete = unsafe {
            while (self.api.operation_state)(operation) == 0 {
                if !self.tick(deadline) {
                    break;
                }
            }
            let done = (self.api.operation_state)(operation) == 1;
            if !done {
                (self.api.operation_cancel)(operation);
            }
            (self.api.operation_unref)(operation);
            done
        };
        complete
    }
}

unsafe extern "C" fn server_callback(
    _: Pointer,
    info: *const ServerInfo,
    data: Pointer,
) {
    if info.is_null() || data.is_null() {
        return;
    }
    unsafe {
        let name = (*info).default_sink_name;
        if !name.is_null() {
            *(data as *mut Option<CString>) =
                Some(CStr::from_ptr(name).to_owned());
        }
    }
}
unsafe extern "C" fn sink_callback(
    _: Pointer,
    info: *const SinkInfo,
    end: c_int,
    data: Pointer,
) {
    if end != 0 || info.is_null() || data.is_null() {
        return;
    }
    unsafe {
        let channels = sane_channels(u32::from((*info).sample_spec.channels));
        let route_id = (!(*info).name.is_null()).then(|| {
            CStr::from_ptr((*info).name).to_string_lossy().into_owned()
        });
        *(data as *mut Option<AudioOutputLayout>) =
            Some(AudioOutputLayout { channels, route_id });
    }
}

pub(super) fn probe() -> Option<AudioOutputLayout> {
    // All pointers are confined to this worker, and callbacks run only while
    // iterating its mainloop. Operations are completed/cancelled before their
    // callback storage is dropped; the connection is dropped before the library.
    unsafe {
        let library = Library::new("libpulse.so.0").ok()?;
        let api = Api::load(&library)?;
        let mainloop = (api.mainloop_new)();
        if mainloop.is_null() {
            return None;
        }
        let mut connection = Connection {
            api: &api,
            mainloop,
            context: ptr::null_mut(),
        };
        connection.context = (api.context_new)(
            (api.mainloop_get_api)(mainloop),
            c"Ferrex audio route".as_ptr(),
        );
        if connection.context.is_null() {
            return None;
        }
        // PA_CONTEXT_NOAUTOSPAWN: this read must never start an audio server.
        if (api.context_connect)(
            connection.context,
            ptr::null(),
            1,
            ptr::null_mut(),
        ) < 0
        {
            return None;
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            match (api.context_state)(connection.context) {
                4 => break,
                5 | 6 => return None,
                _ => {}
            }
            if !connection.tick(deadline) {
                return None;
            }
        }
        let mut default_sink: Option<CString> = None;
        let operation = (api.server_info)(
            connection.context,
            server_callback,
            (&mut default_sink as *mut Option<CString>).cast(),
        );
        if !connection.finish(operation, deadline) {
            return None;
        }
        let name = default_sink?;
        let mut result = None;
        let operation = (api.sink_info)(
            connection.context,
            name.as_ptr(),
            sink_callback,
            (&mut result as *mut Option<AudioOutputLayout>).cast(),
        );
        if !connection.finish(operation, deadline) {
            return None;
        }
        result
    }
}
