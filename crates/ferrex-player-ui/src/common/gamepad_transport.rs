//! Cancellable native input producer. The shell owns window/lifetime admission
//! and dispatch; this module owns only device levels, edges and repeat timing.
use super::{
    controller_input::{
        ControllerButton, ControllerEvent, ControllerInputMapper,
    },
    focus::SpatialAction,
};
use futures::{Stream, channel::mpsc};
use iced::Subscription;
use std::{
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Packet {
    pub action: SpatialAction,
    pub repeat: bool,
}

/// Describing a subscription does not open devices. Only the runtime-created
/// stream starts the worker, which is retired and joined when that stream drops.
pub fn subscription() -> Subscription<Packet> {
    #[cfg(all(target_os = "linux", feature = "desktop-integration"))]
    {
        Subscription::run(|| Worker::start(native::run))
    }
    #[cfg(not(all(target_os = "linux", feature = "desktop-integration")))]
    {
        Subscription::none()
    }
}

const POLL_INTERVAL: Duration = Duration::from_millis(16);
const REPEAT_DELAY: Duration = Duration::from_millis(350);
const MOVE_INTERVAL: Duration = Duration::from_millis(80);
const NEUTRAL: f32 = 0.25;
const DEFLECTED: f32 = 0.60;
const BUTTONS: [ControllerButton; 9] = [
    ControllerButton::DPadUp,
    ControllerButton::DPadDown,
    ControllerButton::DPadLeft,
    ControllerButton::DPadRight,
    ControllerButton::South,
    ControllerButton::East,
    ControllerButton::Start,
    ControllerButton::Select,
    ControllerButton::West,
];

#[derive(Debug, Clone, Copy, Default)]
struct Levels {
    buttons: [bool; 9],
    stick: [f32; 2],
}

impl Levels {
    fn neutral(self) -> bool {
        self.stick
            .iter()
            .all(|v| v.is_finite() && v.abs() <= NEUTRAL)
    }
    fn stick_direction(self) -> Option<ControllerButton> {
        let [x, y] = self.stick;
        if !x.is_finite() || !y.is_finite() || x.abs().max(y.abs()) < DEFLECTED
        {
            return None;
        }
        Some(if x.abs() > y.abs() {
            if x < 0.0 {
                ControllerButton::DPadLeft
            } else {
                ControllerButton::DPadRight
            }
        } else if y < 0.0 {
            ControllerButton::DPadUp
        } else {
            ControllerButton::DPadDown
        })
    }
}

/// Seed from the actual kernel levels. An already-held input must be released;
/// a held stick must pass through neutral before it can move the next scene.
#[derive(Debug)]
struct Held {
    previous: Levels,
    blocked: [bool; 9],
    stick_armed: bool,
    direction: Option<ControllerButton>,
    first_move: bool,
    due: Option<Instant>,
    last_move: Option<Instant>,
}

impl Held {
    fn new(levels: Levels) -> Self {
        Self {
            previous: levels,
            blocked: levels.buttons,
            stick_armed: levels.neutral(),
            direction: None,
            first_move: false,
            due: None,
            last_move: None,
        }
    }
    fn step(&mut self, levels: Levels, now: Instant) -> Vec<Packet> {
        let mapper = ControllerInputMapper::new();
        let mut output = Vec::new();
        for (index, button) in BUTTONS.iter().copied().enumerate() {
            if !levels.buttons[index] {
                self.blocked[index] = false;
            }
            if index >= 4
                && levels.buttons[index]
                && !self.previous.buttons[index]
                && !self.blocked[index]
            {
                output.push(Packet {
                    action: mapper
                        .handle_event(ControllerEvent::ButtonPressed(button)),
                    repeat: false,
                });
            }
        }
        if levels.neutral() {
            self.stick_armed = true;
        } else if levels.stick.iter().any(|v| !v.is_finite()) {
            self.stick_armed = false;
        }
        let active = |i: usize| levels.buttons[i] && !self.blocked[i];
        let direction = if active(0) != active(1) {
            Some(if active(0) {
                ControllerButton::DPadUp
            } else {
                ControllerButton::DPadDown
            })
        } else if active(2) != active(3) {
            Some(if active(2) {
                ControllerButton::DPadLeft
            } else {
                ControllerButton::DPadRight
            })
        } else {
            self.stick_armed.then(|| levels.stick_direction()).flatten()
        };
        if direction != self.direction {
            self.direction = direction;
            self.first_move = direction.is_some();
            self.due = direction.map(|_| {
                self.last_move
                    .map_or(now, |last| now.max(last + MOVE_INTERVAL))
            });
        }
        if let Some(direction) = direction
            && self.due.is_some_and(|due| now >= due)
        {
            output.push(Packet {
                action: mapper
                    .handle_event(ControllerEvent::ButtonPressed(direction)),
                repeat: !self.first_move,
            });
            self.last_move = Some(now);
            self.due = Some(
                now + if self.first_move {
                    REPEAT_DELAY
                } else {
                    MOVE_INTERVAL
                },
            );
            self.first_move = false;
        }
        self.previous = levels;
        output
    }
}

/// The only owned thread. No detached task or blocking send can outlive its stream.
#[derive(Debug)]
struct Worker {
    receiver: mpsc::Receiver<Packet>,
    cancelled: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    fn start(
        run: impl FnOnce(Arc<AtomicBool>, mpsc::Sender<Packet>) + Send + 'static,
    ) -> Self {
        let (sender, receiver) = mpsc::channel(4);
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = cancelled.clone();
        let thread = thread::Builder::new()
            .name("ferrex-gamepad".into())
            .spawn(move || run(stop, sender));
        let thread = match thread {
            Ok(thread) => Some(thread),
            Err(error) => {
                log::warn!("Gamepad input worker could not start: {error}");
                None
            }
        };
        Self {
            receiver,
            cancelled,
            thread,
        }
    }
}
impl Stream for Worker {
    type Item = Packet;
    fn poll_next(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<Option<Packet>> {
        Pin::new(&mut self.receiver).poll_next(context)
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
        self.receiver.close();
        if let Some(thread) = self.thread.take() {
            thread.thread().unpark();
            if thread.join().is_err() {
                log::warn!("Gamepad input worker panicked while retiring");
            }
        }
    }
}

#[cfg(all(target_os = "linux", feature = "desktop-integration"))]
mod native {
    use super::*;
    use evdev::{
        AbsoluteAxisCode as Axis, EventType, InputEvent, KeyCode,
        SynchronizationCode as Sync, raw_stream::RawDevice,
    };
    use std::{
        collections::BTreeMap,
        io,
        os::fd::AsRawFd,
        path::{Path, PathBuf},
    };

    const MAX_DEVICES: usize = 8;
    const MAX_CANDIDATES: usize = 64;
    const MAX_HOTPLUG: usize = 16;
    const MAX_BATCHES: usize = 4;
    const MAX_EVENTS: usize = 256;
    const KEYS: [KeyCode; 9] = [
        KeyCode::BTN_DPAD_UP,
        KeyCode::BTN_DPAD_DOWN,
        KeyCode::BTN_DPAD_LEFT,
        KeyCode::BTN_DPAD_RIGHT,
        KeyCode::BTN_SOUTH,
        KeyCode::BTN_EAST,
        KeyCode::BTN_START,
        KeyCode::BTN_SELECT,
        KeyCode::BTN_WEST,
    ];
    const AXES: [Axis; 4] =
        [Axis::ABS_X, Axis::ABS_Y, Axis::ABS_HAT0X, Axis::ABS_HAT0Y];

    #[derive(Debug, Clone, Copy)]
    struct Range {
        min: i32,
        max: i32,
    }
    impl Range {
        fn normalize(self, value: i32) -> f32 {
            let half = (f64::from(self.max) - f64::from(self.min)) / 2.0;
            if half <= 0.0 {
                return f32::NAN;
            }
            ((f64::from(value) - (f64::from(self.min) + half)) / half)
                .clamp(-1.0, 1.0) as f32
        }
    }
    #[derive(Debug, Default)]
    struct Physical {
        buttons: [bool; 9],
        axes: [f32; 4],
        ranges: [Option<Range>; 4],
    }
    impl Physical {
        fn read(device: &RawDevice) -> io::Result<Self> {
            let keys = device.get_key_state()?;
            let mut state = Self {
                buttons: KEYS.map(|key| keys.contains(key)),
                ..Self::default()
            };
            for (axis, info) in device.get_absinfo()? {
                if let Some(index) = AXES.iter().position(|a| *a == axis) {
                    let range = Range {
                        min: info.minimum(),
                        max: info.maximum(),
                    };
                    state.ranges[index] = Some(range);
                    state.axes[index] = range.normalize(info.value());
                }
            }
            Ok(state)
        }
        fn levels(&self) -> Levels {
            let mut buttons = self.buttons;
            buttons[0] |= self.axes[3] < -0.5;
            buttons[1] |= self.axes[3] > 0.5;
            buttons[2] |= self.axes[2] < -0.5;
            buttons[3] |= self.axes[2] > 0.5;
            Levels {
                buttons,
                stick: [self.axes[0], self.axes[1]],
            }
        }
        fn event(&mut self, event: InputEvent) {
            if event.event_type() == EventType::KEY
                && matches!(event.value(), 0 | 1)
            {
                if let Some(index) =
                    KEYS.iter().position(|k| k.0 == event.code())
                {
                    self.buttons[index] = event.value() == 1;
                }
            } else if event.event_type() == EventType::ABSOLUTE {
                if let Some(index) =
                    AXES.iter().position(|a| a.0 == event.code())
                    && let Some(range) = self.ranges[index]
                {
                    self.axes[index] = range.normalize(event.value());
                }
            }
        }
    }

    #[derive(Debug)]
    struct Pad {
        device: RawDevice,
        physical: Physical,
        held: Held,
        recovering: bool,
    }
    impl Pad {
        fn open(path: &Path) -> io::Result<Self> {
            let device = RawDevice::open(path)?;
            // Flatpak exposes /dev/input but not /run/udev/data, so the
            // ID_INPUT_JOYSTICK property can be absent for a usable pad.
            // Classify from kernel capabilities before reading any events;
            // keyboards, touchscreens and motion-only devices stay excluded.
            if !device.supported_keys().is_some_and(|keys| {
                keys.contains(KeyCode::BTN_SOUTH)
                    && keys.contains(KeyCode::BTN_EAST)
            }) {
                return Err(io::Error::from(io::ErrorKind::Unsupported));
            }
            let fd = device.as_raw_fd();
            // SAFETY: fd belongs to this live RawDevice. fcntl does not retain
            // the borrowed descriptor; no other thread accesses this device.
            let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
            if flags < 0
                || unsafe {
                    libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK)
                } < 0
            {
                return Err(io::Error::last_os_error());
            }
            let physical = Physical::read(&device)?;
            let held = Held::new(physical.levels());
            Ok(Self {
                device,
                physical,
                held,
                recovering: false,
            })
        }
        fn reseed(&mut self) -> io::Result<()> {
            self.physical = Physical::read(&self.device)?;
            self.held = Held::new(self.physical.levels());
            Ok(())
        }
        fn send(
            &mut self,
            sender: &mut mpsc::Sender<Packet>,
            now: Instant,
        ) -> bool {
            for packet in self.held.step(self.physical.levels(), now) {
                if let Err(error) = sender.try_send(packet) {
                    if error.is_disconnected() {
                        return false;
                    }
                    // Backpressure never queues catch-up actions or a pending
                    // activation. Held controls need release/neutral again.
                    self.held = Held::new(self.physical.levels());
                    break;
                }
            }
            true
        }
        fn pump(
            &mut self,
            sender: &mut mpsc::Sender<Packet>,
            stop: &AtomicBool,
        ) -> io::Result<bool> {
            for _ in 0..MAX_BATCHES {
                if stop.load(Ordering::Acquire) {
                    return Ok(false);
                }
                let read = self.device.fetch_events().map(|events| {
                    events.take(MAX_EVENTS + 1).collect::<Vec<_>>()
                });
                let events = match read {
                    Ok(events) => events,
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        if self.recovering {
                            self.reseed()?;
                            self.recovering = false;
                        }
                        return Ok(self.send(sender, Instant::now()));
                    }
                    Err(error)
                        if error.kind() == io::ErrorKind::Interrupted =>
                    {
                        return Ok(true);
                    }
                    Err(error) => return Err(error),
                };
                if events.is_empty() {
                    return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
                }
                if events.len() > MAX_EVENTS
                    || events.iter().any(|event| {
                        event.event_type() == EventType::SYNCHRONIZATION
                            && event.code() == Sync::SYN_DROPPED.0
                    })
                {
                    self.recovering = true;
                }
                if !self.recovering {
                    for event in events {
                        self.physical.event(event);
                        if !self.send(sender, Instant::now()) {
                            return Ok(false);
                        }
                    }
                }
            }
            // Flooded input is drained over bounded turns. Resume only after a
            // fresh kernel snapshot; never infer an edge from a lost event.
            self.recovering = true;
            Ok(true)
        }
    }

    fn eligible(device: &udev::Device) -> Option<PathBuf> {
        let path = device.devnode()?;
        let suffix = path.file_name()?.to_str()?.strip_prefix("event")?;
        (!suffix.is_empty() && suffix.bytes().all(|c| c.is_ascii_digit()))
            .then(|| path.to_owned())
    }
    fn attach(pads: &mut BTreeMap<PathBuf, Pad>, device: &udev::Device) {
        let Some(path) = eligible(device) else {
            return;
        };
        pads.remove(&path);
        if pads.len() >= MAX_DEVICES {
            return;
        }
        match Pad::open(&path) {
            Ok(pad) => {
                log::info!(
                    "Native gamepad connected: {}",
                    pad.device.name().unwrap_or("unnamed controller")
                );
                pads.insert(path, pad);
            }
            Err(error) if error.kind() == io::ErrorKind::Unsupported => {}
            Err(error) => {
                log::debug!("Gamepad input device could not open: {error}")
            }
        }
    }
    fn drive(
        stop: &AtomicBool,
        sender: &mut mpsc::Sender<Packet>,
    ) -> io::Result<()> {
        if stop.load(Ordering::Acquire) || sender.is_closed() {
            return Ok(());
        }
        // libudev's socket iterator is nonblocking and starts no helper thread.
        // Every native handle is local to this one joinable producer.
        let monitor = udev::MonitorBuilder::new()?
            .match_subsystem("input")?
            .listen()?;
        let mut pads = BTreeMap::new();
        let mut enumerator = udev::Enumerator::new()?;
        enumerator.match_subsystem("input")?;
        for device in enumerator
            .scan_devices()?
            .filter(|device| eligible(device).is_some())
            .take(MAX_CANDIDATES)
        {
            if stop.load(Ordering::Acquire) {
                return Ok(());
            }
            attach(&mut pads, &device);
        }
        while !stop.load(Ordering::Acquire) && !sender.is_closed() {
            for event in monitor.iter().take(MAX_HOTPLUG) {
                if stop.load(Ordering::Acquire) {
                    return Ok(());
                }
                match event.event_type() {
                    udev::EventType::Remove | udev::EventType::Unbind => {
                        if let Some(path) = event.devnode() {
                            pads.remove(path);
                        }
                    }
                    udev::EventType::Add
                    | udev::EventType::Change
                    | udev::EventType::Bind => {
                        attach(&mut pads, &event.device())
                    }
                    _ => {}
                }
            }
            let mut alive = true;
            pads.retain(|_, pad| match pad.pump(sender, stop) {
                Ok(true) => true,
                Ok(false) => {
                    alive = false;
                    false
                }
                Err(_) => false,
            });
            if !alive {
                break;
            }
            thread::park_timeout(POLL_INTERVAL);
        }
        Ok(())
    }
    pub(super) fn run(stop: Arc<AtomicBool>, mut sender: mpsc::Sender<Packet>) {
        if let Err(error) = drive(&stop, &mut sender) {
            log::warn!("Native gamepad transport unavailable: {error}");
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::common::focus::SpatialDirection;

        #[test]
        fn digital_and_hat_reports_share_one_held_direction_until_both_release()
        {
            let now = Instant::now();
            let mut physical = Physical::default();
            physical.ranges[2] = Some(Range { min: -1, max: 1 });
            let mut held = Held::new(physical.levels());
            physical.event(InputEvent::new(
                EventType::KEY.0,
                KeyCode::BTN_DPAD_LEFT.0,
                1,
            ));
            assert_eq!(
                held.step(physical.levels(), now),
                [Packet {
                    action: SpatialAction::Move(SpatialDirection::Left),
                    repeat: false,
                }]
            );
            physical.event(InputEvent::new(
                EventType::ABSOLUTE.0,
                Axis::ABS_HAT0X.0,
                -1,
            ));
            assert!(held.step(physical.levels(), now).is_empty());
            physical.event(InputEvent::new(
                EventType::KEY.0,
                KeyCode::BTN_DPAD_LEFT.0,
                0,
            ));
            assert_eq!(
                held.step(physical.levels(), now + Duration::from_secs(1)),
                [Packet {
                    action: SpatialAction::Move(SpatialDirection::Left),
                    repeat: true,
                }]
            );
            physical.event(InputEvent::new(
                EventType::ABSOLUTE.0,
                Axis::ABS_HAT0X.0,
                0,
            ));
            assert!(
                held.step(physical.levels(), now + Duration::from_secs(2))
                    .is_empty()
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::focus::SpatialDirection;

    #[test]
    fn scene_start_suppresses_held_commands_and_commands_never_repeat() {
        let start = Instant::now();
        let mut levels = Levels::default();
        levels.buttons[4..].fill(true);
        let mut held = Held::new(levels);
        assert!(held.step(levels, start + Duration::from_secs(1)).is_empty());
        levels.buttons.fill(false);
        assert!(held.step(levels, start + Duration::from_secs(2)).is_empty());
        levels.buttons[4..].fill(true);
        let packets = held.step(levels, start + Duration::from_secs(3));
        assert_eq!(
            packets.iter().map(|p| p.action).collect::<Vec<_>>(),
            [
                SpatialAction::Activate,
                SpatialAction::Back,
                SpatialAction::Menu,
                SpatialAction::Search,
                SpatialAction::Menu
            ]
        );
        assert!(packets.iter().all(|packet| !packet.repeat));
        assert!(
            held.step(levels, start + Duration::from_secs(30))
                .is_empty()
        );
    }

    #[test]
    fn held_stick_requires_neutral_and_delayed_poll_emits_no_repeat_burst() {
        let now = Instant::now();
        let mut levels = Levels {
            stick: [1.0, 0.0],
            ..Levels::default()
        };
        let mut held = Held::new(levels);
        assert!(held.step(levels, now).is_empty());
        levels.stick = [-1.0, 0.0];
        assert!(held.step(levels, now).is_empty());
        levels.stick = [0.1, -0.1];
        assert!(held.step(levels, now).is_empty());
        levels.stick = [1.0, 0.0];
        assert_eq!(
            held.step(levels, now),
            [Packet {
                action: SpatialAction::Move(SpatialDirection::Right),
                repeat: false
            }]
        );
        assert!(
            held.step(levels, now + Duration::from_millis(200))
                .is_empty()
        );
        assert_eq!(
            held.step(levels, now + Duration::from_secs(20)),
            [Packet {
                action: SpatialAction::Move(SpatialDirection::Right),
                repeat: true
            }]
        );
        assert!(held.step(levels, now + Duration::from_secs(20)).is_empty());
        levels.stick = [f32::NAN, 0.0];
        assert!(held.step(levels, now + Duration::from_secs(21)).is_empty());
        levels.stick = [1.0, 0.0];
        assert!(held.step(levels, now + Duration::from_secs(22)).is_empty());
    }

    #[test]
    fn rapid_direction_changes_and_new_connections_cannot_replay_held_input() {
        let now = Instant::now();
        let mut levels = Levels::default();
        let mut held = Held::new(levels);
        levels.buttons[2] = true;
        assert_eq!(held.step(levels, now).len(), 1);
        levels.buttons[2] = false;
        levels.buttons[3] = true;
        assert!(held.step(levels, now + Duration::from_millis(1)).is_empty());
        assert_eq!(
            held.step(levels, now + Duration::from_millis(100)),
            [Packet {
                action: SpatialAction::Move(SpatialDirection::Right),
                repeat: false
            }]
        );
        let mut reconnected = Held::new(levels);
        assert!(
            reconnected
                .step(levels, now + Duration::from_secs(5))
                .is_empty()
        );
        levels.buttons[3] = false;
        reconnected.step(levels, now + Duration::from_secs(6));
        levels.buttons[3] = true;
        assert_eq!(
            reconnected.step(levels, now + Duration::from_secs(7)).len(),
            1
        );
    }

    #[test]
    fn dropping_backpressured_stream_retires_and_joins_worker_without_hardware()
    {
        use std::sync::mpsc as sync;
        for _ in 0..3 {
            let (started, ready) = sync::channel();
            let retired = Arc::new(AtomicBool::new(false));
            let done = retired.clone();
            let worker = Worker::start(move |stop, mut sender| {
                for _ in 0..32 {
                    let _ = sender.try_send(Packet {
                        action: SpatialAction::Activate,
                        repeat: false,
                    });
                }
                started.send(()).unwrap();
                while !stop.load(Ordering::Acquire) {
                    thread::park_timeout(POLL_INTERVAL);
                }
                done.store(true, Ordering::Release);
            });
            ready.recv_timeout(Duration::from_secs(1)).unwrap();
            drop(worker);
            assert!(
                retired.load(Ordering::Acquire),
                "stream Drop must join, not detach, the worker"
            );
        }
    }
}
