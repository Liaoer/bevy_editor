//! A short, horizontal toe plant on an explicitly authored two-bone leg.
use super::{
    AnimationGraphBound, AnimationGraphHandle, AnimationGraphPlayback, GaitFoot, GaitFootstep,
};
use bevy::{app::AnimationSystems, prelude::*};
use serde::{Deserialize, Serialize};

/// Toe-base nodes of direct thigh → shin → ankle → toe chains in the bound skeleton.
#[derive(Reflect, Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[reflect(Default)]
#[type_path = "jackdaw_animation_runtime::graph"]
pub struct FootLock {
    /// Unique name of the left toe base under the animation player.
    pub left_toe: String,
    /// Unique name of the right toe base under the animation player.
    pub right_toe: String,
    /// Duration in seconds for an eased-out release. Omit to use the original
    /// 80 ms smoothstep. The contact hold is independent of this setting.
    #[serde(default)]
    pub ease_out_release_seconds: Option<f32>,
    /// Fade the horizontal offset at the end of the hold along its original
    /// direction, with eased ends and a constant-speed middle. Uses the same
    /// release duration. Disabled graphs keep tracking the live toe offset.
    #[serde(default)]
    pub fade_held_offset: bool,
    /// Use the held-offset release budget to oppose horizontal toe travel when
    /// enough travel remains to finish the release on time.
    #[serde(default)]
    pub align_release_to_travel: bool,
}

const HOLD: f32 = 0.100;
const RELEASE: f32 = 0.080;
const MAX_CORRECTION: f32 = 0.060;

#[derive(Clone, Copy, Debug)]
pub(super) enum Release {
    Smoothstep,
    EaseOut(f32),
    HeldOffset(f32),
    TravelAligned(f32),
}

impl Release {
    pub(super) fn from_lock(lock: &FootLock) -> Self {
        let profile = Self::from_seconds(lock.ease_out_release_seconds);
        if lock.fade_held_offset && lock.align_release_to_travel {
            Self::TravelAligned(profile.duration())
        } else if lock.fade_held_offset {
            Self::HeldOffset(profile.duration())
        } else {
            profile
        }
    }

    fn from_seconds(seconds: Option<f32>) -> Self {
        seconds
            .filter(|s| s.is_finite() && *s > 0.0)
            .map_or(Self::Smoothstep, Self::EaseOut)
    }

    fn duration(self) -> f32 {
        match self {
            Self::Smoothstep => RELEASE,
            Self::EaseOut(seconds) | Self::HeldOffset(seconds) | Self::TravelAligned(seconds) => {
                seconds
            }
        }
    }

