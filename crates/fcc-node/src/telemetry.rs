use fcc_core::{Members, Mode};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq)]
pub struct ReplicaTelemetry {
    pub id: u8,
    pub mode: Mode,
    pub frame: u32,
    pub members: Members,
    pub sensors_out: Members,
    pub fault_cnt: [u8; 4],
    pub need_state: bool,
    pub correction: i64,
    pub cmd: i32,
    pub verdict: String,
    pub rejected: u32,
    pub overruns: u32,
    pub scrubs: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlantTelemetry {
    pub t: f64,
    pub theta_deg: f64,
    pub ref_deg: f64,
    pub delta_deg: f64,
    pub cmd_deg: f64,
    pub members: Members,
    pub failsafe: bool,
    pub frame: u32,
    pub failsafes: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Telemetry {
    Replica(ReplicaTelemetry),
    Plant(PlantTelemetry),
}

impl ReplicaTelemetry {
    pub fn encode(&self) -> String {
        let f = self.fault_cnt;
        format!(
            "R id={} mode={} frame={} mem={} sout={} fc={},{},{},{} need={} corr={} cmd={} verdict={} rej={} ovr={} scr={}",
            self.id, self.mode as u8, self.frame, self.members.0, self.sensors_out.0, f[0], f[1], f[2], f[3],
            self.need_state as u8, self.correction, self.cmd, self.verdict, self.rejected, self.overruns, self.scrubs
        )
    }
}

impl PlantTelemetry {
    pub fn encode(&self) -> String {
        format!(
            "P t={:.3} theta={:.5} ref={:.5} delta={:.5} cmd={:.5} mem={} failsafe={} frame={} failsafes={}",
            self.t,
            self.theta_deg,
            self.ref_deg,
            self.delta_deg,
            self.cmd_deg,
            self.members.0,
            self.failsafe as u8,
            self.frame,
            self.failsafes
        )
    }
}

pub fn parse(line: &str) -> Option<Telemetry> {
    let mut parts = line.split_whitespace();
    let kind = parts.next()?;
    let kv: BTreeMap<&str, &str> = parts.filter_map(|p| p.split_once('=')).collect();
    let num = |k: &str| kv.get(k)?.parse::<f64>().ok();
    let int = |k: &str| kv.get(k)?.parse::<i64>().ok();
    match kind {
        "R" => {
            let mut fault_cnt = [0u8; 4];
            for (slot, v) in fault_cnt.iter_mut().zip(kv.get("fc")?.split(',')) {
                *slot = v.parse().ok()?;
            }
            Some(Telemetry::Replica(ReplicaTelemetry {
                id: int("id")? as u8,
                mode: Mode::from_u8(int("mode")? as u8)?,
                frame: int("frame")? as u32,
                members: Members(int("mem")? as u8),
                sensors_out: Members(int("sout")? as u8),
                fault_cnt,
                need_state: int("need")? != 0,
                correction: int("corr")?,
                cmd: int("cmd")? as i32,
                verdict: kv.get("verdict")?.to_string(),
                rejected: int("rej")? as u32,
                overruns: int("ovr")? as u32,
                scrubs: int("scr")? as u32,
            }))
        }
        "P" => Some(Telemetry::Plant(PlantTelemetry {
            t: num("t")?,
            theta_deg: num("theta")?,
            ref_deg: num("ref")?,
            delta_deg: num("delta")?,
            cmd_deg: num("cmd")?,
            members: Members(int("mem")? as u8),
            failsafe: int("failsafe")? != 0,
            frame: int("frame")? as u32,
            failsafes: int("failsafes")? as u32,
        })),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn telemetry_round_trips() {
        let r = ReplicaTelemetry {
            id: 2,
            mode: Mode::Shadow,
            frame: 77,
            members: Members(0b1011),
            sensors_out: Members(0b0100),
            fault_cnt: [1, 0, 12, 3],
            need_state: true,
            correction: -12_345,
            cmd: -42,
            verdict: "Majority".into(),
            rejected: 9,
            overruns: 1,
            scrubs: 2,
        };
        assert_eq!(parse(&r.encode()), Some(Telemetry::Replica(r)));
        let p = PlantTelemetry {
            t: 1.5,
            theta_deg: -0.25,
            ref_deg: 1.0,
            delta_deg: 0.5,
            cmd_deg: 0.75,
            members: Members(7),
            failsafe: true,
            frame: 5,
            failsafes: 3,
        };
        assert_eq!(parse(&p.encode()), Some(Telemetry::Plant(p)));
        assert_eq!(parse("garbage"), None);
    }
}
