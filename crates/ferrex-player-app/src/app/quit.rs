//! App-owned teardown. Keep Iced alive for native owner completion, without
//! requiring a new displayed frame; retain deliberate blocking Drop backstops.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use iced::{Subscription, Task, window};

use ferrex_player_ui::common::messages::DomainMessage;
use ferrex_player_ui::common::quit::{Message, Stage};
use ferrex_player_ui::domains::ui::{
    playback_ui::ordinary, shell_ui::UiShellMessage, windows::WindowKind,
};
use ferrex_player_ui::state::State;

const WATCHDOG_TIMEOUT: Duration = Duration::from_secs(4);
const WATCH_DRAIN_BUDGET: Duration = Duration::from_millis(750);
static RUNTIME_FINISHED: AtomicBool = AtomicBool::new(false);

/// Called only after the blocking Iced runtime, including its GPU drops,
/// returned. Disarming at `iced::exit()` would leave those drops unbounded.
pub(super) fn runtime_finished() {
    RUNTIME_FINISHED.store(true, Ordering::Release);
}

fn arm_watchdog() {
    // Regular in-process tests must not terminate their harness. Owned child
    // tests exercise this same production arm path, including signal entry.
    #[cfg(test)]
    if std::env::var_os("FERREX_QUIT_TEST_CHILD").is_none() {
        return;
    }
    start_watchdog();
}

fn start_watchdog() {
    RUNTIME_FINISHED.store(false, Ordering::Release);
    let deadline = std::time::Instant::now() + WATCHDOG_TIMEOUT;
    if let Err(_error) = std::thread::Builder::new()
        .name("ferrex-quit-watchdog".into())
        .spawn(move || {
            std::thread::sleep(
                deadline.saturating_duration_since(std::time::Instant::now()),
            );
            if !RUNTIME_FINISHED.load(Ordering::Acquire) {
                // No logger, heap allocation, destructor, flush, or held mutex
                // may stand between this deadline and process termination.
                #[cfg(unix)]
                unsafe {
                    libc::_exit(124)
                }
                #[cfg(not(unix))]
                std::process::exit(124);
            }
        })
    {
        // Continuing into unbounded native waits without the watchdog breaks
        // the quit contract. Fail closed before invoking any teardown.
        #[cfg(unix)]
        unsafe {
            libc::_exit(124)
        }
        #[cfg(not(unix))]
        std::process::exit(124);
    }
}

fn inner(mut message: &DomainMessage) -> &DomainMessage {
    loop {
        match message {
            DomainMessage::EndpointScoped {
                message: nested, ..
            }
            | DomainMessage::ContentScoped {
                message: nested, ..
            } => message = nested,
            _ => return message,
        }
    }
}

pub(super) fn handles(state: &State, message: &DomainMessage) -> bool {
    state.app_quit.is_some()
        || match inner(message) {
            DomainMessage::QuitRequested { .. } | DomainMessage::AppQuit(_) => {
                true
            }
            DomainMessage::Ui(
                ferrex_player_ui::domains::ui::messages::UiMessage::Shell(
                    UiShellMessage::RawWindowClosed(id),
                ),
            ) => state.windows.get(WindowKind::Main) == Some(*id),
            _ => false,
        }
}

pub(crate) fn intercept(
    state: &mut State,
    message: &DomainMessage,
) -> Option<Task<DomainMessage>> {
    let message = inner(message);
    match message {
        DomainMessage::QuitRequested { window } => {
            Some(if state.windows.get(WindowKind::Main) == Some(*window) {
                begin(state, "window_close")
            } else {
                Task::none()
            })
        }
        DomainMessage::AppQuit(Message::Signal(signal)) => {
            // The common begin path arms before any logging or native call.
            let task = begin(state, "signal");
            log::info!("FERREX_QUIT signal={signal}");
            Some(task)
        }
        DomainMessage::AppQuit(Message::Request) => {
            Some(begin(state, "app_request"))
        }
        DomainMessage::AppQuit(Message::WatchDrained) => {
            if let Some(quit) = state.app_quit.as_mut() {
                quit.watch_deadline = None;
            }
            Some(poll(state))
        }
        DomainMessage::AppQuit(Message::Poll) => Some(poll(state)),
        DomainMessage::Ui(
            ferrex_player_ui::domains::ui::messages::UiMessage::Shell(
                UiShellMessage::RawWindowClosed(id),
            ),
        ) if state.windows.get(WindowKind::Main) == Some(*id) => {
            // A platform that bypasses CloseRequested has already removed its
            // surface. Still bound native teardown before releasing the GPU graph.
            Some(begin(state, "window_destroyed_without_request"))
        }
        _ if state.app_quit.is_some() => Some(Task::none()),
        _ => None,
    }
}

