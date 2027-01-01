//! The SDL2 ABI used by both Linux and webOS. Keep SDL owned by this thread.
//! Loading the symbols here avoids a link dependency on a vendor window system.
use crate::input::{Event, RawEvent};
use anyhow::{Context, Result, bail, ensure};
use libloading::Library;
use std::{
    ffi::{CStr, CString, c_char, c_int, c_void},
    marker::PhantomData,
    ptr,
    rc::Rc,
};

type Ptr = *mut c_void;

macro_rules! api {
    ($($name:ident : ($($arg:ty),*) $(-> $ret:ty)?),* $(,)?) => {
        #[allow(non_snake_case)]
        struct Api {
            $($name:unsafe extern "C" fn($($arg),*) $(-> $ret)?,)*
            _library:Library,
        }
        impl Api {
            fn load()->Result<Self> {
                // SAFETY: load only SDL2 by its runtime SONAME. The library stays
                // open until after all the typed function pointers are dropped.
                unsafe {
                    let lib = Library::new("libSDL2-2.0.so.0")
                        .or_else(|_| Library::new("libSDL2.so"))
                        .context("Opening SDL2")?;
                    Ok(Self {
                        $($name:*lib.get(concat!(stringify!($name),"\0").as_bytes())?,)*
                        _library:lib,
                    })
                }
            }
        }
    };
}

api! {
    SDL_Init:(u32)->c_int,
    SDL_Quit:(),
    SDL_GetError:()->*const c_char,
    SDL_CreateWindow:(*const c_char,c_int,c_int,c_int,c_int,u32)->Ptr,
    SDL_DestroyWindow:(Ptr),
    SDL_GetWindowID:(Ptr)->u32,
    SDL_GetWindowSize:(Ptr,*mut c_int,*mut c_int),
    SDL_RaiseWindow:(Ptr),
    SDL_WaitEventTimeout:(*mut RawEvent,c_int)->c_int,
    SDL_PollEvent:(*mut RawEvent)->c_int,
    SDL_StartTextInput:(),
    SDL_StopTextInput:(),
    SDL_GL_SetAttribute:(c_int,c_int)->c_int,
    SDL_GL_GetAttribute:(c_int,*mut c_int)->c_int,
    SDL_GL_CreateContext:(Ptr)->Ptr,
    SDL_GL_DeleteContext:(Ptr),
    SDL_GL_MakeCurrent:(Ptr,Ptr)->c_int,
    SDL_GL_GetDrawableSize:(Ptr,*mut c_int,*mut c_int),
    SDL_GL_GetProcAddress:(*const c_char)->*const c_void,
    SDL_GL_SetSwapInterval:(c_int)->c_int,
    SDL_GL_SwapWindow:(Ptr),
}

pub(crate) struct Window {
    api: Api,
    raw: Ptr,
    gl: Ptr,
    typing: bool,
    _local: PhantomData<Rc<()>>,
}

impl Window {
    pub fn open() -> Result<Self> {
        let api = Api::load()?;
        let win = Self {
            api,
            raw: ptr::null_mut(),
            gl: ptr::null_mut(),
            typing: false,
            _local: PhantomData,
        };
        win.create()
    }

    fn error(&self) -> String {
        // SAFETY: SDL owns this thread-local error until the next call.
        unsafe {
            let p = (self.api.SDL_GetError)();
            if p.is_null() {
                return "Unknown SDL error".into();
            }
            CStr::from_ptr(p).to_string_lossy().into_owned()
        }
    }

