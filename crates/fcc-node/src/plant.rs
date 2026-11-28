use crate::telemetry::PlantTelemetry;
use crate::{addr, arg, Clock, Port, MONITOR_PORT, SENSOR_MAGIC};
use fcc_core::control::reference_urad;
use fcc_core::{Members, Timing, Voter, VoterEvent};
use fcc_sim::plant::{Plant, Wind, DEG};
use fcc_sim::rng::Rng;
use fcc_sim::single::measure;

const SENSOR_PERIOD: u64 = 1_000_000;
const TELEMETRY_PERIOD: u64 = 20_000_000;

pub fn run() -> std::io::Result<()> {
    crate::request_low_latency_scheduling();
    let n: u8 = arg("--n", 3);
    let base: u16 = arg("--base-port", 47000);
    let seed: u64 = arg("--seed", 1);
    let mut port = Port::bind(addr(base, crate::PLANT_PORT), 100_000)?;
    let clock = Clock::new(0);
    let mut plant = Plant::new(Wind::turbulent(Rng::stream(seed, 1), 0.25 * DEG));
    let mut voter = Voter::new(n, Timing::HOST, Members::EMPTY);
    let mut sensors: Vec<(Rng, (f64, f64))> = (0..n as u64)
        .map(|i| {
            let mut rng = Rng::stream(seed, 100 + i);
            let bias = (350.0 * (2.0 * rng.unit() - 1.0), 870.0 * (2.0 * rng.unit() - 1.0));
            (rng, bias)
        })
        .collect();

    let (mut next_sensor, mut next_telemetry) = (0, 0);
    let mut failsafes = 0;
    let mut buf = [0u8; 128];
    loop {
        let now = clock.now();
        let mut events = vec![voter.poll(now)];
        if now >= next_sensor {
            plant.advance(now);
            for (i, (rng, bias)) in sensors.iter_mut().enumerate() {
                let s = measure(&plant.x, *bias, rng);
                let mut datagram = [SENSOR_MAGIC; 9];
                datagram[1..5].copy_from_slice(&s.theta.to_le_bytes());
                datagram[5..9].copy_from_slice(&s.rate.to_le_bytes());
                port.sock.send_to(&datagram, addr(base, i as u16))?;
            }
            next_sensor = now + SENSOR_PERIOD;
        }
        if now >= next_telemetry {
            next_telemetry = now + TELEMETRY_PERIOD;
            let frame = voter.last_applied().unwrap_or(0);
            let line = PlantTelemetry {
                t: now as f64 * 1e-9,
                theta_deg: plant.x[0] / DEG,
                ref_deg: reference_urad(frame) as f64 * 1e-6 / DEG,
                delta_deg: plant.x[3] / DEG,
                cmd_deg: plant.cmd / DEG,
                members: voter.members(),
                failsafe: voter.failsafe(),
                frame,
                failsafes,
            }
            .encode();
            port.sock.send_to(line.as_bytes(), addr(base, MONITOR_PORT))?;
        }
        let deadline = voter.next_deadline().unwrap_or(u64::MAX).min(next_sensor).min(next_telemetry);
        if let Some((len, from)) = port.recv_until(&clock, deadline, &mut buf) {
            let link = from.port().wrapping_sub(base);
            if link < n as u16 {
                events.push(voter.on_message(clock.now(), link as u8, &buf[..len]));
            }
        }
        for event in events.into_iter().flatten() {
            match event {
                VoterEvent::Applied(applied) => {
                    plant.advance(clock.now());
                    plant.cmd = applied.cmd as f64 * 1e-6;
                }
                VoterEvent::Failsafe => failsafes += 1,
            }
        }
    }
}
