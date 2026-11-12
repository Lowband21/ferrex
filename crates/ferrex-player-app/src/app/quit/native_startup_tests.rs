use crate::{
    app::quit::intercept,
    common::{
        messages::DomainMessage,
        quit::{Message, Stage},
    },
    domains::ui::windows::WindowKind,
    state::State,
};
use ash::vk;
use ferrex_player_mpv::{
    MpvFunctionTable, MpvSessionConfig, MpvVulkanRenderStartup,
    MpvVulkanRenderWorkerConfig, MpvWorker, MpvWorkerConfig,
    render::{
        MpvRenderApi, MpvRenderParam, MpvVulkanInitParams, MpvVulkanOutputMode,
        MpvVulkanQueue,
    },
};
use ferrex_player_playback::{
    contract::SessionGeneration,
    vulkan_compositor::{
        MpvVulkanCompositorBroker, MpvVulkanCompositorDevice,
        MpvVulkanCompositorError, MpvVulkanSurfaceColorProfile,
    },
};
use iced::{futures::StreamExt, window};
use std::{
    ffi::{c_int, c_void},
    ptr,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};

static SERIAL: Mutex<()> = Mutex::new(());
static CONTEXT: Mutex<Option<Arc<Context>>> = Mutex::new(None);

#[derive(Default)]
struct Context {
    created: AtomicBool,
    free_entered: Mutex<bool>,
    entered_cv: Condvar,
    release_free: Mutex<bool>,
    release_cv: Condvar,
    freed: AtomicBool,
    graph_dropped: AtomicBool,
}
impl Context {
    fn release(&self) {
        *self.release_free.lock().unwrap() = true;
        self.release_cv.notify_all();
    }
    fn await_free(&self) {
        let (entered, timeout) = self
            .entered_cv
            .wait_timeout_while(
                self.free_entered.lock().unwrap(),
                Duration::from_secs(5),
                |entered| !*entered,
            )
            .unwrap();
        assert!(
            *entered && !timeout.timed_out(),
            "native free never reached its barrier"
        );
    }
}
struct ReleaseOnDrop(Arc<Context>);
impl Drop for ReleaseOnDrop {
    fn drop(&mut self) {
        self.0.release();
    }
}
struct FakeGpu {
    context: Arc<Context>,
    render_timeout: Duration,
}
impl Drop for FakeGpu {
    fn drop(&mut self) {
        assert!(
            !self.context.created.load(Ordering::SeqCst)
                || self.context.freed.load(Ordering::SeqCst),
            "GPU backing dropped before context free"
        );
        self.context.graph_dropped.store(true, Ordering::SeqCst);
    }
}
unsafe extern "C" fn create(
    result: *mut *mut c_void,
    _: *mut c_void,
    _: *mut MpvRenderParam,
) -> c_int {
    let context = CONTEXT.lock().unwrap().as_ref().unwrap().clone();
    context.created.store(true, Ordering::SeqCst);
    unsafe {
        *result = Box::into_raw(Box::new(context)).cast();
    }
    0
}
unsafe extern "C" fn parameter(_: *mut c_void, _: MpvRenderParam) -> c_int {
    0
}
unsafe extern "C" fn callback(
    _: *mut c_void,
    _: Option<unsafe extern "C" fn(*mut c_void)>,
    _: *mut c_void,
) {
}
unsafe extern "C" fn update(_: *mut c_void) -> u64 {
    0
}
unsafe extern "C" fn render(_: *mut c_void, _: *mut MpvRenderParam) -> c_int {
    0
}
unsafe extern "C" fn swap(_: *mut c_void) {}
unsafe extern "C" fn free(context: *mut c_void) {
    let context = unsafe { Box::from_raw(context.cast::<Arc<Context>>()) };
    *context.free_entered.lock().unwrap() = true;
    context.entered_cv.notify_all();
    let _release = context
        .release_cv
        .wait_while(context.release_free.lock().unwrap(), |release| !*release)
        .unwrap();
    context.freed.store(true, Ordering::SeqCst);
}
impl MpvVulkanCompositorDevice for FakeGpu {
    fn surface_color_profile(&self) -> MpvVulkanSurfaceColorProfile {
        MpvVulkanSurfaceColorProfile::WaylandScRgb
    }
    fn render_startup(
        &self,
        _: mpsc::SyncSender<()>,
    ) -> Result<MpvVulkanRenderStartup, MpvVulkanCompositorError> {
        // Only our fake render ABI receives these inert identities. It ignores
        // Vulkan and never opens a display; the real control core loads no media.
        let api = unsafe {
            MpvRenderApi::from_raw_parts(
                create, parameter, callback, update, render, swap, free,
            )
        };
        let init = MpvVulkanInitParams {
            instance: vk::Instance::null(),
            api_version: vk::API_VERSION_1_2,
            physical_device: vk::PhysicalDevice::null(),
            device: vk::Device::null(),
            get_instance_proc_addr: None,
            graphics_queue: MpvVulkanQueue {
                family_index: 0,
                queue_count: 1,
            },
            compute_queue: MpvVulkanQueue::default(),
            transfer_queue: MpvVulkanQueue::default(),
            enabled_extensions: ptr::null(),
            num_enabled_extensions: 0,
            enabled_features: ptr::null(),
            lock_queue: None,
            unlock_queue: None,
            queue_ctx: ptr::null_mut(),
        };
        Ok(unsafe { MpvVulkanRenderStartup::new(api, init, None) }
            .with_worker_config(MpvVulkanRenderWorkerConfig {
                shutdown_timeout: self.render_timeout,
                ..Default::default()
            }))
    }
    fn wait_idle(&self) -> Result<(), MpvVulkanCompositorError> {
        Ok(())
    }
}

