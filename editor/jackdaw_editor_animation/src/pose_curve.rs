//! Shared with Jackdaw's pose inspector. Extension settings are [handles, knots].
use bevy::{curve::cubic_splines::CubicSegment, prelude::*};

pub(crate) const KIND: &str = "shanhaiwu.bezier";
pub(crate) const INPUT: &str = "value";

#[derive(Debug, Clone)]
pub(crate) struct PoseCurve {
    pub(crate) handles: Vec4,
    pub(crate) knots: Vec<f32>,
}

impl PoseCurve {
    pub(crate) fn parse(settings: &str) -> Result<Self, String> {
        let (points, knots): ([f32; 4], Vec<f32>) =
            serde_json::from_str(settings).map_err(|e| format!("Invalid Bezier settings: {e}"))?;
        if points.iter().any(|v| !(0.0..=1.0).contains(v))
            || knots.len() < 2
            || knots
                .windows(2)
                .any(|p| p[0] >= p[1] || !(p[1] - p[0]).is_finite())
        {
            return Err("Bezier handles must be in [0, 1] and knots strictly increasing".into());
        }
        Ok(Self {
            handles: Vec4::from_array(points),
            knots,
        })
    }

    // Keep every authored blend threshold exact. Outside the authored range
    // the original value is passed through to the downstream pose node.
    pub(crate) fn sample(&self, value: f32) -> f32 {
        let i = self.knots.partition_point(|&k| k <= value);
        if i == 0 || i == self.knots.len() || self.knots[i - 1] == value {
            return value;
        }
        let a = self.knots[i - 1];
        let width = self.knots[i] - a;
        let x = (value - a) / width;
        let h = self.handles;
        if h.x == h.y && h.z == h.w {
            return value;
        }
        let curve = CubicSegment::new_bezier_easing(h.xy(), h.zw());
        let (mut lo, mut hi) = (0., 1.);
        for _ in 0..20 {
            let mid = (lo + hi) * 0.5;
            let p = curve.position(mid);
            if p.x == x {
                return a + width * p.y.clamp(0., 1.);
            } else if p.x < x {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        a + width * curve.position((lo + hi) * 0.5).y.clamp(0., 1.)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remaps_each_interval_without_moving_the_blend_samples() {
        let curve = PoseCurve::parse("[[0,0,0,1],[0,2,10]]").unwrap();
        for x in [-1., 0., 2., 10., 11.] {
            assert_eq!(curve.sample(x), x);
        }
        // At parameter 0.5, x = 0.125 and y = 0.5.
        assert!((curve.sample(0.25) - 1.).abs() < 1e-5);
        assert!((curve.sample(3.) - 6.).abs() < 1e-5);
        for bad in [
            "[]",
            "[[0,0,0,1],[2,2]]",
            "[[2,0,0,1],[0,1]]",
            "[[0,0,0,1],[2]]",
        ] {
            assert!(PoseCurve::parse(bad).is_err());
        }
    }
}