    fn create(mut self) -> Result<Self> {
        const VIDEO: u32 = 0x20;
        const OPENGL: u32 = 2;
        const SHOWN: u32 = 4;
        const FULLSCREEN: u32 = 1;
        const ES: c_int = 4;
        const PROFILE: c_int = 21;
        const MAJOR: c_int = 17;
        const MINOR: c_int = 18;
        const DOUBLE_BUFFER: c_int = 5;
        const ALPHA: c_int = 3;
        let api = &self.api;
        // SAFETY: this is the sole owner of the SDL video subsystem. Every
        // successful allocation is immediately assigned to a Drop-managed field.
        unsafe {
            ensure!((api.SDL_Init)(VIDEO) == 0, "SDL video: {}", self.error());
            for (attr, value) in [
                (PROFILE, ES),
                (MAJOR, 3),
                (MINOR, 1),
                (DOUBLE_BUFFER, 1),
                (0, 8),
                (1, 8),
                (2, 8),
                (ALPHA, 8),
            ] {
                ensure!(
                    (api.SDL_GL_SetAttribute)(attr, value) == 0,
                    "SDL graphics attribute {attr}: {}",
                    self.error()
                );
            }
            let headless =
                std::env::var("SDL_VIDEODRIVER").as_deref() == Ok("offscreen");
            let flags = OPENGL | SHOWN | if headless { 0 } else { FULLSCREEN };
            self.raw = (api.SDL_CreateWindow)(
                c"Ferrex".as_ptr(),
                0,
                0,
                1920,
                1080,
                flags,
            );
            ensure!(!self.raw.is_null(), "SDL window: {}", self.error());
            self.gl = (api.SDL_GL_CreateContext)(self.raw);
            ensure!(
                !self.gl.is_null()
                    && (api.SDL_GL_MakeCurrent)(self.raw, self.gl) == 0,
                "OpenGL ES 3.1: {}",
                self.error()
            );
            let mut bits = 0;
            ensure!(
                (api.SDL_GL_GetAttribute)(ALPHA, &mut bits) == 0 && bits >= 8,
                "A transparent SDL window needs eight alpha bits"
            );
            // A timer in the runner also bounds the frame rate on displays
            // where a swap interval is unavailable.
            (api.SDL_GL_SetSwapInterval)(1);
            (api.SDL_StopTextInput)();
        }
        let (w, h) = self.drawable();
        if w == 0 || h == 0 {
            bail!("SDL display has no drawable pixels");
        }
        Ok(self)
    }

    pub fn address(&self, symbol: &str) -> *const c_void {
        let Ok(name) = CString::new(symbol) else {
            return ptr::null();
        };
        // SAFETY: the context is current, the name lives through this call.
        unsafe { (self.api.SDL_GL_GetProcAddress)(name.as_ptr()) }
    }
    pub fn id(&self) -> u32 {
        // SAFETY: every operation here uses the live window on its owner thread.
        unsafe { (self.api.SDL_GetWindowID)(self.raw) }
    }
    pub fn drawable(&self) -> (i32, i32) {
        let (mut w, mut h) = (0, 0);
        unsafe { (self.api.SDL_GL_GetDrawableSize)(self.raw, &mut w, &mut h) };
        (w, h)
    }
    pub fn dimensions(&self) -> (i32, i32) {
        let (mut w, mut h) = (0, 0);
        unsafe { (self.api.SDL_GetWindowSize)(self.raw, &mut w, &mut h) };
        (w, h)
    }
    pub fn focus(&self) {
        unsafe { (self.api.SDL_RaiseWindow)(self.raw) }
    }
    pub fn swap(&self) {
        unsafe { (self.api.SDL_GL_SwapWindow)(self.raw) }
    }
    pub fn keyboard(&mut self, enabled: bool) {
        if enabled != self.typing {
            self.typing = enabled;
            unsafe {
                if enabled {
                    (self.api.SDL_StartTextInput)()
                } else {
                    (self.api.SDL_StopTextInput)()
                }
            }
        }
    }
    pub fn events(&self, wait_ms: i32, out: &mut Vec<Event>) {
        let mut raw = RawEvent::default();
        // SAFETY: RawEvent provides the size and alignment of the SDL2 union.
        // Bytes of an unrecognized event are never interpreted as pointers.
        for index in 0..80 {
            let present = unsafe {
                if index == 0 && wait_ms > 0 {
                    (self.api.SDL_WaitEventTimeout)(&mut raw, wait_ms)
                } else {
                    (self.api.SDL_PollEvent)(&mut raw)
                }
            };
            if present != 1 {
                break;
            }
            if let Some(e) = raw.decode(self.dimensions(), self.typing) {
                out.push(e);
            }
        }
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: destroy exactly the resources we created, in reverse order.
        unsafe {
            if !self.gl.is_null() {
                (self.api.SDL_GL_DeleteContext)(self.gl);
            }
            if !self.raw.is_null() {
                (self.api.SDL_DestroyWindow)(self.raw);
            }
            (self.api.SDL_Quit)();
        }
    }
}
