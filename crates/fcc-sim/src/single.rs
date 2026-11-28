use crate::plant::{Plant, Wind, DEG, ENVELOPE_THETA};
use crate::rng::Rng;
use fcc_core::control::{reference_urad, ControlState};
use fcc_core::{Sample, Timing};

pub const NOISE_THETA: f64 = 350.0;
pub const NOISE_RATE: f64 = 870.0;

pub fn measure(x: &[f64; 4], bias: (f64, f64), rng: &mut Rng) -> Sample {
    Sample {
        theta: (x[0] * 1e6 + bias.0 + NOISE_THETA * rng.noise()).round() as i32,
        rate: (x[1] * 1e6 + bias.1 + NOISE_RATE * rng.noise()).round() as i32,
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Outage {
    pub start: u32,
    pub frames: u32,
    pub kick: f64,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Flight {
    pub max_err: f64,
    pub max_delta: f64,
    pub max_mode: f64,
    pub mode_at_outage: f64,
    pub cmd_at_outage: f64,
    pub recovered: bool,
}

pub fn fly(seed: u64, frames: u32, windy: bool, outage: Option<Outage>, mode_w: &[f64; 4]) -> Flight {
    let t = Timing::SIM;
    let wind = if windy { Wind::random(Rng::stream(seed, 1), frames as f64 * 0.02) } else { Wind::calm() };
    let mut plant = Plant::new(wind);
    let mut noise = Rng::stream(seed, 2);
    let mut ctrl = ControlState::ZERO;
    let mut out = Flight::default();
    for k in 0..frames {
        let start = k as u64 * t.frame as u64;
        plant.advance(start + t.tx as u64);
        if let Some(o) = outage.filter(|o| o.start == k) {
            plant.x[1] += o.kick;
            out.mode_at_outage = (0..4).map(|i| mode_w[i] * plant.x[i]).sum();
            out.cmd_at_outage = plant.cmd;
        }
        let sample = measure(&plant.x, (0.0, 0.0), &mut noise);
        let xbar = ctrl.predict();
        let cmd = ctrl.update(k, xbar, sample);
        plant.advance(start + t.r2 as u64 + t.link_delay as u64);
        if !outage.is_some_and(|o| (o.start..o.start + o.frames).contains(&k)) {
            plant.cmd = cmd as f64 * 1e-6;
        }
        let err = (plant.x[0] - reference_urad(k) as f64 * 1e-6).abs();
        out.max_err = out.max_err.max(err);
        out.max_delta = out.max_delta.max(plant.x[3].abs());
        out.max_mode = out.max_mode.max((0..4).map(|i| mode_w[i] * plant.x[i]).sum::<f64>().abs());
        if err > 30.0 * DEG {
            return out;
        }
    }
    let end = plant.x[0] - reference_urad(frames - 1) as f64 * 1e-6;
    out.recovered = end.abs() < ENVELOPE_THETA / 3.0;
    out
}
