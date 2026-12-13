//! Animation curves: cubic-bezier as in CSS / Hyprland (`bezier = name, x1, y1, x2, y2`).
//! Pure code without Win32, covered by tests.

use std::collections::HashMap;

/// Animation progress curve: t (0…1, time) → k (fraction of the path; may slightly leave 0…1).
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum Curve {
    /// The old Tessel curve: easeOutQuart, fast start, soft landing.
    #[default]
    Default,
    Linear,
    /// Control points (x1, y1, x2, y2); x1 and x2 are within 0…1.
    Bezier(f32, f32, f32, f32),
}

impl Curve {
    pub fn at(&self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match *self {
            Curve::Default => 1.0 - (1.0 - t).powi(4),
            Curve::Linear => t,
            Curve::Bezier(x1, y1, x2, y2) => bezier(x1, y1, x2, y2, t),
        }
    }

    /// Curve by name: built-in ("default", "linear", "ease", "ease-in", "ease-out", "ease-in-out")
    /// or from `[decor.animations] curves`. A user curve with the same name overrides the built-in one.
    pub fn named(name: &str, user: &HashMap<String, Vec<f32>>) -> Result<Curve, String> {
        let name = name.trim();
        if let Some(p) = user.get(name) {
            return Curve::from_points(name, p);
        }
        Ok(match name.to_lowercase().as_str() {
            "" | "default" => Curve::Default,
            "linear" => Curve::Linear,
            "ease" => Curve::Bezier(0.25, 0.1, 0.25, 1.0),
            "ease-in" => Curve::Bezier(0.42, 0.0, 1.0, 1.0),
            "ease-out" => Curve::Bezier(0.0, 0.0, 0.58, 1.0),
            "ease-in-out" => Curve::Bezier(0.42, 0.0, 0.58, 1.0),
            _ => return Err(format!("unknown curve \"{name}\"")),
        })
    }

    /// `[x1, y1, x2, y2]`. x outside 0…1 is clamped (otherwise the curve is not a function of time).
    pub fn from_points(name: &str, p: &[f32]) -> Result<Curve, String> {
        let &[x1, y1, x2, y2] = p else {
            return Err(format!("curve \"{name}\": expected 4 numbers [x1, y1, x2, y2], got {}", p.len()));
        };
        if p.iter().any(|v| !v.is_finite()) {
            return Err(format!("curve \"{name}\": numbers must be finite"));
        }
        Ok(Curve::Bezier(x1.clamp(0.0, 1.0), y1, x2.clamp(0.0, 1.0), y2))
    }
}

/// y(x) of a cubic Bézier curve with endpoints (0,0) and (1,1): find the parameter s where x(s) = x
/// (Newton's method, or bisection when the derivative is near zero) and return y(s).
fn bezier(x1: f32, y1: f32, x2: f32, y2: f32, x: f32) -> f32 {
    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }
    let (cx, cy) = (3.0 * x1, 3.0 * y1);
    let (bx, by) = (3.0 * (x2 - x1) - cx, 3.0 * (y2 - y1) - cy);
    let (ax, ay) = (1.0 - cx - bx, 1.0 - cy - by);
    let fx = |s: f32| ((ax * s + bx) * s + cx) * s;
    let dfx = |s: f32| (3.0 * ax * s + 2.0 * bx) * s + cx;
    let mut s = x;
    let mut solved = false;
    for _ in 0..8 {
        let err = fx(s) - x;
        if err.abs() < 1e-5 {
            solved = true;
            break;
        }
        let d = dfx(s);
        if d.abs() < 1e-6 {
            break;
        }
        s -= err / d;
    }
    if !solved || !(0.0..=1.0).contains(&s) {
        let (mut lo, mut hi) = (0.0f32, 1.0f32);
        s = x;
        for _ in 0..40 {
            let v = fx(s);
            if (v - x).abs() < 1e-5 {
                break;
            }
            if v < x {
                lo = s;
            } else {
                hi = s;
            }
            s = (lo + hi) / 2.0;
        }
    }
    ((ay * s + by) * s + cy) * s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_curve_is_old_ease() {
        let c = Curve::Default;
        assert_eq!(c.at(0.0), 0.0);
        assert_eq!(c.at(1.0), 1.0);
        assert!((c.at(0.5) - 0.9375).abs() < 1e-6);
        assert_eq!(Curve::Linear.at(0.3), 0.3);
    }

    #[test]
    fn bezier_matches_known_values() {
        // linear Bézier = linear
        let lin = Curve::Bezier(0.0, 0.0, 1.0, 1.0);
        for i in 0..=10 {
            let t = i as f32 / 10.0;
            assert!((lin.at(t) - t).abs() < 1e-3, "{t}");
        }
        // CSS ease-in-out is symmetric: y(0.5) = 0.5
        let eio = Curve::named("ease-in-out", &HashMap::new()).unwrap();
        assert!((eio.at(0.5) - 0.5).abs() < 1e-3);
        assert!(eio.at(0.2) < 0.2 && eio.at(0.8) > 0.8);
        // monotonic and within the endpoints
        let ease = Curve::named("ease", &HashMap::new()).unwrap();
        let mut last = 0.0;
        for i in 0..=100 {
            let v = ease.at(i as f32 / 100.0);
            assert!(v >= last - 1e-4);
            last = v;
        }
        assert_eq!(ease.at(1.0), 1.0);
    }

    #[test]
    fn overshoot_and_user_curves() {
        let mut user = HashMap::new();
        user.insert("smooth".to_string(), vec![0.05, 0.9, 0.1, 1.05]);
        user.insert("bad".to_string(), vec![0.1, 0.2]);
        let c = Curve::named("smooth", &user).unwrap();
        assert!(c.at(0.6) > 1.0, "overshoots the target: {}", c.at(0.6));
        assert_eq!(c.at(1.0), 1.0);
        assert!(Curve::named("bad", &user).is_err());
        assert!(Curve::named("nope", &user).is_err());
        // x outside 0…1 is clamped
        assert_eq!(Curve::from_points("x", &[-1.0, 0.0, 2.0, 1.0]), Ok(Curve::Bezier(0.0, 0.0, 1.0, 1.0)));
        assert!(Curve::from_points("x", &[f32::NAN, 0.0, 1.0, 1.0]).is_err());
    }
}
