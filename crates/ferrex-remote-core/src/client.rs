//! Bounded native client boundary around the existing remote rules.
//!
//! Contexts are host-authenticated facts, not values accepted from a socket.
//! The connection generation changes on every replacement socket; the authority
//! epoch changes on account/server/logout/access changes, never token refresh.
use crate::{
    follow::{Acquisition, Act, Lead, Sample},
    wire::{Device, DeviceKey, OwnerRev, PlaybackTimeline, Roster, SessionId},
};
use uuid::Uuid;

pub const WINDOW_MAX: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct RemoteContext {
    pub server: String,
    pub account: Uuid,
    pub epoch: u64,
    pub connection: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct RosterPage {
    pub boot: Uuid,
    pub revision: u64,
    pub offset: u64,
    pub total: u64,
    pub devices: Vec<Device>,
    pub has_more: bool,
}

/// Keeps the whole authoritative roster; only the foreign crossings are paged.
/// No output device becomes invisible because its roster is larger than a page.
#[derive(Debug)]
pub struct RosterStore {
    context: RemoteContext,
    device: DeviceKey,
    boot: Option<Uuid>,
    roster: Option<Roster>,
    closed: bool,
}
impl RosterStore {
    pub fn new(context: RemoteContext, device: DeviceKey) -> Self {
        Self {
            context,
            device,
            boot: None,
            roster: None,
            closed: false,
        }
    }
    pub fn matches_context(&self, context: &RemoteContext) -> bool {
        !self.closed && context == &self.context
    }
    pub fn close(&mut self) {
        self.closed = true;
        self.boot = None;
        self.roster = None;
    }
    pub fn welcomed(&self) -> bool {
        self.boot.is_some()
    }
    pub fn welcome(
        &mut self,
        context: &RemoteContext,
        you: DeviceKey,
        boot: Uuid,
    ) -> bool {
        if !self.matches_context(context)
            || you != self.device
            || you.account_id != context.account
            || self.boot.is_some_and(|current| current != boot)
        {
            return false;
        }
        self.boot = Some(boot);
        true
    }
    pub fn apply(&mut self, context: &RemoteContext, roster: Roster) -> bool {
        if !self.matches_context(context)
            || Some(roster.boot_id) != self.boot
            || self
                .roster
                .as_ref()
                .is_some_and(|old| roster.rev <= old.rev)
        {
            return false;
        }
        self.roster = Some(roster);
        true
    }
    /// The caller supplies the first page's boot/revision for every later page;
    /// a changed snapshot returns None, so pages from different revisions cannot
    /// be silently concatenated. `offset=0` also requires the expected revision.
    pub fn page(
        &self,
        boot: Uuid,
        revision: u64,
        offset: u64,
    ) -> Option<RosterPage> {
        let roster = self.roster.as_ref()?;
        if roster.boot_id != boot || roster.rev != revision {
            return None;
        }
        let offset_usize = usize::try_from(offset).ok()?;
        if offset_usize > roster.devices.len() {
            return None;
        }
        let end = offset_usize
            .saturating_add(WINDOW_MAX)
            .min(roster.devices.len());
        Some(RosterPage {
            boot,
            revision,
            offset,
            total: roster.devices.len() as u64,
            devices: roster.devices[offset_usize..end].to_vec(),
            has_more: end < roster.devices.len(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct FollowContext {
    pub remote: RemoteContext,
    pub session: SessionId,
    pub owner_revision: OwnerRev,
    pub item: Uuid,
    pub command: Uuid,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct FollowStep {
    /// Every effect carries the exact authority/command it may act on.
    pub context: FollowContext,
    pub actions: Vec<Act>,
    pub lead: Lead,
    pub measured: Option<PlaybackTimeline>,
    pub done: bool,
}

#[derive(Debug)]
pub struct FollowDriver {
    context: FollowContext,
    acquisition: Acquisition,
    lead: Lead,
    last_us: u64,
    cancelled: bool,
}
impl FollowDriver {
    pub fn new(
        context: FollowContext,
        leader: PlaybackTimeline,
        now_us: u64,
        lead: Lead,
    ) -> Self {
        Self {
            context,
            acquisition: Acquisition::new(leader, now_us),
            lead,
            last_us: now_us,
            cancelled: false,
        }
    }
    pub fn cancel(&mut self) {
        self.cancelled = true;
    }
    pub fn retarget(
        &mut self,
        context: &FollowContext,
        leader: PlaybackTimeline,
        now_us: u64,
    ) -> bool {
        if self.cancelled
            || context != &self.context
            || now_us < self.last_us
            || leader.clock_id != self.acquisition.leader().clock_id
        {
            return false;
        }
        self.last_us = now_us;
        self.acquisition.retarget(leader, now_us);
        true
    }
    pub fn step(
        &mut self,
        context: &FollowContext,
        now_us: u64,
        sample: Option<Sample>,
    ) -> Option<FollowStep> {
        if context != &self.context {
            return None;
        }
        self.advance(now_us, sample)
    }
    /// `step` under the context this driver was created with, for a host that
    /// holds the driver per command and would otherwise cross that same
    /// context on every step. Cancellation and time order still apply.
    pub fn advance(
        &mut self,
        now_us: u64,
        sample: Option<Sample>,
    ) -> Option<FollowStep> {
        if self.cancelled || now_us < self.last_us {
            return None;
        }
        self.last_us = now_us;
        let sample = sample.filter(|sample| {
            sample.requested_us <= sample.server_us
                && sample.server_us <= now_us
        });
        let actions = self.acquisition.step(now_us, sample, &mut self.lead);
        Some(FollowStep {
            context: self.context.clone(),
            actions,
            lead: self.lead,
            measured: self.acquisition.measured_timeline(now_us),
            done: self.acquisition.is_done(),
        })
    }
}
