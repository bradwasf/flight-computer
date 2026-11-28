use crate::gains::{A, B, DELTA_MAX, DT, INTEG_MAX, K, K_DIST, L};
use crate::types::{Frame, Sample};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ControlState {
    pub xhat: [f32; 4],
    pub integ: f32,
    pub u_prev: f32,
}

impl ControlState {
    pub const ZERO: ControlState = ControlState { xhat: [0.0; 4], integ: 0.0, u_prev: 0.0 };

    pub fn predict(&self) -> [f32; 4] {
        let mut xbar = [0.0f32; 4];
        for (i, row) in A.iter().enumerate() {
            let mut acc = B[i] * self.u_prev;
            for (j, a) in row.iter().enumerate() {
                acc += a * self.xhat[j];
            }
            xbar[i] = acc;
        }
        xbar
    }

    pub fn update(&mut self, frame: Frame, xbar: [f32; 4], meas: Sample) -> i32 {
        let innov = [from_micro(meas.theta) - xbar[0], from_micro(meas.rate) - xbar[1]];
        for (i, l) in L.iter().enumerate() {
            self.xhat[i] = xbar[i] + l[0] * innov[0] + l[1] * innov[1];
        }
        let err = self.xhat[0] - from_micro(reference_urad(frame));
        self.integ = (self.integ + DT * err).clamp(-INTEG_MAX, INTEG_MAX);
        let u = -(K[0] * err + K[1] * self.xhat[1] + K[2] * self.xhat[2] + K[3] * self.integ) - K_DIST * self.xhat[3];
        self.u_prev = u.clamp(-DELTA_MAX, DELTA_MAX);
        to_micro(self.u_prev)
    }
}

pub fn expected_sample(xbar: &[f32; 4]) -> Sample {
    Sample { theta: to_micro(xbar[0]), rate: to_micro(xbar[1]) }
}

pub fn reference_urad(frame: Frame) -> i32 {
    const ONE_DEG: i64 = 17_453;
    const POINTS: [(i64, i64); 8] =
        [(0, 0), (150, 0), (200, ONE_DEG), (450, ONE_DEG), (550, -ONE_DEG), (750, -ONE_DEG), (800, 0), (1000, 0)];
    let f = (frame % 1000) as i64;
    let mut prev = POINTS[0];
    for &p in &POINTS[1..] {
        if f <= p.0 {
            return (prev.1 + (p.1 - prev.1) * (f - prev.0) / (p.0 - prev.0)) as i32;
        }
        prev = p;
    }
    0
}

fn from_micro(v: i32) -> f32 {
    v as f32 * 1e-6
}

fn to_micro(v: f32) -> i32 {
    let scaled = v * 1e6;
    (if scaled >= 0.0 { scaled + 0.5 } else { scaled - 0.5 }) as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reference_is_continuous_and_periodic() {
        for f in 0..2000 {
            let step = (reference_urad(f + 1) - reference_urad(f)).abs();
            assert!(step <= 350, "frame {f}: step {step}");
            assert_eq!(reference_urad(f), reference_urad(f + 1000));
        }
        assert_eq!(reference_urad(300), 17_453);
        assert_eq!(reference_urad(600), -17_453);
    }

    #[test]
    fn corrupted_state_cannot_panic() {
        let mut c = ControlState { xhat: [f32::NAN, f32::INFINITY, -1e38, 1e38], integ: f32::NAN, u_prev: 3e38 };
        let xbar = c.predict();
        let _ = c.update(7, xbar, Sample { theta: i32::MAX, rate: i32::MIN });
        let _ = expected_sample(&xbar);
    }
}
