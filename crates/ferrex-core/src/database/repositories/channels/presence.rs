//! The saved channel selection outlives its player. Only a correlated
//! delivery may renew presence. Keep this private extension in the locked
//! mode document so a heartbeat and a new owner can never pass each other.
//! Receipts, public mode snapshots and history contain no expiry clocks.
use super::*;

// Leave room for media preparation, then tolerate missed four-second samples,
// buffering and short reconnects. A quiet, attached pause also sends samples.
const OPENING_SECONDS: i64 = 45;
const ATTACHED_SECONDS: i64 = 24;

/// A server-internal proof of the selected delivery. Never expose a device
/// or a deadline to a joining account. The hub compares two samples from
/// the same launch before suggesting that a viewer interrupt another screen.
#[derive(Debug, Clone, Copy)]
pub struct ChannelPresence {
    pub device: Uuid,
    pub room: Option<Uuid>,
    pub launch: Uuid,
    pub stamp: i64,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub(super) struct Renderer {
    launch: Uuid,
    generation: u64,
    until: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) room: Option<Uuid>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) ended: bool,
    /// A replacement screen may be checking a step which already committed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) advanced_from: Option<Uuid>,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Selection {
    #[serde(flatten)]
    pub mode: ChannelMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renderer: Option<Renderer>,
}

impl Selection {
    pub(super) fn occupied(&self, now: i64) -> bool {
        self.mode.active_channel_id.is_some()
            && self.renderer.is_some_and(|r| {
                r.generation == self.mode.generation && r.until > now
            })
    }

    pub fn require_idle(
        &self,
        revision: u64,
    ) -> std::result::Result<(), &'static str> {
        if self.mode.revision != revision {
            return Err("channel_mode_revision_changed");
        }
        if self.occupied(Utc::now().timestamp()) {
            return Err("channel_playback_owned_by_another_device");
        }
        Ok(())
    }

    fn renew(
        &mut self,
        device: Uuid,
        channel: Uuid,
        launch: Uuid,
        now: i64,
    ) -> bool {
        if self.mode.active_channel_id != Some(channel)
            || self.mode.device_id != Some(device)
        {
            return false;
        }
        let Some(renderer) = self.renderer.as_mut() else {
            return false;
        };
        if renderer.room.is_some()
            || renderer.generation != self.mode.generation
            || renderer.launch != launch
        {
            return false;
        }
        renderer.until = now + ATTACHED_SECONDS;
        true
    }
}

impl Renderer {
    fn new(launch: Uuid, generation: u64, seconds: i64) -> Self {
        Self {
            launch,
            generation,
            until: Utc::now().timestamp() + seconds,
            room: None,
            ended: false,
            advanced_from: None,
        }
    }

    pub(super) fn matches_play(&self, room: Uuid, occurrence: Uuid) -> bool {
        self.room == Some(room)
            && Uuid::new_v5(&room, self.launch.as_bytes()) == occurrence
    }

    pub(super) fn is_output(&self, launch: Uuid, generation: u64) -> bool {
        self.room.is_none()
            && self.until != 0
            && self.launch == launch
            && self.generation == generation
    }

    /// Used only by an authorized room heartbeat. Never manufacture a
    /// position or revive a released renderer when playing an insert.
    pub(super) fn holds_room(&self, room: Uuid) -> bool {
        // A retired renderer cannot renew its own lease.
        self.room == Some(room) && self.until != 0
    }

    pub(super) fn renew_room(&mut self, room: Uuid) -> bool {
        if !self.holds_room(room) {
            return false;
        }
        self.until = Utc::now().timestamp() + ATTACHED_SECONDS;
        true
    }

    pub(super) fn private<M>(
        ticket: &ChannelPlaybackTicket<M>,
        room: Uuid,
        ended: bool,
    ) -> Self {
        Self {
            room: Some(room),
            ended,
            ..Self::opening(ticket)
        }
    }

    pub fn opening<M>(ticket: &ChannelPlaybackTicket<M>) -> Self {
        Self::new(
            ticket.directive_id,
            ticket.server_generation,
            OPENING_SECONDS,
        )
    }

    // A personal pause advances the generation and removes its executable
    // ticket. The retained player continues to report the original launch.
    pub fn observed<M>(
        ticket: &ChannelPlaybackTicket<M>,
        mode: &ChannelMode,
    ) -> Self {
        Self::new(ticket.directive_id, mode.generation, ATTACHED_SECONDS)
    }
}

pub(super) async fn save(
    tx: &mut Transaction<'_, Postgres>,
    owner: Uuid,
    mode: &ChannelMode,
    renderer: Option<Renderer>,
) -> Result<()> {
    let document = serde_json::to_value(Selection {
        mode: mode.clone(),
        renderer: renderer.filter(|r| {
            mode.active_channel_id.is_some() && mode.generation == r.generation
        }),
    })?;
    sqlx::query!("UPDATE channel_modes SET document=$2,updated_at=now() WHERE owner_id=$1", owner, document)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

impl PostgresChannelRepository {
    /// A closed room can still be draining an issued Stop. A solo start
    /// may acquire its place before that expires. Keep its mode revision
    /// unchanged so the subsequent guarded idle claim uses the same fence.
    pub async fn retire_private_presence(
        &self,
        owner: Uuid,
        room: Uuid,
    ) -> Result<bool> {
        let mut tx = self.pool.begin().await?;
        let selection = self.lock_selection(owner, &mut tx).await?;
        let Some(mut renderer) =
            selection.renderer.filter(|r| r.room == Some(room))
        else {
            return Ok(false);
        };
        renderer.until = 0;
        save(&mut tx, owner, &selection.mode, Some(renderer)).await?;
        tx.commit().await?;
        Ok(true)
    }

    /// Inform the correlated local-start reply. The command repeats this
    /// check under the writer lock, even if the reader saw an idle account.
    pub async fn channel_presence(
        &self,
        owner: Uuid,
    ) -> Result<Option<ChannelPresence>> {
        let value = sqlx::query_scalar!(
            "SELECT document FROM channel_modes WHERE owner_id=$1",
            owner
        )
        .fetch_optional(&self.pool)
        .await?;
        let Some(value) = value else { return Ok(None) };
        let selection: Selection = serde_json::from_value(value)?;
        Ok(match (selection.mode.device_id, selection.renderer) {
            (Some(device), Some(renderer))
                if selection.occupied(Utc::now().timestamp()) =>
            {
                Some(ChannelPresence {
                    device,
                    room: renderer.room,
                    launch: renderer.launch,
                    stamp: renderer.until,
                })
            }
            _ => None,
        })
    }

    /// This is a liveness signal only. A delayed sample cannot allocate a
    /// player, acquire ownership, update a bookmark or revive a replaced ticket.
    pub async fn channel_rendering(
        &self,
        owner: Uuid,
        device: Uuid,
        channel: Uuid,
        launch: Uuid,
    ) -> Result<bool> {
        let mut tx = self.pool.begin().await?;
        let value = sqlx::query_scalar!(
            "SELECT document FROM channel_modes WHERE owner_id=$1 FOR UPDATE",
            owner
        )
        .fetch_optional(&mut *tx)
        .await?;
        let Some(value) = value else { return Ok(false) };
        let mut selection: Selection = serde_json::from_value(value)?;
        if !selection.renew(device, channel, launch, Utc::now().timestamp()) {
            return Ok(false);
        }
        save(&mut tx, owner, &selection.mode, selection.renderer).await?;
        tx.commit().await?;
        Ok(true)
    }
}
