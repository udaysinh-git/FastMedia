/// A damped spring with an exact solution, so the result does not depend on the number of steps.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spring {
    /// Seconds of one swing without damping.
    pub response: f32,
    /// 1 is critical damping, which never overshoots when it starts at rest.
    pub damping: f32,
}

impl Spring {
    /// `x` is value minus target, `v` its change per second, `dt` in seconds. Returns both after
    /// the step. An infinite `dt` gives the end of the movement.
    ///
    /// With `w = 2 pi / response` and the damping ratio `z`, a mass of 1 moves by
    /// `x'' = -w^2 x - 2 z w x'`. Trying `x = exp(r t)` gives `r = -z w +/- w sqrt(z^2 - 1)`, and
    /// that root decides between three solutions:
    ///
    /// - `z < 1`, complex: `exp(-z w t) (x0 cos(d t) + b sin(d t))` with `d = w sqrt(1 - z^2)`
    /// - `z = 1`, one root: `exp(-w t) (x0 + b t)`
    /// - `z > 1`, real: `a exp(r1 t) + b exp(r2 t)`
    ///
    /// `a` and `b` follow from the position and speed at `t = 0`. Each solution holds for any `t`,
    /// so two steps of 4 ms end where one step of 8 ms does. The sums run in `f64`, because the
    /// terms nearly cancel close to `z = 1`.
    pub fn step(self, x: f32, v: f32, dt: f32) -> (f32, f32) {
        // Not a number counts as the end too, since a flight must not hang on it.
        if !dt.is_finite() || self.response <= 0.0 {
            return (0.0, 0.0);
        }
        if dt <= 0.0 {
            return (x, v);
        }
        let [x, v, t] = [x, v, dt].map(f64::from);
        let w = std::f64::consts::TAU / f64::from(self.response);
        let z = f64::from(self.damping.max(0.0));
        let (x, v) = if z < 1.0 {
            let d = w * (1.0 - z * z).sqrt();
            let b = (v + z * w * x) / d;
            let e = (-z * w * t).exp();
            let (sin, cos) = (d * t).sin_cos();
            (
                e * (x * cos + b * sin),
                e * ((b * d - z * w * x) * cos - (x * d + z * w * b) * sin),
            )
        } else if z == 1.0 {
            let b = v + w * x;
            let e = (-w * t).exp();
            ((x + b * t) * e, (v - w * b * t) * e)
        } else {
            let root = (z * z - 1.0).sqrt();
            let (slow, fast) = (w * (root - z), -w * (root + z));
            let b = (v - slow * x) / (fast - slow);
            let a = x - b;
            let (a, b) = (a * (slow * t).exp(), b * (fast * t).exp());
            (a + b, slow * a + fast * b)
        };
        (x as f32, v as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokens;

    fn close(a: f32, b: f32, tolerance: f32) {
        assert!((a - b).abs() <= tolerance, "{a} is not close to {b}");
    }

    /// Small Runge-Kutta steps over the equation of motion, which share nothing with the solution.
    fn integrate(spring: Spring, x: f32, v: f32, seconds: f32) -> (f32, f32) {
        const STEPS: u32 = 20_000;
        let w = std::f64::consts::TAU / f64::from(spring.response);
        let z = f64::from(spring.damping);
        let slope = |[x, v]: [f64; 2]| [v, -w * w * x - 2.0 * z * w * v];
        let h = f64::from(seconds) / f64::from(STEPS);
        let mut at = [f64::from(x), f64::from(v)];
        for _ in 0..STEPS {
            let ahead = |k: [f64; 2], h: f64| [at[0] + k[0] * h, at[1] + k[1] * h];
            let k1 = slope(at);
            let k2 = slope(ahead(k1, h / 2.0));
            let k3 = slope(ahead(k2, h / 2.0));
            let k4 = slope(ahead(k3, h));
            at = ahead(k1, h / 6.0);
            for (k, share) in [(k2, h / 3.0), (k3, h / 3.0), (k4, h / 6.0)] {
                at = [at[0] + k[0] * share, at[1] + k[1] * share];
            }
        }
        (at[0] as f32, at[1] as f32)
    }

    #[test]
    fn the_solution_fits_the_equation_of_motion() {
        for damping in [0.0, 0.5, 0.85, 0.999_999, 1.0, 1.000_001, 1.5] {
            let spring = Spring {
                response: 0.3,
                damping,
            };
            for (x, v) in [(-800.0, 0.0), (300.0, 4000.0), (0.0, -2500.0)] {
                for seconds in [0.004, 0.05, 0.3] {
                    let (x1, v1) = spring.step(x, v, seconds);
                    let (x2, v2) = integrate(spring, x, v, seconds);
                    close(x1, x2, 0.01);
                    close(v1, v2, 0.1);
                }
            }
        }
    }

    /// The table in research 07 section 4.
    #[test]
    fn opening_takes_the_time_of_the_plan() {
        for (seconds, covered) in [(0.075, 0.5), (0.173, 0.9), (0.211, 0.95), (0.296, 0.99)] {
            let (left, _) = tokens::OPEN.step(1.0, 0.0, seconds);
            close(1.0 - left, covered, 0.005);
        }
    }

    #[test]
    fn only_a_release_overshoots() {
        let furthest = |spring: Spring| {
            (1..1000)
                .map(|ms| -spring.step(1.0, 0.0, ms as f32 / 1000.0).0)
                .fold(f32::MIN, f32::max)
        };
        assert!(furthest(tokens::OPEN) <= 0.0);
        assert!(furthest(tokens::CLOSE) <= 0.0);
        close(furthest(tokens::RELEASE), 0.006, 0.001);
    }

    #[test]
    fn odd_input_ends_the_movement() {
        for dt in [f32::INFINITY, f32::NAN] {
            assert_eq!(tokens::OPEN.step(5.0, 9.0, dt), (0.0, 0.0));
        }
        for damping in [0.85, 1.0, 1.5] {
            let spring = Spring {
                response: 0.3,
                damping,
            };
            assert_eq!(spring.step(5.0, 9.0, 1e30), (0.0, 0.0));
            assert_eq!(spring.step(5.0, 9.0, 0.0), (5.0, 9.0));
        }
        let none = Spring {
            response: 0.0,
            damping: 1.0,
        };
        assert_eq!(none.step(5.0, 9.0, 0.01), (0.0, 0.0));
    }
}
