//! Nonblocking snapshots of the configured default audio output.
//!
//! These probes describe the active PCM route, not a device's theoretical maximum
//! or encoded passthrough support. Explicit backend output devices must use their
//! own route facts instead. A missing or failed probe remains unknown.

use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

/// Read at playback start, independently of whether the device reports a
/// speaker layout. A screen reader alone says nothing about this preference.
pub(crate) fn prefers_audio_description() -> bool {
    #[cfg(target_os = "macos")]
    {
        macos::prefers_audio_description()
    }
    #[cfg(target_os = "windows")]
    {
        windows::prefers_audio_description()
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        false
    }
}

/// Current configured system output, distinct from the current media's channels.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AudioOutputLayout {
    /// Positive configured PCM channel count. Unknown is never forced to stereo.
    pub channels: Option<u32>,
    /// Opaque local output identity, useful for detecting route replacement.
    pub route_id: Option<String>,
}

/// Sampling is asynchronous so device service stalls cannot block the player.
#[derive(Debug)]
pub struct AudioOutputMonitor {
    value: AudioOutputLayout,
    pending: Option<Receiver<AudioOutputLayout>>,
    probe_started: Option<Instant>,
    next_probe: Instant,
}

impl Default for AudioOutputMonitor {
    fn default() -> Self {
        let mut monitor = Self {
            value: AudioOutputLayout::default(),
            pending: None,
            probe_started: None,
            next_probe: Instant::now(),
        };
        // Discover the route while the media demuxer is preparing its tracks.
        let _ = monitor.snapshot();
        monitor
    }
}

impl AudioOutputMonitor {
    /// Return the last completed sample and schedule a refresh when due.
    pub fn snapshot(&mut self) -> AudioOutputLayout {
        if let Some(receiver) = &self.pending {
            match receiver.try_recv() {
                Ok(value) => {
                    self.value = value;
                    self.pending = None;
                    self.probe_started = None;
                    self.next_probe = Instant::now() + Duration::from_secs(2);
                }
                Err(TryRecvError::Disconnected) => {
                    self.value = AudioOutputLayout::default();
                    self.pending = None;
                    self.probe_started = None;
                    self.next_probe = Instant::now() + Duration::from_secs(2);
                }
                Err(TryRecvError::Empty) => {
                    if self.probe_started.is_some_and(|start| {
                        start.elapsed() > Duration::from_secs(3)
                    }) {
                        // A stalled system service must not leave old route facts
                        // authoritative. Keep the one worker, avoiding thread leaks.
                        self.value = AudioOutputLayout::default();
                    }
                }
            }
        }
        if self.pending.is_none() && Instant::now() >= self.next_probe {
            let (send, receive) = mpsc::sync_channel(1);
            match std::thread::Builder::new()
                .name("ferrex-audio-route".into())
                .spawn(move || {
                    let _ = send.send(probe().unwrap_or_default());
                }) {
                Ok(_) => {
                    self.pending = Some(receive);
                    self.probe_started = Some(Instant::now());
                }
                Err(_) => {
                    self.next_probe = Instant::now() + Duration::from_secs(2)
                }
            }
        }
        self.value.clone()
    }

    /// Convenience accessor for hosts that do not need the output identity.
    pub fn channels(&mut self) -> Option<u32> {
        self.snapshot().channels
    }
}

fn sane_channels(channels: u32) -> Option<u32> {
    (1..=64).contains(&channels).then_some(channels)
}

fn probe() -> Option<AudioOutputLayout> {
    #[cfg(target_os = "linux")]
    {
        linux::probe()
    }
    #[cfg(target_os = "windows")]
    {
        windows::probe()
    }
    #[cfg(target_os = "macos")]
    {
        macos::probe()
    }
    #[cfg(not(any(
        target_os = "linux",
        target_os = "windows",
        target_os = "macos"
    )))]
    {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completed_route_replacement_changes_layout_and_failed_probe_clears_it() {
        let (send, receive) = mpsc::channel();
        send.send(AudioOutputLayout {
            channels: Some(6),
            route_id: Some("receiver".into()),
        })
        .unwrap();
        let mut monitor = AudioOutputMonitor {
            value: AudioOutputLayout {
                channels: Some(2),
                route_id: Some("headphones".into()),
            },
            pending: Some(receive),
            probe_started: Some(Instant::now()),
            next_probe: Instant::now() + Duration::from_secs(60),
        };
        assert_eq!(monitor.snapshot().channels, Some(6));
        assert_eq!(monitor.snapshot().route_id.as_deref(), Some("receiver"));
        let (send, receive) = mpsc::channel();
        drop(send);
        monitor.pending = Some(receive);
        assert_eq!(monitor.snapshot(), AudioOutputLayout::default());
    }

    #[test]
    fn pending_probe_retains_last_snapshot_without_waiting() {
        let (_send, receive) = mpsc::channel();
        let mut monitor = AudioOutputMonitor {
            value: AudioOutputLayout {
                channels: Some(2),
                route_id: None,
            },
            pending: Some(receive),
            probe_started: Some(Instant::now()),
            next_probe: Instant::now(),
        };
        assert_eq!(monitor.snapshot().channels, Some(2));
        assert!(monitor.pending.is_some());
    }

    #[test]
    fn stalled_service_expires_route_evidence_without_creating_more_workers() {
        let (_send, receive) = mpsc::channel();
        let mut monitor = AudioOutputMonitor {
            value: AudioOutputLayout {
                channels: Some(8),
                route_id: Some("old-receiver".into()),
            },
            pending: Some(receive),
            probe_started: Some(Instant::now() - Duration::from_secs(4)),
            next_probe: Instant::now(),
        };
        assert_eq!(monitor.snapshot(), AudioOutputLayout::default());
        assert!(monitor.pending.is_some());
    }
}