fn begin(state: &mut State, source: &str) -> Task<DomainMessage> {
    if state.app_quit.is_some() {
        return Task::none();
    }
    arm_watchdog();
    let deadline = Instant::now() + WATCH_DRAIN_BUDGET;
    log::info!("FERREX_QUIT milestone=begin source={source} watchdog_ms=4000");
    let window = state.windows.get(WindowKind::Main);
    let watch = ordinary::prepare_shutdown(state);
    state.app_quit = Some(ferrex_player_ui::common::quit::State {
        window,
        stage: Stage::ReleasingMpv,
        native_error: false,
        watch_deadline: watch.as_ref().map(|_| deadline),
    });
    #[cfg(all(
        feature = "mpv-vulkan-composited",
        any(target_os = "linux", target_os = "macos", target_os = "windows")
    ))]
    if let Some(broker) = &state.domains.player.state.mpv_vulkan_compositor {
        broker.begin_app_shutdown();
    }
    if let Some(session) = state.domains.player.state.video_opt.as_mut()
        && let Err(error) = session.begin_app_shutdown()
    {
        state.app_quit.as_mut().unwrap().native_error = true;
        log::error!("FERREX_QUIT milestone=mpv_shutdown_failed error={error}");
    }
    log::info!("FERREX_QUIT milestone=mpv_shutdown_begun");
    // A closing client must not require compositor visibility or a frame
    // callback. Offscreen/occluded Wayland surfaces may never receive one.
    // The compositor owns output color/scanout restoration on unmap.
    let native = poll(state);
    let Some(watch) = watch else {
        return native;
    };
    Task::batch([
        native,
        Task::perform(bounded_watch(deadline, watch), |_| {
            DomainMessage::AppQuit(Message::WatchDrained)
        }),
    ])
}

async fn bounded_watch(deadline: Instant, watch: impl Future<Output = ()>) {
    if Instant::now() < deadline {
        let _ = tokio::time::timeout_at(deadline.into(), watch).await;
    }
}

fn finish_quit(
    quit: &mut ferrex_player_ui::common::quit::State,
) -> Task<DomainMessage> {
    // Keep the event-loop deadline independent of the HTTP executor. Even a
    // task dropped before its first poll must not hold the native owners.
    if quit.stage == Stage::DrainingWatch
        && quit.watch_deadline.is_none_or(|end| Instant::now() >= end)
    {
        quit.stage = Stage::Exiting;
        log::info!("FERREX_QUIT milestone=exit_requested");
        return iced::exit();
    }
    Task::none()
}

fn poll(state: &mut State) -> Task<DomainMessage> {
    let Some(quit) = state.app_quit.as_mut() else {
        return Task::none();
    };
    if quit.stage != Stage::ReleasingMpv {
        return finish_quit(quit);
    }
    // Drive the two native shutdown owners while the event loop remains
    // serviceable. Errors never become a false completion witness.
    let native_stopped = match state.domains.player.state.video_opt.as_mut() {
        Some(session) => match session.poll_app_shutdown() {
            Ok(done) => done,
            Err(error) => {
                if !quit.native_error {
                    log::error!(
                        "FERREX_QUIT milestone=mpv_shutdown_failed error={error}"
                    );
                }
                quit.native_error = true;
                false
            }
        },
        None => true,
    };
    let mut owners_released = native_stopped && !quit.native_error;
    #[cfg(all(
        feature = "mpv-vulkan-composited",
        any(target_os = "linux", target_os = "macos", target_os = "windows")
    ))]
    if let Some(broker) = &state.domains.player.state.mpv_vulkan_compositor {
        owners_released &= broker.shutdown_native_owners_released();
    }
    if owners_released {
        log::info!("FERREX_QUIT milestone=mpv_render_contexts_freed");
        // The worker has joined; removing the session cannot start an unseen
        // native reaper. The GPU graph remains held by the compositor.
        state.domains.player.state.video_opt.take();
        quit.stage = Stage::DrainingWatch;
    }
    finish_quit(quit)
}

