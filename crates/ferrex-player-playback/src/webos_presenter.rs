//! Native video on one exported SDL plane behind the existing TV controls.
//! SDL and the borrowed window stay on the event loop. Only its opaque name
//! can be handed to a preallocated playback worker on another thread.
use crate::{
    contract::{
        PlaybackError, PlaybackErrorKind, SurfaceGeometry,
        embedded_playback_unavailable,
    },
    presenter::{
        FullscreenOwner, NativePresenter, PresenterCapabilities,
        PresenterIdentity,
    },
};
use ferrex_player_mpv::webos::{Display, Endpoint, Output};

mod captions;
pub(crate) use captions::Captions;
use std::{
    cell::RefCell,
    rc::{Rc, Weak},
    sync::{Arc, Mutex},
};

thread_local! {
    static PLANE: RefCell<Weak<Display>> = const { RefCell::new(Weak::new()) };
}
static ENDPOINT: Mutex<Option<(Endpoint, String)>> = Mutex::new(None);

/// RAII owner. Open after the shell creates SDL and drop before SDL closes.
#[derive(Debug)]
pub struct VideoWindow {
    _display: Rc<Display>,
}
impl VideoWindow {
    pub fn open(app_id: &str) -> Result<Self, PlaybackError> {
        let mut endpoint = ENDPOINT
            .lock()
            .map_err(|_| error("TV video state unavailable"))?;
        if endpoint.is_some() {
            return Err(error("TV video window already open"));
        }
        let display =
            Rc::new(Display::open().map_err(|e| error(e.to_string()))?);
        PLANE.set(Rc::downgrade(&display));
        *endpoint = Some((display.endpoint(), app_id.to_owned()));
        Ok(Self { _display: display })
    }
}
impl Drop for VideoWindow {
    fn drop(&mut self) {
        if let Ok(mut endpoint) = ENDPOINT.lock() {
            *endpoint = None;
        }
        PLANE.set(Weak::new());
    }
}

pub(crate) fn available() -> bool {
    PLANE.with_borrow(|p| p.strong_count() != 0)
}

/// Preflight may run on another thread. Never use the SDL handle there.
pub(crate) fn endpoint_available() -> bool {
    ENDPOINT.lock().is_ok_and(|endpoint| endpoint.is_some())
}

pub(crate) fn output() -> Result<Arc<Output>, PlaybackError> {
    let endpoint = ENDPOINT
        .lock()
        .map_err(|_| error("TV video state unavailable"))?;
    let (endpoint, app) = endpoint.as_ref().ok_or_else(|| {
        embedded_playback_unavailable("No SDL video plane has been exported.")
    })?;
    Output::connect(endpoint, app).map_err(|e| error(e.to_string()))
}

pub(crate) fn capabilities() -> PresenterCapabilities {
    PresenterCapabilities {
        integrated_overlay: true,
        embedded_surface: true,
        fullscreen_owner: Some(FullscreenOwner::HostWindow),
        ..Default::default()
    }
}
fn error(message: impl Into<String>) -> PlaybackError {
    PlaybackError::new(PlaybackErrorKind::Presenter, message)
}

pub(crate) struct Presenter {
    output: Arc<Output>,
    caps: PresenterCapabilities,
    host: Option<(PresenterIdentity, Rc<Display>)>,
    visible: bool,
    suspended: bool,
}
impl Presenter {
    pub fn new(output: Arc<Output>) -> Self {
        Self {
            output,
            caps: capabilities(),
            host: None,
            visible: true,
            suspended: false,
        }
    }
    fn display(
        &self,
        id: PresenterIdentity,
    ) -> Result<&Display, PlaybackError> {
        self.host
            .as_ref()
            .filter(|(current, _)| *current == id)
            .map(|(_, d)| d.as_ref())
            .ok_or_else(|| error("Stale TV video slot"))
    }
    fn reconcile(&self) {
        self.output.set_suspended(!self.visible || self.suspended);
    }
}

impl NativePresenter for Presenter {
    type Host<'a> = ();
    fn attach(
        &mut self,
        id: PresenterIdentity,
        _: (),
    ) -> Result<(), PlaybackError> {
        let host = PLANE
            .with_borrow(Weak::upgrade)
            .ok_or_else(|| error("TV video window closed"))?;
        self.host = Some((id, host));
        Ok(())
    }
    fn synchronize(
        &mut self,
        id: PresenterIdentity,
        geometry: SurfaceGeometry,
    ) -> Result<(), PlaybackError> {
        let Some(r) = geometry.visible_bounds else {
            return Ok(());
        };
        let scale = geometry.scale_factor;
        let slot =
            [r.x, r.y, r.width, r.height].map(|v| (v * scale).round() as i32);
        self.display(id)?
            .place(&self.output, slot)
            .map_err(|e| error(e.to_string()))
    }
    fn set_visible(
        &mut self,
        id: PresenterIdentity,
        visible: bool,
    ) -> Result<(), PlaybackError> {
        self.display(id)?;
        self.visible = visible;
        self.reconcile();
        Ok(())
    }
    fn set_suspended(
        &mut self,
        id: PresenterIdentity,
        suspended: bool,
    ) -> Result<(), PlaybackError> {
        self.display(id)?;
        self.suspended = suspended;
        self.reconcile();
        Ok(())
    }
    fn set_fullscreen(
        &mut self,
        id: PresenterIdentity,
        _: FullscreenOwner,
        _: bool,
    ) -> Result<(), PlaybackError> {
        // SDL already fills the screen. All geometry comes from the host.
        self.display(id).map(|_| ())
    }
    fn detach(&mut self, id: PresenterIdentity) {
        if self.display(id).is_ok() {
            self.host = None;
            self.output.set_suspended(false);
        }
    }
    fn capabilities(&self) -> &PresenterCapabilities {
        &self.caps
    }
}
