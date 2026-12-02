//! A stride has two intervals: left contact to right, then right to left.
use super::{AnimationNodeIndex, AnimationPlayer, BoundState};
use bevy::prelude::*;
use serde::{Deserialize, Serialize};

/// Positions of the left and right foot strikes in a single looping clip.
#[derive(Reflect, Serialize, Deserialize, Debug, Default, Clone, Copy, PartialEq)]
#[reflect(Default)]
#[type_path = "jackdaw_animation_runtime::graph"]
pub struct GaitContacts {
    /// Left strike as a fraction of the loop, in [0, 1).
    pub left: f32,
    /// Right strike in the same units; it may precede the left strike.
    pub right: f32,
}

impl GaitContacts {
    /// Whether both strikes describe distinct, representable phase intervals.
    pub fn valid(self) -> bool {
        (0.0..1.0).contains(&self.left)
            && (0.0..1.0).contains(&self.right)
            && self.split() > 0.0
            && self.split() < 1.0
    }

    fn split(self) -> f64 {
        (f64::from(self.right) - f64::from(self.left)).rem_euclid(1.0)
    }
}

/// Phase zero is left contact, one is right, and two begins the next cycle.
/// Keep whole cycles when converting so a wrap also yields the correct speed.
fn time_at(phase: f64, split: f64) -> f64 {
    let cycle = (phase / 2.0).floor();
    let part = phase - 2.0 * cycle;
    cycle
        + if part < 1.0 {
            part * split
        } else {
            split + (part - 1.0) * (1.0 - split)
        }
}

fn phase_at(time: f64, split: f64) -> f64 {
    let cycle = time.floor();
    let part = time - cycle;
    2.0 * cycle
        + if part < split {
            part / split
        } else {
            1.0 + (part - split) / (1.0 - split)
        }
}

/// The foot entering its support interval.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GaitFoot {
    /// Left foot.
    Left,
    /// Right foot.
    Right,
}

/// One contact from the shared gait clock. If a tick spans multiple full strides,
/// count includes all contacts of this foot in that tick.
#[derive(Message, Debug)]
pub struct GaitFootstep {
    /// Entity owning the animation graph.
    pub entity: Entity,
    /// Foot that crossed its authored contact.
    pub foot: GaitFoot,
    /// Number of crossings for this foot during the update.
    pub count: u32,
}

pub(super) fn synchronize(
    state: &mut BoundState,
    weights: &[f32],
    parameter: f32,
    player: &mut AnimationPlayer,
    dt: f32,
    emit: &mut impl FnMut(AnimationNodeIndex, GaitFoot, u32),
) {
    let mut duration = 0.0;
    let mut stride = 0.0;
    let mut calibrated = true;
    let mut left_span = 0.0;
    let mut total = 0.0;
    let mut anchor = None;
    let mut highest = 0.0;
    for (clip, &weight) in state.clips.iter().zip(weights) {
        let Some(contacts) = clip.contacts else {
            continue;
        };
        if clip.duration <= 0.0 || weight <= 0.0 {
            continue;
        }
        let share = f64::from(weight);
        calibrated &= clip.stride_metres.is_finite() && clip.stride_metres > 0.0;
        stride += share * f64::from(clip.stride_metres);
        total += share;
        duration += share * f64::from(clip.duration);
        left_span += share * f64::from(clip.duration) * contacts.split();
        if weight > highest {
            anchor = Some((clip, contacts));
            highest = weight;
        }
    }
    let Some((clip, contacts)) = anchor else {
        if state.gait_phase.take().is_some() {
            for c in &state.clips {
                if c.contacts.is_some()
                    && let Some(active) = player.animation_mut(c.node)
                {
                    active.set_speed(state.speed);
                }
            }
        }
        return;
    };
    let Some(active) = player.animation(clip.node) else {
        return;
    };
    if active.is_paused() || dt <= 0.0 || !state.speed.is_finite() {
        return;
    }
    let phase = state.gait_phase.unwrap_or_else(|| {
        let time =
            f64::from(active.seek_time()) / f64::from(clip.duration) - f64::from(contacts.left);
        phase_at(time.rem_euclid(1.0), contacts.split())
    });
    let split = left_span / duration;
    // An in-place idle contributes zero travel. Retain the raw moving weights
    // so blending in idle scales stride distance as well as pose amplitude.
    let cycles_per_second = if calibrated && stride > 0.0 && parameter.is_finite() {
        f64::from(parameter.abs()) / stride
    } else {
        total / duration
    };
    let next = phase_at(
        time_at(phase, split) + f64::from(dt) * f64::from(state.speed) * cycles_per_second,
        split,
    );
    for clip in &state.clips {
        let Some(c) = clip.contacts else { continue };
        if clip.duration <= 0.0 {
            continue;
        }
        if let Some(active) = player.animation_mut(clip.node) {
            let from = time_at(phase, c.split());
            let to = time_at(next, c.split());
            let seconds = f64::from(clip.duration);
            active.set_seek_time(((f64::from(c.left) + from).rem_euclid(1.0) * seconds) as f32);
            active.set_speed(((to - from) * seconds / f64::from(dt)) as f32);
        }
    }
    state.gait_phase = Some(next.rem_euclid(2.0));
    for (offset, foot) in [(0.0, GaitFoot::Left), (1.0, GaitFoot::Right)] {
        let a = (phase - offset) / 2.0;
        let b = (next - offset) / 2.0;
        let count = if next >= phase {
            b.floor() - a.floor()
        } else {
            a.ceil() - b.ceil()
        };
        if count > 0.0 {
            emit(state.node, foot, count as u32);
        }
    }
}
