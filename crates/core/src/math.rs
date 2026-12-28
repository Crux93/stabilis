// SPDX-License-Identifier: GPL-3.0-or-later
//! Natural cubic splines (continued linearly outside the knots, like Sony's lens
//! curve and the camera's correction mesh) and small rotation helpers.

use nalgebra::{UnitQuaternion, Vector3};

/// Natural cubic spline through `(x, y)`, where every knot carries `dim` values.
#[derive(Debug, Clone)]
pub struct NaturalSpline {
    x: Vec<f64>,
    y: Vec<f64>,
    m: Vec<f64>,
    dim: usize,
}

impl NaturalSpline {
    /// `y` is row-major: `y[i * dim + c]` is channel `c` at knot `i`. Needs at least two knots.
    pub fn new(x: &[f64], y: &[f64], dim: usize) -> Self {
        let n = x.len();
        assert!(
            n >= 2 && y.len() == n * dim,
            "spline needs >= 2 knots and n*dim values"
        );
        let mut m = vec![0.0; n * dim];
        if n >= 3 {
            let h: Vec<f64> = x.windows(2).map(|w| w[1] - w[0]).collect();
            let k = n - 2; // unknowns: m[1..n-1]
            for c in 0..dim {
                // Thomas algorithm on the symmetric tridiagonal system
                let mut diag = vec![0.0; k];
                let mut rhs = vec![0.0; k];
                for i in 0..k {
                    diag[i] = 2.0 * (h[i] + h[i + 1]);
                    let s0 = (y[(i + 1) * dim + c] - y[i * dim + c]) / h[i];
                    let s1 = (y[(i + 2) * dim + c] - y[(i + 1) * dim + c]) / h[i + 1];
                    rhs[i] = 6.0 * (s1 - s0);
                }
                for i in 1..k {
                    let w = h[i] / diag[i - 1];
                    diag[i] -= w * h[i];
                    rhs[i] -= w * rhs[i - 1];
                }
                let mut sol = vec![0.0; k];
                sol[k - 1] = rhs[k - 1] / diag[k - 1];
                for i in (0..k - 1).rev() {
                    sol[i] = (rhs[i] - h[i + 1] * sol[i + 1]) / diag[i];
                }
                for i in 0..k {
                    m[(i + 1) * dim + c] = sol[i];
                }
            }
        }
        Self {
            x: x.to_vec(),
            y: y.to_vec(),
            m,
            dim,
        }
    }

    pub fn dim(&self) -> usize {
        self.dim
    }

    /// Values at `xq` into `out` (length `dim`).
    pub fn eval_into(&self, xq: f64, out: &mut [f64]) {
        let n = self.x.len() - 1;
        let i = match self.x.partition_point(|&k| k <= xq) {
            0 => 0,
            p => (p - 1).min(n - 1),
        };
        let h = self.x[i + 1] - self.x[i];
        let t = xq - self.x[i];
        let tc = t.clamp(0.0, h);
        for (c, o) in out.iter_mut().enumerate().take(self.dim) {
            let (y0, y1) = (self.y[i * self.dim + c], self.y[(i + 1) * self.dim + c]);
            let (m0, m1) = (self.m[i * self.dim + c], self.m[(i + 1) * self.dim + c]);
            let b = (y1 - y0) / h - h * (2.0 * m0 + m1) / 6.0;
            let cc = m0 / 2.0;
            let d = (m1 - m0) / (6.0 * h);
            let value = y0 + (b + (cc + d * tc) * tc) * tc;
            let slope = b + (2.0 * cc + 3.0 * d * tc) * tc;
            *o = value + slope * (t - tc);
        }
    }

    pub fn eval(&self, xq: f64) -> f64 {
        debug_assert_eq!(self.dim, 1);
        let mut out = [0.0];
        self.eval_into(xq, &mut out);
        out[0]
    }
}