    fn weight(self, elapsed: f32) -> f32 {
        let t = ((elapsed - HOLD) / self.duration()).clamp(0.0, 1.0);
        match self {
            Self::Smoothstep => 1.0 - t * t * (3.0 - 2.0 * t),
            Self::HeldOffset(_) | Self::TravelAligned(_) => {
                // Integral of a trapezoidal speed curve, normalized to travel
                // exactly one unit. The first and last sixth ease in and out.
                const RAMP: f32 = 1.0 / 6.0;
                let speed = 1.0 / (1.0 - RAMP);
                if t < RAMP {
                    1.0 - speed * t * t / (2.0 * RAMP)
                } else if t <= 1.0 - RAMP {
                    1.0 - speed * (t - RAMP / 2.0)
                } else {
                    speed * (1.0 - t).powi(2) / (2.0 * RAMP)
                }
            }
            Self::EaseOut(_) => {
                // Ease into a quadratic decay with zero slope at both ends.
                // Early unloading offsets the growing toe-to-anchor distance at lift-off.
                let progress = t * t / (t + 0.05 * (1.0 - t));
                (1.0 - progress).powi(2)
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Leg {
    parent: Entity,
    joints: [Entity; 4],
    release: Release,
}

impl Leg {
    pub(super) fn entities_mut(&mut self) -> impl Iterator<Item = &mut Entity> {
        std::iter::once(&mut self.parent).chain(&mut self.joints)
    }

    pub(super) fn resolve(
        root: Entity,
        toe: &str,
        release: Release,
        children: &Query<&Children>,
        names: &Query<&Name>,
        parents: &Query<&ChildOf>,
    ) -> Option<Self> {
        let hits = crate::descendants_named(root, toe, children, names);
        let &[toe] = hits.as_slice() else { return None };
        let parent = |e| parents.get(e).ok().map(ChildOf::parent);
        let ankle = parent(toe)?;
        let knee = parent(ankle)?;
        let hip = parent(knee)?;
        if [hip, knee, ankle].contains(&root) {
            return None;
        }
        Some(Self {
            parent: parent(hip)?,
            joints: [hip, knee, ankle, toe],
            release,
        })
    }
}

#[derive(Debug)]
pub(super) struct Plant {
    state: usize,
    pub(super) leg: Leg,
    anchor: Vec3,
    captured_at: std::time::Duration,
    hold_sample: HoldSample,
}

/// Last world-space target during the hold; frozen at the boundary for release.
#[derive(Debug, Default)]
struct HoldSample {
    last: Option<ReleaseSample>,
    elapsed: f32,
    offset: Vec3,
}

#[derive(Debug, Clone, Copy, Default)]
struct ReleaseSample {
    elapsed: f32,
    raw_offset: Vec3,
    correction: Vec3,
    steered: bool,
}

// Same peak speed and initial ramp as the straight release. A shorter closing
// ramp leaves up to five percent of a stride correction available for steering.
fn travel_capacity(t: f32) -> f32 {
    const RAMP_IN: f32 = 1.0 / 6.0;
    const RAMP_OUT: f32 = 1.0 / 12.0;
    const SPEED: f32 = 1.2;
    let t = t.clamp(0.0, 1.0);
    if t < RAMP_IN {
        SPEED * t * t / (2.0 * RAMP_IN)
    } else if t <= 1.0 - RAMP_OUT {
        SPEED * (t - RAMP_IN / 2.0)
    } else {
        1.05 - SPEED * (1.0 - t).powi(2) / (2.0 * RAMP_OUT)
    }
}

// Closest reachable correction to the desired toe plant. It must lie within
// this frame's travel of the last output and the remaining travel of zero.
fn reachable_correction(start: Vec3, desired: Vec3, step: f32, remaining: f32) -> Vec3 {
    let travel = start + (desired - start).clamp_length_max(step);
    if travel.length() <= remaining {
        return travel;
    }
    let end = desired.clamp_length_max(remaining);
    if end.distance(start) <= step {
        return end;
    }
    let length = start.length();
    if length <= f32::EPSILON {
        return travel.clamp_length_max(remaining);
    }
    let axis = start / length;
    let along = ((length * length + remaining * remaining - step * step) / (2.0 * length))
        .clamp(-remaining, remaining);
    let tangent = (desired - axis * desired.dot(axis)).normalize_or_zero();
    axis * along + tangent * (remaining * remaining - along * along).max(0.0).sqrt()
}

impl HoldSample {
    fn correction(&mut self, release: Release, elapsed: f32, offset: Vec3) -> Vec3 {
        let current = offset.clamp_length_max(MAX_CORRECTION);
        if !matches!(release, Release::HeldOffset(_) | Release::TravelAligned(_)) {
            return current * release.weight(elapsed);
        }
        if elapsed <= HOLD {
            self.elapsed = elapsed;
            self.offset = current;
        } else if self.elapsed < HOLD {
            // A frame can straddle the boundary. Sample the offset at the end
            // of the hold, rather than freezing the following swing pose.
            let t = (HOLD - self.elapsed) / (elapsed - self.elapsed);
            self.offset = self.offset.lerp(current, t);
            self.elapsed = HOLD;
        }
        let straight = self.offset * release.weight(elapsed);
        let Release::TravelAligned(duration) = release else {
            return straight;
        };
        let mut last = self.last.unwrap_or_default();
        if elapsed <= HOLD {
            self.last = Some(ReleaseSample {
                elapsed,
                raw_offset: offset,
                correction: straight,
                steered: false,
            });
            return straight;
        }
        if last.elapsed < HOLD {
            let fraction = (HOLD - last.elapsed) / (elapsed - last.elapsed);
            last.raw_offset = last.raw_offset.lerp(offset, fraction);
            last.elapsed = HOLD;
            last.correction = self.offset;
        }
        let length = self.offset.length();
        let used = travel_capacity((elapsed - HOLD) / duration);
        let step = length * (used - travel_capacity((last.elapsed - HOLD) / duration)).max(0.0);
        let remaining = length * (1.05 - used).max(0.0);
        let toe_compensation = offset - last.raw_offset;
        let desired = last.correction + toe_compensation;
        let candidate = last.correction + toe_compensation.clamp_length_max(step);
        // Start steering only if the toe benefits and a bounded return to zero
        // is still possible. Otherwise use the existing straight-line release.
        let steered = last.steered
            || (toe_compensation.dot(last.correction) < 0.0
                && candidate.length() <= remaining
                && candidate.distance_squared(desired) < straight.distance_squared(desired));
        let correction = if steered {
            reachable_correction(
                last.correction,
                desired,
                step,
                remaining.min(last.correction.length()),
            )
        } else {
            straight
        };
        self.last = Some(ReleaseSample {
            elapsed,
            raw_offset: offset,
            correction,
            steered,
        });
        correction
    }
}

#[derive(Resource, Default)]
struct PreviousRotations(Vec<(Entity, Quat, Quat)>);

pub(crate) fn install(app: &mut App) {
    app.init_resource::<PreviousRotations>()
        .add_systems(PostUpdate, restore.before(AnimationSystems))
        .add_systems(
            PostUpdate,
            apply
                .after(AnimationSystems)
                .after(restore)
                .before(TransformSystems::Propagate),
        );
}

// Remove only our previous output. This also handles unkeyed channels, graph
// removal and returning a player to a different clip or preview.
fn restore(mut previous: ResMut<PreviousRotations>, mut joints: Query<&mut Transform>) {
    for (e, source, written) in previous.0.drain(..) {
        if let Ok(mut joint) = joints.get_mut(e)
            && joint.rotation == written
        {
            joint.rotation = source;
        }
    }
}

fn apply(
    time: Res<Time>,
    mut events: MessageReader<GaitFootstep>,
    mut rigs: Query<(Entity, &AnimationGraphPlayback, &mut AnimationGraphBound)>,
    installed: Query<&AnimationGraphHandle>,
    mut poses: ParamSet<(TransformHelper, Query<&mut Transform>)>,
    mut previous: ResMut<PreviousRotations>,
) {
    // Capture the anchor from this frame's evaluated pose, including gameplay root motion.
    for strike in events.read() {
        let Ok((_, playing, mut bound)) = rigs.get_mut(strike.entity) else {
            continue;
        };
        let Some(&state) = bound.by_name.get(&playing.state) else {
            continue;
        };
        let side = match strike.foot {
            GaitFoot::Left => 0,
            GaitFoot::Right => 1,
        };
        let Some(leg) = bound.states[state].legs[side] else {
            bound.plant = None;
            continue;
        };
        let Ok(world) = poses.p0().compute_global_transform(leg.joints[3]) else {
            continue;
        };
        bound.plant = Some(Plant {
            state,
            leg,
            anchor: world.translation(),
            captured_at: time.elapsed(),
            hold_sample: HoldSample::default(),
        });
    }
    for (_, playing, mut bound) in &mut rigs {
        let Some(mut plant) = bound.plant.take() else {
            continue;
        };
        let elapsed = time
            .elapsed()
            .saturating_sub(plant.captured_at)
            .as_secs_f32();
        if bound.by_name.get(&playing.state) != Some(&plant.state)
            || bound.states[plant.state].gait_phase.is_none()
            || bound.states[plant.state].speed <= 0.0
            || !installed
                .get(bound.player)
                .is_ok_and(|h| h.0 == bound.graph)
            || elapsed >= HOLD + plant.leg.release.duration()
        {
            continue;
        }
        let Ok(parent) = poses.p0().compute_global_transform(plant.leg.parent) else {
            continue;
        };
        let mut joints = poses.p1();
        let Ok([hip, knee, ankle, toe]) = joints.get_many(plant.leg.joints) else {
            continue;
        };
        let chain = [*hip, *knee, *ankle, *toe];
        let local = chain.iter().fold(bevy::math::Affine3A::IDENTITY, |a, t| {
            a * t.compute_affine()
        });
        let space = parent.affine();
        let toe_world = space.transform_point3(local.translation.into());
        let offset = plant.anchor - toe_world;
        let horizontal = Vec3::new(offset.x, 0.0, offset.z);
        // A teleport or a large discontinuity invalidates a contact.
        if horizontal.length_squared() > 0.25_f32.powi(2) {
            continue;
        }
        let offset = plant
            .hold_sample
            .correction(plant.leg.release, elapsed, horizontal);
        let correction = space.inverse().transform_vector3(offset);
        if correction.length_squared() > 1.0e-12
            && let Some(rotations) = solve(&chain, correction)
        {
            for (e, rotation) in plant.leg.joints.into_iter().zip(rotations) {
                let mut joint = joints.get_mut(e).expect("the leg was read above");
                previous.0.push((e, joint.rotation, rotation));
                joint.rotation = rotation;
            }
        }
        bound.plant = Some(plant);
    }
}

// Solve in the thigh parent's space (Jan's armature carries a 0.01 scale).
// Keep the authored bend plane, segment lengths and ankle orientation.
fn solve(chain: &[Transform; 4], offset: Vec3) -> Option<[Quat; 3]> {
    let [hip, knee, ankle, _] = chain;
    // Rotations below a nonuniformly scaled limb cannot be composed as rigid links.
    if [hip, knee].iter().any(|j| {
        j.scale.min_element() <= 0.0 || j.scale.max_element() / j.scale.min_element() > 1.001
    }) {
        return None;
    }
    let h = hip.translation;
    let k = hip.transform_point(knee.translation);
    let a = (hip.compute_affine() * knee.compute_affine()).transform_point3(ankle.translation);
    let upper = k - h;
    let lower = a - k;
    let old_axis = (a - h).try_normalize()?;
    let requested = a + offset - h;
    let axis = requested.try_normalize()?;
    let bend = (upper - old_axis * upper.dot(old_axis)).try_normalize()?;
    let bend = Quat::from_rotation_arc(old_axis, axis) * bend;
    let (u, l) = (upper.length(), lower.length());
    if u < 1e-6 || l < 1e-6 || !requested.is_finite() {
        return None;
    }
    let distance = requested.length().clamp((u - l).abs().max(1e-6), u + l);
    let along = (u * u - l * l + distance * distance) / (2.0 * distance);
    let new_upper = axis * along + bend * (u * u - along * along).max(0.0).sqrt();
    let new_lower = axis * distance - new_upper;
    let swing = Quat::from_rotation_arc(upper / u, new_upper.try_normalize()?);
    let thigh = (swing * hip.rotation).normalize();
    let old_shin = hip.rotation * knee.rotation;
    let shin = (Quat::from_rotation_arc(swing * (lower / l), new_lower.try_normalize()?)
        * swing
        * old_shin)
        .normalize();
    Some([
        thigh,
        (thigh.inverse() * shin).normalize(),
        (shin.inverse() * old_shin * ankle.rotation).normalize(),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn travel_alignment_spends_the_same_initial_budget_against_toe_motion() {
        let chosen = Release::TravelAligned(0.1);
        let mut sample = HoldSample::default();
        let start = Vec3::new(-0.00657, 0.0, 0.01666);
        sample.correction(chosen, HOLD, start);
        let travel = Vec3::new(-0.00022, 0.0, 0.01880);
        let lifted = sample.correction(chosen, HOLD + 1.0 / 30.0, start - travel);
        let adjustment = lifted - start;
        assert!(adjustment.length() <= 0.0054);
        assert!((travel + adjustment).length() < 0.01345);
        let late = sample.correction(chosen, HOLD + 2.0 / 30.0, -Vec3::Z * 0.14);
        assert!(late.distance(lifted) < 0.00717);
        assert!(late.length() < 0.00717);
        assert!(
            sample
                .correction(chosen, HOLD + 0.1, -Vec3::Z * 0.13)
                .length()
                < 1e-7
        );
    }

    #[test]
    fn a_swing_reversal_does_not_reverse_the_releasing_correction() {
        let release = Release::HeldOffset(0.1);
        let mut hold = HoldSample::default();
        let planted = Vec3::new(-0.0066, 0.0, 0.0167);
        hold.correction(release, HOLD, planted);
        let mut last = planted;
        for tick in 1..=3 {
            let off = hold.correction(release, HOLD + tick as f32 / 30.0, -Vec3::Z * 0.06);
            assert!((last - off).length() < 0.008);
            assert!(off.dot(planted) >= 0.0 && off.length() <= last.length());
            last = off;
        }
        assert!(last.length() < 1e-6);
    }

    #[test]
    fn a_frame_straddling_liftoff_samples_the_hold_boundary_once() {
        let release = Release::HeldOffset(0.1);
        let mut hold = HoldSample::default();
        hold.correction(release, 0.09, Vec3::X * 0.01);
        let first = hold.correction(release, 0.11, Vec3::X * 0.03);
        let next = hold.correction(release, 0.14, Vec3::Z * 0.04);
        for (time, actual) in [(0.11, first), (0.14, next)] {
            assert!(actual.distance(Vec3::X * 0.02 * release.weight(time)) < 1e-6);
        }
    }

    #[test]
    fn opt_in_release_holds_then_unloads_without_a_weight_discontinuity() {
        let release = Release::from_seconds(Some(0.1));
        assert_eq!(release.weight(HOLD), 1.0);
        assert_eq!(release.weight(HOLD + 0.1), 0.0);
        let mut previous = 1.0;
        for ms in 1..=100 {
            let weight = release.weight(HOLD + ms as f32 / 1000.0);
            assert!(weight >= 0.0 && weight <= previous);
            previous = weight;
        }
        assert!(1.0 - release.weight(HOLD + 0.0001) < 0.0001);
        assert!(release.weight(HOLD + 0.0999) < 0.0001);
        for setting in [None, Some(0.0), Some(f32::NAN)] {
            assert!((Release::from_seconds(setting).weight(HOLD + 0.04) - 0.5).abs() < 1e-5);
        }
    }

    #[test]
    fn jan_release_spreads_the_measured_toe_correction_across_three_frames() {
        // Unlocked toe travel from the frame-77 anchor, in metres (X, Z).
        let travel = [
            Vec2::new(0.016959, 0.013304),
            Vec2::new(0.023979, 0.017854),
            Vec2::new(0.030349, 0.034284),
            Vec2::new(0.001319, 0.081104),
        ];
        let release = Release::from_seconds(Some(0.1));
        let corrections: [Vec2; 4] = std::array::from_fn(|i| {
            let elapsed = HOLD + i as f32 / 30.0;
            -travel[i].clamp_length_max(MAX_CORRECTION) * release.weight(elapsed)
        });
        assert_eq!(corrections[0], -travel[0]);
        assert!(
            corrections
                .windows(2)
                .all(|pair| pair[0].distance(pair[1]) < 0.01)
        );
        assert!(corrections[3].length() < 1e-6);
    }

    #[test]
    fn a_reachable_toe_offset_preserves_ankle_orientation_and_bone_lengths() {
        let mut chain = [Transform::default(); 4];
        chain[0].rotation = Quat::from_rotation_x(-0.3);
        chain[1] = Transform::from_xyz(0., -0.45, 0.).with_rotation(Quat::from_rotation_x(0.7));
        chain[2] = Transform::from_xyz(0., -0.4, 0.).with_rotation(Quat::from_rotation_x(-0.35));
        chain[3].translation = Vec3::new(0., -0.05, 0.13);
        let pose = |chain: &[Transform; 4]| {
            let mut result = GlobalTransform::IDENTITY;
            chain.map(|t| {
                result = result * t;
                result
            })
        };
        let before = pose(&chain);
        let delta = Vec3::new(0.017, 0., 0.013);
        let rotations = solve(&chain, delta).unwrap();
        for (t, r) in chain.iter_mut().zip(rotations) {
            t.rotation = r;
        }
        let after = pose(&chain);
        assert!((after[3].translation() - before[3].translation() - delta).length() < 1e-5);
        assert!(after[2].rotation().dot(before[2].rotation()).abs() > 0.99999);
        for i in 0..3 {
            assert!(
                (after[i].translation().distance(after[i + 1].translation())
                    - before[i]
                        .translation()
                        .distance(before[i + 1].translation()))
                .abs()
                    < 1e-5
            );
        }
    }
}
