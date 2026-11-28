use crate::mat::Mat;
use crate::plant::{Vehicle, DEG, VEHICLE};
use std::fmt::Write;

pub const DT: f64 = 0.02;
pub const INTEG_MAX: f64 = 0.05;

pub struct Design {
    pub a: Mat,
    pub b: Mat,
    pub l: Mat,
    pub k: Mat,
    pub k_dist: f64,
}

fn design_model(v: &Vehicle) -> (Mat, Mat) {
    let a = Mat::from_rows([
        [0.0, 1.0, 0.0, 0.0],
        [v.mu_alpha, 0.0, v.mu_c, 1.0],
        [0.0, 0.0, -1.0 / v.tau, 0.0],
        [0.0, 0.0, 0.0, 0.0],
    ]);
    let b = Mat::from_rows([[0.0], [0.0], [1.0 / v.tau], [0.0]]);
    (a, b)
}

fn discretize(a: &Mat, b: &Mat, dt: f64) -> (Mat, Mat) {
    let n = a.r;
    let mut aug = Mat::zeros(n + 1, n + 1);
    for i in 0..n {
        for j in 0..n {
            aug.set(i, j, a.at(i, j) * dt);
        }
        aug.set(i, n, b.at(i, 0) * dt);
    }
    let e = aug.expm();
    let mut ad = Mat::zeros(n, n);
    let mut bd = Mat::zeros(n, 1);
    for i in 0..n {
        for j in 0..n {
            ad.set(i, j, e.at(i, j));
        }
        bd.set(i, 0, e.at(i, n));
    }
    (ad, bd)
}

fn dlqr(a: &Mat, b: &Mat, q: &Mat, r: &Mat) -> Mat {
    let mut p = q.clone();
    for _ in 0..100_000 {
        let bt_p = b.t().mul(&p);
        let k = r.add(&bt_p.mul(b)).inv().mul(&bt_p.mul(a));
        let next = q.add(&a.t().mul(&p).mul(&a.sub(&b.mul(&k))));
        let delta = next.sub(&p).max_abs();
        p = next;
        if delta < 1e-12 * p.max_abs() {
            break;
        }
    }
    let bt_p = b.t().mul(&p);
    r.add(&bt_p.mul(b)).inv().mul(&bt_p.mul(a))
}

fn dkalman(a: &Mat, c: &Mat, qn: &Mat, rn: &Mat) -> Mat {
    let mut p = qn.clone();
    for _ in 0..100_000 {
        let s = c.mul(&p).mul(&c.t()).add(rn);
        let gain = p.mul(&c.t()).mul(&s.inv());
        let post = p.sub(&gain.mul(c).mul(&p));
        let next = a.mul(&post).mul(&a.t()).add(qn);
        let delta = next.sub(&p).max_abs();
        p = next;
        if delta < 1e-13 * p.max_abs() {
            break;
        }
    }
    p.mul(&c.t()).mul(&c.mul(&p).mul(&c.t()).add(rn).inv())
}

pub fn design() -> Design {
    let v = VEHICLE;
    let (ac, bc) = design_model(&v);
    let (a, b) = discretize(&ac, &bc, DT);

    let mut a_reg = Mat::eye(4);
    let mut b_reg = Mat::zeros(4, 1);
    for i in 0..3 {
        for j in 0..3 {
            a_reg.set(i, j, a.at(i, j));
        }
        b_reg.set(i, 0, b.at(i, 0));
    }
    a_reg.set(3, 0, DT);
    let q = Mat::diag(&[
        1.0 / (0.5 * DEG).powi(2),
        1.0 / (4.0 * DEG).powi(2),
        1.0 / (5.0 * DEG).powi(2),
        1.0 / (0.6 * DEG).powi(2),
    ]);
    let r = Mat::diag(&[1.0 / (1.5 * DEG).powi(2)]);
    let k = dlqr(&a_reg, &b_reg, &q, &r);

    let c = Mat::from_rows([[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0]]);
    let qn = Mat::diag(&[1e-10, 1e-7, 1e-8, (0.02f64).powi(2) * DT]);
    let rn = Mat::diag(&[(350e-6f64).powi(2), (870e-6f64).powi(2)]);
    let l = dkalman(&a, &c, &qn, &rn);

    Design { a, b, l, k, k_dist: 1.0 / v.mu_c }
}