/// Weights of a natural cubic spline through `n` uniform knots over `[0, length]`:
/// the interpolated value at `x` is `Σ weights[i] · value[i]`.
#[derive(Debug, Clone)]
pub struct CardinalBasis {
    spline: NaturalSpline,
}

impl CardinalBasis {
    pub fn new(n: usize, length: f64) -> Self {
        let knots: Vec<f64> = (0..n).map(|i| length * i as f64 / (n - 1) as f64).collect();
        let mut identity = vec![0.0; n * n];
        for i in 0..n {
            identity[i * n + i] = 1.0;
        }
        Self {
            spline: NaturalSpline::new(&knots, &identity, n),
        }
    }

    pub fn weights(&self, x: f64, out: &mut [f64]) {
        self.spline.eval_into(x, out);
    }
}

/// Rotation by angle·axis.
pub fn from_rotvec(v: &Vector3<f64>) -> UnitQuaternion<f64> {
    UnitQuaternion::from_scaled_axis(*v)
}

/// Spherical interpolation between `a` and `b` at `t ∈ [0, 1]`, along the shortest arc.
pub fn slerp(a: &UnitQuaternion<f64>, b: &UnitQuaternion<f64>, t: f64) -> UnitQuaternion<f64> {
    let rel = a.inverse() * b;
    a * UnitQuaternion::from_scaled_axis(rel.scaled_axis() * t)
}

/// Linear interpolation of a sampled series at `t` (clamped at the ends), like `numpy.interp`.
pub fn interp(ts: &[f64], vs: &[f64], t: f64) -> f64 {
    let n = ts.len();
    if n == 0 {
        return 0.0;
    }
    if t <= ts[0] {
        return vs[0];
    }
    if t >= ts[n - 1] {
        return vs[n - 1];
    }
    let k = ts.partition_point(|&x| x <= t) - 1;
    let a = (t - ts[k]) / (ts[k + 1] - ts[k]);
    vs[k] + a * (vs[k + 1] - vs[k])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spline_reproduces_lines_and_extrapolates_linearly() {
        let x = [0.0, 0.2, 0.5, 0.7, 1.0];
        let y: Vec<f64> = x.iter().map(|v| 2.0 * v + 1.0).collect();
        let s = NaturalSpline::new(&x, &y, 1);
        for q in [-0.5, 0.0, 0.33, 1.0, 1.7] {
            assert!((s.eval(q) - (2.0 * q + 1.0)).abs() < 1e-12);
        }
    }

    #[test]
    fn spline_interpolates_knots_and_matches_closed_form() {
        let x = [0.0, 1.0, 2.0, 3.0];
        let y = [0.0, 1.0, 0.0, 1.0];
        let s = NaturalSpline::new(&x, &y, 1);
        for (xi, yi) in x.iter().zip(y) {
            assert!((s.eval(*xi) - yi).abs() < 1e-12);
        }
        // Second derivatives solve 4·m1 + m2 = -12, m1 + 4·m2 = 12, so m = [0, -4, 4, 0];
        // on the first segment S(t) = b·t + d·t³ with b = 1 + 4/6 and d = -4/6
        let b = 1.0 + 4.0 / 6.0;
        let d = -4.0 / 6.0;
        assert!((s.eval(0.5) - (b * 0.5 + d * 0.125)).abs() < 1e-12);
    }

    #[test]
    fn cardinal_weights_sum_to_one() {
        let basis = CardinalBasis::new(9, 4240.0);
        let mut w = [0.0; 9];
        for x in [0.0, 100.0, 2120.0, 4239.0] {
            basis.weights(x, &mut w);
            assert!((w.iter().sum::<f64>() - 1.0).abs() < 1e-12);
        }
    }

    #[test]
    fn interp_matches_numpy() {
        let ts = [0.0, 1.0, 3.0];
        let vs = [0.0, 10.0, 30.0];
        assert_eq!(interp(&ts, &vs, -1.0), 0.0);
        assert_eq!(interp(&ts, &vs, 2.0), 20.0);
        assert_eq!(interp(&ts, &vs, 5.0), 30.0);
    }
}