pub(crate) fn subscription(state: &State) -> Subscription<DomainMessage> {
    let close = if let Some(main) = state.windows.get(WindowKind::Main) {
        window::close_requests().with(main).map(|(main, id)| {
            if id == main {
                DomainMessage::QuitRequested { window: id }
            } else {
                DomainMessage::NoOp
            }
        })
    } else {
        Subscription::none()
    };
    let poll = if state.app_quit.is_some() {
        iced::time::every(Duration::from_millis(16))
            .map(|_| DomainMessage::AppQuit(Message::Poll))
    } else {
        Subscription::none()
    };
    #[cfg(unix)]
    let signals = Subscription::run(signal_stream);
    #[cfg(not(unix))]
    let signals = Subscription::none();
    Subscription::batch([close, poll, signals])
}

#[cfg(unix)]
fn signal_stream() -> impl iced::futures::Stream<Item = DomainMessage> {
    use iced::futures::SinkExt;
    use tokio::signal::unix::{SignalKind, signal};
    iced::stream::channel(
        4,
        |mut output: iced::futures::channel::mpsc::Sender<DomainMessage>| async move {
            let listeners = (
                signal(SignalKind::terminate()),
                signal(SignalKind::interrupt()),
                signal(SignalKind::hangup()),
            );
            match listeners {
                (Ok(mut term), Ok(mut interrupt), Ok(mut hup)) => loop {
                    let signal = tokio::select! {
                        _ = term.recv() => libc::SIGTERM,
                        _ = interrupt.recv() => libc::SIGINT,
                        _ = hup.recv() => libc::SIGHUP,
                    };
                    if output
                        .send(DomainMessage::AppQuit(Message::Signal(signal)))
                        .await
                        .is_err()
                    {
                        break;
                    }
                },
                failure => {
                    log::error!(
                        "Could not install desktop quit signals: {failure:?}"
                    );
                    let _ = output
                        .send(DomainMessage::AppQuit(Message::Request))
                        .await;
                }
            }
            std::future::pending::<()>().await;
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::futures::{Stream, StreamExt};

    #[cfg(all(
        feature = "mpv-vulkan-composited",
        any(target_os = "linux", target_os = "macos", target_os = "windows")
    ))]
    mod native_startup {
        include!("quit/native_startup_tests.rs");
    }

    #[tokio::test]
    async fn watch_completion_never_replaces_native_release() {
        let mut state = State::new("http://127.0.0.1:9".into());
        state.app_quit = Some(ferrex_player_ui::common::quit::State {
            window: None,
            stage: Stage::ReleasingMpv,
            native_error: true,
            watch_deadline: Some(Instant::now()),
        });
        let done = DomainMessage::AppQuit(Message::WatchDrained);
        let task = intercept(&mut state, &done).unwrap();
        assert!(iced_runtime::task::into_stream(task).is_none());
        assert_eq!(state.app_quit.as_ref().unwrap().stage, Stage::ReleasingMpv);
        assert!(state.app_quit.as_ref().unwrap().watch_deadline.is_none());
    }

    #[tokio::test]
    async fn quit_releases_native_first_and_exits_on_drain_or_deadline() {
        for complete in [false, true] {
            let mut state = State::new("http://127.0.0.1:9".into());
            state.app_quit = Some(ferrex_player_ui::common::quit::State {
                window: None,
                stage: Stage::ReleasingMpv,
                native_error: false,
                watch_deadline: Some(Instant::now() + WATCHDOG_TIMEOUT),
            });
            assert!(
                iced_runtime::task::into_stream(poll(&mut state)).is_none()
            );
            assert_eq!(
                state.app_quit.as_ref().unwrap().stage,
                Stage::DrainingWatch
            );
            let next = if complete {
                Message::WatchDrained
            } else {
                state.app_quit.as_mut().unwrap().watch_deadline =
                    Some(Instant::now());
                Message::Poll
            };
            let task =
                intercept(&mut state, &DomainMessage::AppQuit(next)).unwrap();
            let mut actions = iced_runtime::task::into_stream(task).unwrap();
            assert!(matches!(
                actions.next().await,
                Some(iced_runtime::Action::Exit)
            ));
            assert_eq!(state.app_quit.as_ref().unwrap().stage, Stage::Exiting);
            assert!(
                iced_runtime::task::into_stream(poll(&mut state)).is_none()
            );
        }
    }

    #[tokio::test]
    async fn watch_deadline_cancels_stalled_work_and_skips_late_dispatch() {
        let (sender, receiver) = tokio::sync::oneshot::channel::<()>();
        let stalled = async move {
            let _sender = sender;
            std::future::pending::<()>().await;
        };
        bounded_watch(Instant::now() + Duration::from_millis(10), stalled)
            .await;
        assert!(receiver.await.is_err());
        bounded_watch(Instant::now(), async {
            panic!("expired watch drain must not start");
        })
        .await;
    }

    #[tokio::test]
    async fn idle_window_quits_without_a_mode_change_or_presented_frame() {
        let mut state = State::new("http://127.0.0.1:9".into());
        let main = window::Id::unique();
        state.windows.set(WindowKind::Main, main);
        let task = intercept(
            &mut state,
            &DomainMessage::QuitRequested { window: main },
        )
        .unwrap();
        let mut actions = iced_runtime::task::into_stream(task).unwrap();
        assert!(matches!(
            actions.next().await,
            Some(iced_runtime::Action::Exit)
        ));
        assert!(actions.next().await.is_none());
        assert_eq!(state.app_quit.as_ref().unwrap().stage, Stage::Exiting);
        for message in [
            DomainMessage::AppQuit(Message::Request),
            DomainMessage::Event(
                ferrex_player_ui::common::messages::CrossDomainEvent::SetWindowMode(
                    window::Mode::Fullscreen,
                ),
            ),
        ] {
            assert!(
                iced_runtime::task::into_stream(
                    intercept(&mut state, &message).unwrap()
                )
                .is_none()
            );
        }
    }

    #[cfg(unix)]
    fn child(mode: &str) -> (std::process::Child, std::time::Instant) {
        use std::io::BufRead;
        let mut child =
            std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "app::quit::tests::subprocess_entry",
                    "--nocapture",
                ])
                .env("FERREX_QUIT_TEST_CHILD", mode)
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::inherit())
                .spawn()
                .unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut ready_sent = false;
            for line in std::io::BufReader::new(stdout)
                .lines()
                .map_while(Result::ok)
            {
                if !ready_sent && line.contains("FERREX_QUIT_TEST_READY") {
                    let _ = tx.send(());
                    ready_sent = true;
                }
            }
        });
        if rx.recv_timeout(Duration::from_secs(10)).is_err() {
            let _ = child.kill();
            let _ = child.wait();
            panic!("quit subprocess did not become ready");
        }
        (child, std::time::Instant::now())
    }

    #[cfg(unix)]
    fn wait_child(child: &mut std::process::Child) -> std::process::ExitStatus {
        let deadline = std::time::Instant::now() + Duration::from_secs(8);
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                return status;
            }
            if std::time::Instant::now() > deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("quit subprocess exceeded deadline");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[cfg(unix)]
    #[test]
    fn watchdog_force_exits_a_process_blocked_in_drop() {
        let (mut child, started) = child("blocking_drop");
        assert_eq!(wait_child(&mut child).code(), Some(124));
        assert!(started.elapsed() >= Duration::from_millis(3400));
        assert!(started.elapsed() < Duration::from_millis(5500));
    }

    #[cfg(unix)]
    #[test]
    fn signal_watchdog_precedes_the_first_blocked_signal_log() {
        let (mut child, started) = child("blocked_signal_log");
        assert_eq!(wait_child(&mut child).code(), Some(124));
        assert!(started.elapsed() < Duration::from_millis(5500));
    }

    #[cfg(unix)]
    #[test]
    fn watchdog_is_disarmed_only_after_runtime_release() {
        let (mut child, _) = child("runtime_finished");
        assert!(wait_child(&mut child).success());
    }

    #[cfg(unix)]
    #[test]
    fn all_three_signals_enter_the_app_owned_quit_sequence() {
        for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            let (mut child, _) = child(&signal.to_string());
            // Only a subprocess created and owned by this test is signalled.
            assert_eq!(unsafe { libc::kill(child.id() as i32, signal) }, 0);
            assert!(wait_child(&mut child).success());
        }
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "current_thread")]
    async fn subprocess_entry() {
        let Ok(mode) = std::env::var("FERREX_QUIT_TEST_CHILD") else {
            return;
        };
        if mode == "blocked_signal_log" {
            struct BlockingSignalLogger;
            impl log::Log for BlockingSignalLogger {
                fn enabled(&self, _: &log::Metadata<'_>) -> bool {
                    true
                }
                fn log(&self, record: &log::Record<'_>) {
                    if record
                        .args()
                        .to_string()
                        .starts_with("FERREX_QUIT signal=")
                    {
                        // Ready means the production signal milestone was
                        // reached. The logger intentionally never returns.
                        println!("FERREX_QUIT_TEST_READY");
                        loop {
                            std::thread::park();
                        }
                    }
                }
                fn flush(&self) {}
            }
            static LOGGER: BlockingSignalLogger = BlockingSignalLogger;
            log::set_logger(&LOGGER).unwrap();
            log::set_max_level(log::LevelFilter::Info);
            let mut state = State::new("http://127.0.0.1:9".into());
            let _ = intercept(
                &mut state,
                &DomainMessage::AppQuit(Message::Signal(libc::SIGTERM)),
            );
            panic!("the first signal milestone should remain blocked");
        }
        if mode == "runtime_finished" {
            start_watchdog();
            runtime_finished();
            println!("FERREX_QUIT_TEST_READY");
            std::thread::sleep(WATCHDOG_TIMEOUT + Duration::from_millis(200));
            return;
        }
        if mode == "blocking_drop" {
            struct BlockingDrop;
            impl Drop for BlockingDrop {
                fn drop(&mut self) {
                    loop {
                        std::thread::park();
                    }
                }
            }
            let _blocked = BlockingDrop;
            start_watchdog();
            println!("FERREX_QUIT_TEST_READY");
            return;
        }
        let expected: i32 = mode.parse().unwrap();
        let mut stream = Box::pin(signal_stream());
        // Poll the real stream through registration before telling the parent
        // it may signal us. No timing sleep guesses or live app PIDs.
        iced::futures::future::poll_fn(|cx| {
            assert!(stream.as_mut().poll_next(cx).is_pending());
            std::task::Poll::Ready(())
        })
        .await;
        println!("FERREX_QUIT_TEST_READY");
        let message =
            tokio::time::timeout(Duration::from_secs(5), stream.next())
                .await
                .unwrap()
                .unwrap();
        assert!(
            matches!(message, DomainMessage::AppQuit(Message::Signal(signal)) if signal == expected)
        );
        let mut state = State::new("http://127.0.0.1:9".into());
        let task = intercept(&mut state, &message).unwrap();
        assert_eq!(state.app_quit.as_ref().unwrap().stage, Stage::Exiting);
        let mut actions = iced_runtime::task::into_stream(task).unwrap();
        assert!(matches!(
            actions.next().await,
            Some(iced_runtime::Action::Exit)
        ));
    }
}
