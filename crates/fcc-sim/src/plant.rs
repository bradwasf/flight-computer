use crate::rng::Rng;

pub const DEG: f64 = std::f64::consts::PI / 180.0;

#[derive(Clone, Copy, Debug)]
pub struct Vehicle {
    pub mu_alpha: f64,
    pub mu_c: f64,
    pub a_theta: f64,
    pub a_alpha: f64,
    pub a_delta: f64,
    pub v: f64,
    pub tau: f64,
    pub delta_max: f64,
}

pub const VEHICLE: Vehicle = Vehicle {
    mu_alpha: 3.0,
    mu_c: 4.0,
    a_theta: 25.0,
    a_alpha: 20.0,
    a_delta: 25.0,
    v: 450.0,
    tau: 0.05,
    delta_max: 5.0 * DEG,
};

pub const ENVELOPE_THETA: f64 = 3.0 * DEG;

pub type State = [f64; 4];

impl Vehicle {
    pub fn derivative(&self, x: &State, u: f64, alpha_wind: f64) -> State {
        let alpha = x[0] - x[2] / self.v + alpha_wind;
        [
            x[1],
            self.mu_alpha * alpha + self.mu_c * x[3],
            self.a_theta * x[0] + self.a_alpha * alpha - self.a_delta * x[3],
            (u.clamp(-self.delta_max, self.delta_max) - x[3]) / self.tau,
        ]
    }

    pub fn rk4(&self, x: &State, u: f64, alpha_wind: f64, h: f64) -> State {
        let add = |a: &State, b: &State, k: f64| [a[0] + k * b[0], a[1] + k * b[1], a[2] + k * b[2], a[3] + k * b[3]];
        let k1 = self.derivative(x, u, alpha_wind);
        let k2 = self.derivative(&add(x, &k1, h / 2.0), u, alpha_wind);
        let k3 = self.derivative(&add(x, &k2, h / 2.0), u, alpha_wind);
        let k4 = self.derivative(&add(x, &k3, h), u, alpha_wind);
        let mut out = *x;
        for i in 0..4 {
            out[i] += h / 6.0 * (k1[i] + 2.0 * k2[i] + 2.0 * k3[i] + k4[i]);
        }
        out
    }
}

#[derive(Clone, Debug)]
pub struct Wind {
    rng: Rng,
    turbulence: f64,
    sigma: f64,
    gust_start: f64,
    gust_len: f64,
    gust_amp: f64,
}

const WIND_STEP_NS: u64 = 10_000_000;
const WIND_A: f64 = 0.99;
const WIND_S: f64 = 0.141_067_359_796_658_85;

impl Wind {
    pub fn calm() -> Wind {
        Wind { rng: Rng::new(0), turbulence: 0.0, sigma: 0.0, gust_start: 0.0, gust_len: 1.0, gust_amp: 0.0 }
    }

    pub fn turbulent(rng: Rng, sigma: f64) -> Wind {
        Wind { rng, sigma, ..Wind::calm() }
    }

    pub fn random(mut rng: Rng, duration: f64) -> Wind {
        let sigma = (0.1 + 0.3 * rng.unit()) * DEG;
        let gust_len = 1.0 + 2.0 * rng.unit();
        let gust_start = 1.0 + rng.unit() * (duration - gust_len - 2.0).max(0.0);
        let gust_amp = (0.5 + 1.5 * rng.unit()) * DEG * if rng.chance(0.5) { 1.0 } else { -1.0 };
        Wind { rng, turbulence: 0.0, sigma, gust_start, gust_len, gust_amp }
    }

    fn step(&mut self) {
        self.turbulence = WIND_A * self.turbulence + self.sigma * WIND_S * self.rng.noise();
    }

    fn alpha(&self, t: f64) -> f64 {
        let s = (t - self.gust_start) / self.gust_len;
        let gust = if (0.0..=1.0).contains(&s) { self.gust_amp * 16.0 * s * s * (1.0 - s) * (1.0 - s) } else { 0.0 };
        self.turbulence + gust
    }
}

#[derive(Clone, Debug)]
pub struct Plant {
    pub vehicle: Vehicle,
    pub x: State,
    pub cmd: f64,
    pub t_ns: u64,
    wind: Wind,
}

const STEP_NS: u64 = 1_000_000;

impl Plant {
    pub fn new(wind: Wind) -> Plant {
        Plant { vehicle: VEHICLE, x: [0.0; 4], cmd: 0.0, t_ns: 0, wind }
    }

    pub fn advance(&mut self, t_ns: u64) {
        while self.t_ns < t_ns {
            let next = ((self.t_ns / STEP_NS + 1) * STEP_NS).min(t_ns);
            let h = (next - self.t_ns) as f64 * 1e-9;
            let alpha = self.wind.alpha(self.t_ns as f64 * 1e-9);
            self.x = self.vehicle.rk4(&self.x, self.cmd, alpha, h);
            self.t_ns = next;
            if next % WIND_STEP_NS == 0 {
                self.wind.step();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_loop_diverges_with_the_expected_time_to_double() {
        let mut p = Plant::new(Wind::calm());
        p.x = [1e-3, 1e-3 * VEHICLE.mu_alpha.sqrt(), 0.0, 0.0];
        p.advance(1_000_000_000);
        let theta_1 = p.x[0];
        p.advance(1_400_000_000);
        let ratio = p.x[0] / theta_1;
        assert!((1.9..2.1).contains(&ratio), "ratio {ratio}");
    }

    #[test]
    fn integration_is_insensitive_to_how_time_is_sliced() {
        let mut a = Plant::new(Wind::random(Rng::new(5), 20.0));
        let mut b = a.clone();
        a.cmd = 0.01;
        b.cmd = 0.01;
        a.advance(500_000_000);
        for k in 1..=500 {
            b.advance(k * 1_000_000 - 333_333);
            b.advance(k * 1_000_000);
        }
        for i in 0..4 {
            assert!((a.x[i] - b.x[i]).abs() < 1e-9, "state {i}");
        }
    }
}