async fn rejected_startup(shutdown_error: bool) {
    let _serial = SERIAL.lock().unwrap();
    let context = Arc::new(Context::default());
    let _release = ReleaseOnDrop(context.clone());
    *CONTEXT.lock().unwrap() = Some(context.clone());
    let broker = Arc::new(MpvVulkanCompositorBroker::new());
    let gpu: Arc<dyn MpvVulkanCompositorDevice> = Arc::new(FakeGpu {
        context: context.clone(),
        render_timeout: if shutdown_error {
            Duration::from_millis(25)
        } else {
            Duration::from_secs(5)
        },
    });
    let device = broker.register_device(gpu.clone()).unwrap();
    drop(gpu);
    let (notify, _) = mpsc::sync_channel(1);
    let mut start = broker
        .prepare_session(SessionGeneration::new(90), notify)
        .unwrap();
    let (worker, client) = MpvWorker::spawn_with_vulkan_renderer(
        MpvFunctionTable::linked(),
        MpvSessionConfig::vulkan_composited(MpvVulkanOutputMode::SdrSrgb)
            .with_option("idle", "yes")
            .with_option("ao", "null")
            .with_option("hwdec", "no"),
        MpvWorkerConfig {
            shutdown_timeout: Duration::from_millis(25),
            ..Default::default()
        },
        start.take_render_startup().unwrap(),
    )
    .unwrap();
    assert!(context.created.load(Ordering::SeqCst));
    let mut state = State::new("http://127.0.0.1:9".into());
    let main = window::Id::unique();
    state.windows.set(WindowKind::Main, main);
    state.domains.player.state.mpv_vulkan_compositor = Some(broker.clone());
    drop(intercept(
        &mut state,
        &DomainMessage::QuitRequested { window: main },
    ));
    drop(intercept(
        &mut state,
        &DomainMessage::AppQuit(Message::WindowMode {
            window: main,
            mode: window::Mode::Windowed,
        }),
    ));
    broker.bind_shutdown_surface(1);
    assert!(broker.record_shutdown_sdr_presented(1));
    let (shutdown_tx, shutdown_rx) = mpsc::sync_channel(1);
    let (done_tx, done_rx) = mpsc::sync_channel(1);
    let cleanup = std::thread::spawn(move || {
        assert!(
            start.commit(client).is_err(),
            "quit must reject this started context"
        );
        let mut rejected = start.rejected_worker(worker);
        let result = rejected.shutdown();
        shutdown_tx.send(result.is_err()).unwrap();
        drop(rejected); // Error case blocks here until the fake context is freed.
        done_tx.send(()).unwrap();
    });
    context.await_free();
    if shutdown_error {
        assert!(shutdown_rx.recv_timeout(Duration::from_secs(5)).unwrap());
    }
    // Device revocation also clears the reservation. The construction count,
    // not reservation presence or installed video_opt, must prevent Exit.
    drop(device);
    assert!(!broker.shutdown_native_owners_released());
    assert!(!context.freed.load(Ordering::SeqCst));
    assert!(!context.graph_dropped.load(Ordering::SeqCst));
    assert!(
        iced_runtime::task::into_stream(
            intercept(&mut state, &DomainMessage::AppQuit(Message::Poll))
                .unwrap()
        )
        .is_none()
    );
    assert_eq!(state.app_quit.as_ref().unwrap().stage, Stage::ReleasingMpv);
    // An observed receipt must be revoked if the main surface is replaced
    // while an owner is still stopping. A stale receipt cannot release quit.
    broker.bind_shutdown_surface(2);
    assert!(!broker.record_shutdown_sdr_presented(1));
    assert!(
        iced_runtime::task::into_stream(
            intercept(&mut state, &DomainMessage::AppQuit(Message::Poll))
                .unwrap()
        )
        .is_none()
    );
    assert_eq!(state.app_quit.as_ref().unwrap().stage, Stage::PresentingSdr);
    assert!(broker.record_shutdown_sdr_presented(2));
    assert!(
        iced_runtime::task::into_stream(
            intercept(&mut state, &DomainMessage::AppQuit(Message::Poll))
                .unwrap()
        )
        .is_none()
    );
    context.release();
    done_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    cleanup.join().unwrap();
    if !shutdown_error {
        assert!(!shutdown_rx.recv_timeout(Duration::from_secs(1)).unwrap());
    }
    assert!(context.freed.load(Ordering::SeqCst));
    assert!(context.graph_dropped.load(Ordering::SeqCst));
    assert!(broker.shutdown_native_owners_released());
    let task =
        intercept(&mut state, &DomainMessage::AppQuit(Message::Poll)).unwrap();
    let mut actions = iced_runtime::task::into_stream(task).unwrap();
    assert!(matches!(
        actions.next().await,
        Some(iced_runtime::Action::Exit)
    ));
    *CONTEXT.lock().unwrap() = None;
}

#[tokio::test(flavor = "current_thread")]
async fn rejected_native_startup_keeps_gpu_and_quit_pending_until_context_free_and_join()
 {
    rejected_startup(false).await;
}
#[tokio::test(flavor = "current_thread")]
async fn rejected_native_startup_shutdown_error_keeps_gpu_and_quit_pending_through_worker_drop()
 {
    rejected_startup(true).await;
}
