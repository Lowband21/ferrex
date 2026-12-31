//! MPRIS 2.2 for the local play. Serve controls only. Opening a URI,
//! choosing a file and exiting the application remain in Ferrex.
//! https://specifications.freedesktop.org/mpris/latest/
use super::{Control, DomainMessage, Feed, Now, Request};
use futures::SinkExt;
use std::collections::HashMap;
use tokio::sync::{mpsc, watch};
use zbus::{
    connection::Builder,
    fdo,
    object_server::SignalEmitter,
    zvariant::{ObjectPath, OwnedValue, Str},
};

const ROOT: &str = "/org/mpris/MediaPlayer2";
const CLIENT: &str = "org.mpris.MediaPlayer2.Ferrex";

fn bus_name() -> String {
    // Flatpak grants this exact name to our app ID by default.
    // Keep independent players addressable on an ordinary desktop.
    if std::env::var("FLATPAK_ID").as_deref()
        == Ok("io.github.lowband21.FerrexPlayer")
    {
        "org.mpris.MediaPlayer2.io.github.lowband21.FerrexPlayer".into()
    } else {
        format!("{CLIENT}.instance{}", std::process::id())
    }
}

struct Application;

#[zbus::interface(name = "org.mpris.MediaPlayer2")]
impl Application {
    fn raise(&self) {}
    fn quit(&self) {}
    #[zbus(property)]
    fn identity(&self) -> &str {
        "Ferrex"
    }
    #[zbus(property)]
    fn has_track_list(&self) -> bool {
        false
    }
    #[zbus(property)]
    fn can_quit(&self) -> bool {
        false
    }
    #[zbus(property)]
    fn can_raise(&self) -> bool {
        false
    }
    #[zbus(property)]
    fn supported_uri_schemes(&self) -> Vec<String> {
        vec![]
    }
    #[zbus(property)]
    fn supported_mime_types(&self) -> Vec<String> {
        vec![]
    }
}

struct Player {
    feed: watch::Receiver<Option<Now>>,
    controls: mpsc::Sender<Request>,
}

fn track_id(now: &Now) -> ObjectPath<'static> {
    ObjectPath::try_from(format!(
        "/org/mpris/MediaPlayer2/play/track{}",
        now.token.simple()
    ))
    .expect("letters and a simple UUID make a valid object path")
}

fn metadata(now: &Now) -> HashMap<String, OwnedValue> {
    let mut values = HashMap::new();
    values.insert("mpris:trackid".into(), OwnedValue::from(track_id(now)));
    if let Some(micros) = now.duration {
        values.insert("mpris:length".into(), micros.into());
    }
    if let Some(name) = &now.title {
        values.insert(
            "xesam:title".into(),
            OwnedValue::from(Str::from(name.to_string())),
        );
    }
    values
}

impl Player {
    fn now(&self) -> fdo::Result<Now> {
        self.feed
            .borrow()
            .clone()
            .ok_or_else(|| fdo::Error::Failed("No local playback".into()))
    }

    fn send(&self, now: &Now, control: Control) -> fdo::Result<()> {
        self.controls
            .try_send(Request::new(now.token, control))
            .map_err(|_| {
                fdo::Error::Failed("Playback controls unavailable".into())
            })
    }

    async fn changed(
        &self,
        old: &Now,
        now: &Now,
        signal: &SignalEmitter<'_>,
    ) -> zbus::Result<()> {
        if old.paused != now.paused {
            self.playback_status_changed(signal).await?;
        }
        if old.token != now.token
            || old.duration != now.duration
            || old.title != now.title
        {
            self.metadata_changed(signal).await?;
        }
        if old.volume != now.volume {
            self.volume_changed(signal).await?;
        }
        if old.rate != now.rate {
            self.rate_changed(signal).await?;
        }
        if old.speed != now.speed {
            self.minimum_rate_changed(signal).await?;
            self.maximum_rate_changed(signal).await?;
        }
        if old.next != now.next {
            self.can_go_next_changed(signal).await?;
        }
        if old.previous != now.previous {
            self.can_go_previous_changed(signal).await?;
        }
        if old.seek != now.seek {
            self.can_seek_changed(signal).await?;
        }
        if now.jumped(old) || old.token != now.token && now.position > 0 {
            Self::seeked(signal, now.position).await?;
        }
        Ok(())
    }
}

#[zbus::interface(name = "org.mpris.MediaPlayer2.Player")]
impl Player {
    fn play(&self) -> fdo::Result<()> {
        self.send(&self.now()?, Control::Play)
    }
    fn pause(&self) -> fdo::Result<()> {
        self.send(&self.now()?, Control::Pause)
    }
    fn play_pause(&self) -> fdo::Result<()> {
        let n = self.now()?;
        self.send(
            &n,
            if n.paused {
                Control::Play
            } else {
                Control::Pause
            },
        )
    }
    fn stop(&self) -> fdo::Result<()> {
        self.send(&self.now()?, Control::Stop)
    }
    fn next(&self) -> fdo::Result<()> {
        let now = self.now()?;
        if !now.next {
            return Ok(());
        }
        self.send(&now, Control::Next)
    }
    fn previous(&self) -> fdo::Result<()> {
        let now = self.now()?;
        if !now.previous {
            return Ok(());
        }
        self.send(&now, Control::Previous)
    }
    fn seek(&self, offset: i64) -> fdo::Result<()> {
        let now = self.now()?;
        if !now.seek {
            return Ok(());
        }
        let next = now
            .at(std::time::Instant::now())
            .saturating_add(offset)
            .max(0);
        if now.duration.is_some_and(|d| next > d) {
            return if now.next {
                self.send(&now, Control::Next)
            } else {
                Ok(())
            };
        }
        self.send(&now, Control::Position(next))
    }
    fn set_position(
        &self,
        track: ObjectPath<'_>,
        position: i64,
    ) -> fdo::Result<()> {
        let now = self.now()?;
        if track == track_id(&now)
            && now.seek
            && position >= 0
            && now.duration.is_some_and(|d| position <= d)
        {
            self.send(&now, Control::Position(position))?;
        }
        Ok(())
    }