impl Design {
    pub fn emit(&self) -> String {
        let mut s = String::new();
        let _ = writeln!(s, "#![allow(clippy::excessive_precision)]\n");
        let _ = writeln!(s, "pub const DT: f32 = {DT:?};");
        let _ = writeln!(s, "pub const DELTA_MAX: f32 = {:?};", VEHICLE.delta_max as f32);
        let _ = writeln!(s, "pub const INTEG_MAX: f32 = {INTEG_MAX:?};");
        let row =
            |m: &Mat, i: usize| (0..m.c).map(|j| format!("{:?}", m.at(i, j) as f32)).collect::<Vec<_>>().join(", ");
        let _ = writeln!(s, "pub const A: [[f32; 4]; 4] = [");
        for i in 0..4 {
            let _ = writeln!(s, "    [{}],", row(&self.a, i));
        }
        let _ = writeln!(s, "];\npub const B: [f32; 4] = [{}];", row(&self.b.t(), 0));
        let _ = writeln!(s, "pub const L: [[f32; 2]; 4] = [");
        for i in 0..4 {
            let _ = writeln!(s, "    [{}],", row(&self.l, i));
        }
        let _ = writeln!(s, "];");
        let _ = writeln!(s, "pub const K: [f32; 4] = [{}];", row(&self.k, 0));
        let _ = writeln!(s, "pub const K_DIST: f32 = {:?};", self.k_dist as f32);
        s
    }
}

pub struct UnstableMode {
    pub lambda: f64,
    pub w: [f64; 4],
    pub g: f64,
}

impl UnstableMode {
    pub fn recoverable(&self, authority: f64) -> f64 {
        self.g.abs() * authority / self.lambda
    }

    pub fn outage_tolerance(&self, z0: f64, u_hold: f64, authority: f64) -> f64 {
        let c = self.g * u_hold / self.lambda;
        let start = z0 + c;
        let limit = self.recoverable(authority) + c * start.signum();
        if limit <= start.abs() {
            return 0.0;
        }
        (limit / start.abs()).ln() / self.lambda
    }
}

pub fn unstable_mode(v: &Vehicle) -> UnstableMode {
    let a = Mat::from_rows([
        [0.0, 1.0, 0.0, 0.0],
        [v.mu_alpha, 0.0, -v.mu_alpha / v.v, v.mu_c],
        [v.a_theta + v.a_alpha, 0.0, -v.a_alpha / v.v, -v.a_delta],
        [0.0, 0.0, 0.0, -1.0 / v.tau],
    ]);
    let shift = 1.0 / v.tau + 5.0;
    let m = a.t().add(&Mat::eye(4).scale(shift));
    let mut w = Mat::from_rows([[1.0], [1.0], [0.0], [0.1]]);
    let mut mu = 0.0;
    for _ in 0..20_000 {
        let next = m.mul(&w);
        mu = next.max_abs();
        w = next.scale(1.0 / mu);
    }
    let lambda = mu - shift;
    let w = [1.0, w.at(1, 0) / w.at(0, 0), w.at(2, 0) / w.at(0, 0), w.at(3, 0) / w.at(0, 0)];
    UnstableMode { lambda, w, g: w[3] / v.tau }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fcc_core::gains;

    #[test]
    fn core_gains_match_a_fresh_design() {
        let d = design();
        let close = |x: f32, y: f64| (x as f64 - y).abs() <= 1e-6 * y.abs().max(1e-3);
        for i in 0..4 {
            for j in 0..4 {
                assert!(close(gains::A[i][j], d.a.at(i, j)), "A[{i}][{j}]");
            }
            assert!(close(gains::B[i], d.b.at(i, 0)), "B[{i}]");
            assert!(close(gains::K[i], d.k.at(0, i)), "K[{i}]");
            for j in 0..2 {
                assert!(close(gains::L[i][j], d.l.at(i, j)), "L[{i}][{j}]");
            }
        }
        assert!(close(gains::K_DIST, d.k_dist));
        assert!(close(gains::DT, DT) && close(gains::INTEG_MAX, INTEG_MAX));
        assert!(close(gains::DELTA_MAX, VEHICLE.delta_max));
    }

    #[test]
    fn unstable_mode_is_an_eigenpair() {
        let v = VEHICLE;
        let mode = unstable_mode(&v);
        let t2 = std::f64::consts::LN_2 / mode.lambda;
        assert!((0.3..0.5).contains(&t2), "time to double {t2}");
        let x = [0.01, -0.02, 3.0, 0.004];
        let dx = v.derivative(&x, 0.0, 0.0);
        let z: f64 = (0..4).map(|i| mode.w[i] * x[i]).sum();
        let z_dot: f64 = (0..4).map(|i| mode.w[i] * dx[i]).sum();
        assert!((z_dot - mode.lambda * z).abs() < 1e-9, "{z_dot} vs {}", mode.lambda * z);
    }
}
