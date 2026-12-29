//! Per-track cubic timing. The handles describe progress vs. time, independent of units.
use bevy::curve::cubic_splines::CubicSegment;
use bevy::prelude::*;

use crate::clip::AnimationTrack;

pub(crate) fn bounded(points: Vec4) -> Vec4 {
    if points.is_finite() {
        points.clamp(Vec4::ZERO, Vec4::ONE)
    } else {
        AnimationTrack::default().bezier
    }
}

#[derive(Clone)]
pub(crate) struct Timing(CubicSegment<Vec2>);

impl Timing {
    pub(crate) fn new(points: Vec4) -> Self {
        let p = bounded(points);
        Self(CubicSegment::new_bezier_easing(p.xy(), p.zw()))
    }

    pub(crate) fn for_keys<T>(
        points: Vec4,
        keys: &[(f32, T)],
    ) -> impl Fn(f32) -> f32 + Clone + use<T> {
        let ease = Self::new(points);
        let times: Vec<_> = keys.iter().map(|(time, _)| *time).collect();
        move |time| ease.warp(&times, time)
    }

    // Invert x first. Bisection stays bounded even for vertical handles and a
    // stationary midpoint, where dividing by the derivative is unreliable.
    pub(crate) fn progress(&self, x: f32) -> f32 {
        if x <= 0.0 || x >= 1.0 {
            return x.clamp(0.0, 1.0);
        }
        let (mut lo, mut hi) = (0.0, 1.0);
        for _ in 0..20 {
            let mid = (lo + hi) * 0.5;
            let p = self.0.position(mid);
            if p.x == x {
                return p.y.clamp(0.0, 1.0);
            } else if p.x < x {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        self.0.position((lo + hi) * 0.5).y.clamp(0.0, 1.0)
    }

    // Map time inside its original interval. Bevy still interpolates the values,
    // including shortest-arc rotation, and keys keep their exact timestamps.
    pub(crate) fn warp(&self, times: &[f32], time: f32) -> f32 {
        let i = times.partition_point(|&t| t <= time);
        if i == 0 || i == times.len() || times[i - 1] == time {
            return time;
        }
        let start = times[i - 1];
        let span = times[i] - start;
        start + span * self.progress((time - start) / span)
    }
}

/// One completed handle drag. The editor commits this as one undoable field edit.
#[derive(Message, Clone, Copy, Debug)]
pub struct BezierEdited {
    pub track: Entity,
    pub before: Vec4,
    pub after: Vec4,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timing_respects_nonuniform_keys_and_horizontal_handles() {
        let times = [0.5, 1.0, 4.0];
        let ease = Timing::new(Vec4::new(0.0, 0.0, 0.0, 1.0));
        for t in [-1.0, 0.5, 1.0, 4.0, 6.0] {
            assert_eq!(ease.warp(&times, t), t);
        }
        // x(s) = s^3. At s = 1/2, x = 1/8 and y = 1/2.
        assert!((ease.warp(&times, 1.375) - 2.5).abs() < 0.00001);
        let linear = Timing::new(Vec4::new(0.0, 0.0, 1.0, 1.0));
        assert!((linear.warp(&times, 1.375) - 1.375).abs() < 0.00001);
        assert!(Timing::new(Vec4::NAN).progress(0.5).is_finite());
    }
}
