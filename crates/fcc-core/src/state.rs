use crate::codec::SNAPSHOT_LEN;
use crate::control::{expected_sample, ControlState};
use crate::types::*;
use crate::vote::mid_value;

pub type Agreed = [Option<Sample>; MAX_N];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Replicated {
    pub ctrl: ControlState,
    pub members: Members,
    pub sensor_failed: Members,
    pub sensor_cnt: [u8; MAX_N],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Computed {
    pub voted: Sample,
    pub cmd: i32,
    pub hash: u64,
}

impl Replicated {
    pub const fn new(members: Members) -> Replicated {
        Replicated { ctrl: ControlState::ZERO, members, sensor_failed: Members::EMPTY, sensor_cnt: [0; MAX_N] }
    }

    pub fn step(&mut self, frame: Frame, agreed: &Agreed) -> Computed {
        let xbar = self.ctrl.predict();
        let expected = expected_sample(&xbar);

        let mut theta = [0i32; MAX_N];
        let mut rate = [0i32; MAX_N];
        let mut n = 0;
        for id in self.members.without(self.sensor_failed).iter() {
            if let Some(s) = agreed[id as usize] {
                theta[n] = s.theta;
                rate[n] = s.rate;
                n += 1;
            }
        }
        let voted = Sample {
            theta: select(&theta[..n], expected.theta, SENSOR_THR_THETA),
            rate: select(&rate[..n], expected.rate, SENSOR_THR_RATE),
        };

        for id in 0..MAX_N as u8 {
            let i = id as usize;
            if !self.members.contains(id) {
                self.sensor_cnt[i] = 0;
                self.sensor_failed.remove(id);
            } else if let Some(s) = agreed[i] {
                let miscompare =
                    far(s.theta, voted.theta, SENSOR_THR_THETA) || far(s.rate, voted.rate, SENSOR_THR_RATE);
                self.sensor_cnt[i] = if miscompare {
                    self.sensor_cnt[i].saturating_add(SENSOR_INC).min(SENSOR_MAX)
                } else {
                    self.sensor_cnt[i].saturating_sub(SENSOR_DEC)
                };
                if self.sensor_cnt[i] >= SENSOR_TRIP {
                    self.sensor_failed.insert(id);
                } else if self.sensor_cnt[i] == 0 {
                    self.sensor_failed.remove(id);
                }
            }
        }

        let cmd = self.ctrl.update(frame, xbar, voted);
        Computed { voted, cmd, hash: self.hash(frame) }
    }

    pub fn hash(&self, frame: Frame) -> u64 {
        let snapshot = self.snapshot();
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        #[cfg(not(feature = "mut_hash_skips_integrator"))]
        let hashed = snapshot.iter();
        #[cfg(feature = "mut_hash_skips_integrator")]
        let hashed = snapshot[..16].iter().chain(snapshot[20..].iter());
        for &b in frame.to_le_bytes().iter().chain(hashed) {
            h = (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3);
        }
        h
    }

    pub fn snapshot(&self) -> [u8; SNAPSHOT_LEN] {
        let mut out = [0u8; SNAPSHOT_LEN];
        let c = &self.ctrl;
        let floats = [c.xhat[0], c.xhat[1], c.xhat[2], c.xhat[3], c.integ, c.u_prev];
        for (i, f) in floats.iter().enumerate() {
            out[4 * i..4 * i + 4].copy_from_slice(&f.to_bits().to_le_bytes());
        }
        out[24] = self.members.0;
        out[25] = self.sensor_failed.0;
        out[26..30].copy_from_slice(&self.sensor_cnt);
        out
    }

    pub fn from_snapshot(raw: &[u8; SNAPSHOT_LEN]) -> Replicated {
        let f =
            |i: usize| f32::from_bits(u32::from_le_bytes([raw[4 * i], raw[4 * i + 1], raw[4 * i + 2], raw[4 * i + 3]]));
        Replicated {
            ctrl: ControlState { xhat: [f(0), f(1), f(2), f(3)], integ: f(4), u_prev: f(5) },
            members: Members(raw[24]),
            sensor_failed: Members(raw[25]),
            sensor_cnt: [raw[26], raw[27], raw[28], raw[29]],
        }
    }
}

fn select(vals: &[i32], expected: i32, threshold: i32) -> i32 {
    match *vals {
        [] => expected,
        [a, b] if far(a, b, threshold.saturating_mul(2)) => {
            if (a as i64 - expected as i64).abs() <= (b as i64 - expected as i64).abs() {
                a
            } else {
                b
            }
        }
        _ => mid_value(vals).unwrap_or(expected),
    }
}

fn far(a: i32, b: i32, threshold: i32) -> bool {
    (a as i64 - b as i64).abs() > threshold as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(theta: i32) -> Option<Sample> {
        Some(Sample { theta, rate: 0 })
    }

    #[test]
    fn snapshot_round_trips_every_byte_pattern() {
        let mut raw = [0u8; SNAPSHOT_LEN];
        for (i, b) in raw.iter_mut().enumerate() {
            *b = (i as u8).wrapping_mul(37).wrapping_add(11);
        }
        assert_eq!(Replicated::from_snapshot(&raw).snapshot(), raw);
    }

    #[test]
    fn hard_over_sensor_is_masked_then_voted_out_then_readmitted() {
        let mut r = Replicated::new(Members::all(3));
        for frame in 0..3 {
            let c = r.step(frame, &[s(100), s(120), s(500_000), None]);
            assert_eq!(c.voted.theta, 120, "median masks the hard-over");
        }
        assert!(r.sensor_failed.contains(2));
        let c = r.step(3, &[s(100), s(120), s(500_000), None]);
        assert_eq!(c.voted.theta, 110, "two healthy sensors are averaged");
        for frame in 4..4 + SENSOR_MAX as u32 {
            r.step(frame, &[s(100), s(120), s(110), None]);
        }
        assert!(r.sensor_failed.is_empty());
    }

    #[test]
    fn two_disagreeing_sensors_fall_back_to_the_prediction() {
        let mut r = Replicated::new(Members(0b011));
        let c = r.step(0, &[s(50), s(400_000), None, None]);
        assert_eq!(c.voted.theta, 50, "prediction is zero, so the near sensor wins");
    }

    #[test]
    fn hash_depends_on_frame_and_state() {
        let a = Replicated::new(Members::all(3));
        let mut b = a;
        b.ctrl.integ = 1e-9;
        assert_ne!(a.hash(1), a.hash(2));
        assert_ne!(a.hash(1), b.hash(1));
    }
}
