//! Local display preferences and analysis. Neither the samples nor the
//! selected display ever travel to the server or a shared session.
mod shader;
pub(in super::super) mod live;
#[cfg(test)]
mod tests;
use serde::{Deserialize, Serialize};

#[derive(
    Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize,
)]
#[serde(default)]
pub(crate) struct Preferences {
    pub effect: Effect,
    pub palette: Palette,
    pub sensitivity: Sensitivity,
    pub motion: Motion,
}

#[repr(u32)]
#[derive(
    Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize,
)]
pub(crate) enum Effect {
    Bar = 0,
    #[default]
    CircleSplit = 1,
    String = 2,
    Wave = 3,
    Polygon = 4,
}

impl Effect {
    pub(crate) const ALL: [Self; 5] = [
        Self::Bar,
        Self::CircleSplit,
        Self::String,
        Self::Wave,
        Self::Polygon,
    ];
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Bar => "Bar",
            Self::CircleSplit => "Circle Split",
            Self::String => "String",
            Self::Wave => "Wave",
            Self::Polygon => "Polygon",
        }
    }
}

#[derive(
    Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize,
)]
pub(crate) enum Palette {
    #[default]
    Ember,
    Ocean,
    Iridescent,
    Monochrome,
}

impl Palette {
    fn colors(self) -> [[f32; 4]; 3] {
        let stops: [[u8; 3]; 3] = match self {
            Self::Ember => [[88, 24, 94], [234, 95, 68], [255, 223, 156]],
            Self::Ocean => [[21, 44, 140], [28, 174, 211], [167, 255, 218]],
            Self::Iridescent => {
                [[50, 32, 120], [212, 93, 238], [131, 248, 235]]
            }
            Self::Monochrome => [[0, 0, 0], [128, 128, 128], [255, 255, 255]],
        };
        stops.map(|rgb| {
            let [r, g, b] = rgb.map(|channel| f32::from(channel) / 255.);
            [r, g, b, 1.]
        })
    }
    pub(crate) fn next(self) -> Self {
        match self {
            Self::Ember => Self::Ocean,
            Self::Ocean => Self::Iridescent,
            Self::Iridescent => Self::Monochrome,
            Self::Monochrome => Self::Ember,
        }
    }
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Ember => "Ember",
            Self::Ocean => "Ocean",
            Self::Iridescent => "Iridescent",
            Self::Monochrome => "Monochrome",
        }
    }
}

#[derive(
    Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize,
)]
pub(crate) enum Sensitivity {
    Low,
    #[default]
    Normal,
    High,
}

impl Sensitivity {
    pub(crate) fn next(self) -> Self {
        match self {
            Self::Low => Self::Normal,
            Self::Normal => Self::High,
            Self::High => Self::Low,
        }
    }
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Low => "Low sensitivity",
            Self::Normal => "Normal sensitivity",
            Self::High => "High sensitivity",
        }
    }
    fn gain(self) -> f32 {
        match self {
            Self::Low => 0.65,
            Self::Normal => 1.,
            Self::High => 1.5,
        }
    }
}

#[derive(
    Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize,
)]
pub(crate) enum Motion {
    #[default]
    Normal,
    Gentle,
    Frozen,
}

impl Motion {
    pub(crate) fn next(self) -> Self {
        match self {
            Self::Normal => Self::Gentle,
            Self::Gentle => Self::Frozen,
            Self::Frozen => Self::Normal,
        }
    }
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Normal => "Full motion",
            Self::Gentle => "Less motion",
            Self::Frozen => "Motion off",
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Stereo {
    left: [f32; 64],
    right: [f32; 64],
}

#[derive(Default)]
struct Frames {
    last: Option<(u64, std::time::Duration, Stereo)>,
}

impl Frames {
    fn update(
        &mut self,
        epoch: u64,
        at: std::time::Duration,
        mut next: Stereo,
        motion: Motion,
    ) {
        if let Some((previous, time, prior)) = self.last
            && previous == epoch
        {
            let Some(delta) = at.checked_sub(time) else {
                return;
            };
            if delta.is_zero() || motion == Motion::Frozen {
                return;
            }
            // Timestamp-based release, independent of UI or mpv polling rate.
            // Never interpolate across a discontinuity.
            if delta.as_millis() < 500 {
                let blend = |new: &mut [f32; 64], old: &[f32; 64]| {
                    for (value, &was) in new.iter_mut().zip(old) {
                        let duration = match motion {
                            Motion::Gentle => 0.34,
                            _ if *value > was => 0.025,
                            _ => 0.105,
                        };
                        let weight = (-delta.as_secs_f32() / duration).exp();
                        *value += (was - *value) * weight;
                    }
                };
                blend(&mut next.left, &prior.left);
                blend(&mut next.right, &prior.right);
            }
        }
        self.last = Some((epoch, at, next));
    }
}
