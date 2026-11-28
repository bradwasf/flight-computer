use crate::telemetry::ReplicaTelemetry;
use crate::{addr, arg, Clock, Port, MONITOR_PORT, PLANT_PORT, SENSOR_MAGIC};
use fcc_core::{Config, Dest, FrameReport, Outbox, Replica, Sample, Timing};
use std::time::Duration;

pub fn run() -> std::io::Result<()> {
    crate::request_low_latency_scheduling();
    let id: u8 = arg("--id", 0);
    let n: u8 = arg("--n", 3);
    let base: u16 = arg("--base-port", 47000);
    assert!((3..=4).contains(&n) && id < n, "need --n 3|4 and --id < n");
    let mut port = Port::bind(addr(base, id as u16), arg("--spin-us", 3_000u64) * 1000)?;
    let clock = Clock::new(arg("--drift-ppm", 0));
    let timing = Timing::HOST;
    let mut replica = Replica::new(Config { n, id, timing });

    let mut sample = Sample::default();
    let mut partitioned = false;
    let mut last_report: Option<FrameReport> = None;
    let mut last_cmd = 0;
    let mut last_telemetry = 0;
    let mut wake = 0;
    let mut buf = [0u8; 128];
    loop {
        let now = clock.now();
        if now >= wake {
            let mut out = Outbox::default();
            wake = replica.poll(now, || sample, &mut out);
            if !partitioned {
                for (dest, datagram) in out.datagrams() {
                    for peer in (0..n).filter(|&p| p != id) {
                        port.sock.send_to(datagram.bytes(), addr(base, peer as u16))?;
                    }
                    if dest == Dest::PeersAndPlant {
                        port.sock.send_to(datagram.bytes(), addr(base, PLANT_PORT))?;
                    }
                }
            }
            if let Some(c) = out.computed {
                last_cmd = c.computed.cmd;
            }
            last_report = out.frame_end.or(last_report);
            if out.frame_end.is_some() || now > last_telemetry + 100_000_000 {
                last_telemetry = now;
                let s = replica.status();
                let line = ReplicaTelemetry {
                    id,
                    mode: s.mode,
                    frame: s.frame,
                    members: s.members,
                    sensors_out: s.sensor_failed,
                    fault_cnt: s.fault_cnt,
                    need_state: s.need_state,
                    correction: last_report.map_or(0, |r| r.correction),
                    cmd: last_cmd,
                    verdict: last_report.map_or("-".to_string(), |r| format!("{:?}", r.verdict)),
                    rejected: s.rejected,
                    overruns: s.overruns,
                    scrubs: s.scrubs,
                }
                .encode();
                port.sock.send_to(line.as_bytes(), addr(base, MONITOR_PORT))?;
            }
            continue;
        }
        let Some((len, from)) = port.recv_until(&clock, wake, &mut buf) else { continue };
        let link = from.port().wrapping_sub(base);
        let bytes = &buf[..len];
        if link == PLANT_PORT {
            if let [SENSOR_MAGIC, t0, t1, t2, t3, r0, r1, r2, r3] = *bytes {
                sample =
                    Sample { theta: i32::from_le_bytes([t0, t1, t2, t3]), rate: i32::from_le_bytes([r0, r1, r2, r3]) };
            }
        } else if link == MONITOR_PORT {
            let text = std::str::from_utf8(bytes).unwrap_or("");
            let mut words = text.split_whitespace();
            match (words.next(), words.next()) {
                (Some("flip"), Some(bit)) => replica.flip_state_bit(bit.parse().unwrap_or(0)),
                (Some("partition"), Some(state)) => partitioned = state == "on",
                (Some("hang"), Some(ms)) => std::thread::sleep(Duration::from_millis(ms.parse().unwrap_or(0))),
                _ => {}
            }
        } else if link < n as u16 && !partitioned {
            replica.on_message(clock.now(), link as u8, bytes);
        }
    }
}