    #[zbus(signal)]
    async fn seeked(
        emitter: &SignalEmitter<'_>,
        position: i64,
    ) -> zbus::Result<()>;

    #[zbus(property)]
    fn playback_status(&self) -> &str {
        match self.feed.borrow().as_ref() {
            Some(n) if n.paused => "Paused",
            Some(_) => "Playing",
            None => "Stopped",
        }
    }
    #[zbus(property)]
    fn metadata(&self) -> HashMap<String, OwnedValue> {
        self.feed
            .borrow()
            .as_ref()
            .map(metadata)
            .unwrap_or_default()
    }
    #[zbus(property(emits_changed_signal = "false"))]
    fn position(&self) -> i64 {
        self.feed
            .borrow()
            .as_ref()
            .map_or(0, |n| n.at(std::time::Instant::now()))
    }
    #[zbus(property)]
    fn volume(&self) -> f64 {
        self.feed.borrow().as_ref().map_or(0., |n| n.volume)
    }
    #[zbus(property)]
    fn set_volume(&mut self, value: f64) -> fdo::Result<()> {
        if !value.is_finite() {
            return Err(fdo::Error::InvalidArgs(
                "Expected finite volume".into(),
            ));
        }
        self.send(&self.now()?, Control::Volume(value.clamp(0., 1.)))
    }
    #[zbus(property)]
    fn rate(&self) -> f64 {
        self.feed.borrow().as_ref().map_or(1., |n| n.rate)
    }
    #[zbus(property)]
    fn set_rate(&mut self, value: f64) -> fdo::Result<()> {
        let now = self.now()?;
        if value == 0. {
            return self.send(&now, Control::Pause);
        }
        if value == now.rate {
            return Ok(());
        }
        if !now.speed || !(0.5..=2.).contains(&value) {
            return Err(fdo::Error::InvalidArgs(
                "Unsupported playback rate".into(),
            ));
        }
        self.send(&now, Control::Speed(value))
    }
    #[zbus(property)]
    fn minimum_rate(&self) -> f64 {
        if self.feed.borrow().as_ref().is_some_and(|n| n.speed) {
            0.5
        } else {
            1.
        }
    }
    #[zbus(property)]
    fn maximum_rate(&self) -> f64 {
        if self.feed.borrow().as_ref().is_some_and(|n| n.speed) {
            2.
        } else {
            1.
        }
    }
    #[zbus(property)]
    fn can_go_next(&self) -> bool {
        self.feed.borrow().as_ref().is_some_and(|n| n.next)
    }
    #[zbus(property)]
    fn can_go_previous(&self) -> bool {
        self.feed.borrow().as_ref().is_some_and(|n| n.previous)
    }
    #[zbus(property)]
    fn can_seek(&self) -> bool {
        self.feed.borrow().as_ref().is_some_and(|n| n.seek)
    }
    #[zbus(property)]
    fn can_pause(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn can_play(&self) -> bool {
        true
    }
    #[zbus(property(emits_changed_signal = "false"))]
    fn can_control(&self) -> bool {
        true
    }
}

async fn connect(player: Player) -> zbus::Result<zbus::Connection> {
    Builder::session()?
        .name(bus_name())?
        .serve_at(ROOT, Application)?
        .serve_at(ROOT, player)?
        .build()
        .await
}

pub(super) fn listen(
    feed: &Feed,
) -> impl futures::Stream<Item = DomainMessage> + Send + 'static + use<> {
    let mut feed = feed.rx.clone();
    iced::stream::channel(8, async move |mut events| {
        let Some(mut last) = feed.borrow_and_update().clone() else {
            return;
        };
        if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
            return;
        }
        let (tx, mut inputs) = mpsc::channel(16);
        let player = Player {
            feed: feed.clone(),
            controls: tx,
        };
        let Ok(connection) = connect(player).await else {
            return;
        };
        let Ok(interface) = connection
            .object_server()
            .interface::<_, Player>(ROOT)
            .await
        else {
            return;
        };
        loop {
            tokio::select! {
                request=inputs.recv()=>{
                    let Some(request)=request else{return};
                    if events.send(DomainMessage::MediaControl(request)).await.is_err(){return;}
                }
                changed=feed.changed()=>{
                    if changed.is_err(){return;}
                    let Some(now)=feed.borrow_and_update().clone()else{return};
                    if interface.get().await.changed(&last,&now,interface.signal_emitter()).await.is_err(){
                        return;
                    }
                    last=now;
                }
            }
        }
    })
}

#[cfg(test)]
mod tests;
