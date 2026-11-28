use crate::rng::Rng;
use std::fmt;
use std::str::FromStr;

pub const MS: u64 = 1_000_000;
pub const FRAME_NS: u64 = 20 * MS;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Crash,
    Restart,
    Hang,
    Slow,
    Seu,
    Babble,
    WrongOutput,
    Byzantine,
    SensorStuck,
    SensorDrift,
    SensorHardOver,
    RxLoss,
    RxDelay,
    RxDup,
    RxCorrupt,
    RxReorder,
    TxLoss,
    TxDelay,
    TxDup,
    TxCorrupt,
    Partition,
    LinkLoss,
    LinkDelay,
    LinkCorrupt,
    Split,
}

const NAMES: [(Kind, &str); 25] = [
    (Kind::Crash, "crash"),
    (Kind::Restart, "restart"),
    (Kind::Hang, "hang"),
    (Kind::Slow, "slow"),
    (Kind::Seu, "seu"),
    (Kind::Babble, "babble"),
    (Kind::WrongOutput, "wrongout"),
    (Kind::Byzantine, "byzantine"),
    (Kind::SensorStuck, "stuck"),
    (Kind::SensorDrift, "drift"),
    (Kind::SensorHardOver, "hardover"),
    (Kind::RxLoss, "rxloss"),
    (Kind::RxDelay, "rxdelay"),
    (Kind::RxDup, "rxdup"),
    (Kind::RxCorrupt, "rxcorrupt"),
    (Kind::RxReorder, "rxreorder"),
    (Kind::TxLoss, "txloss"),
    (Kind::TxDelay, "txdelay"),
    (Kind::TxDup, "txdup"),
    (Kind::TxCorrupt, "txcorrupt"),
    (Kind::Partition, "partition"),
    (Kind::LinkLoss, "linkloss"),
    (Kind::LinkDelay, "linkdelay"),
    (Kind::LinkCorrupt, "linkcorrupt"),
    (Kind::Split, "split"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Class {
    FailSilent,
    Symmetric,
    Arbitrary,
    Beyond,
}

impl Kind {
    pub fn class(self) -> Class {
        use Kind::*;
        match self {
            Crash | Restart | Hang | Slow => Class::FailSilent,
            Seu | Babble | WrongOutput | SensorStuck | SensorDrift | SensorHardOver | RxLoss | RxDelay | RxDup
            | RxCorrupt | RxReorder | TxLoss | TxDelay | TxDup | TxCorrupt | Partition => Class::Symmetric,
            Byzantine | LinkLoss | LinkDelay | LinkCorrupt => Class::Arbitrary,
            Split => Class::Beyond,
        }
    }

    pub fn is_sensor(self) -> bool {
        matches!(self, Kind::SensorStuck | Kind::SensorDrift | Kind::SensorHardOver)
    }

    pub fn must_exclude(self) -> bool {
        matches!(self, Kind::Crash | Kind::Restart | Kind::Hang | Kind::Partition | Kind::WrongOutput)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fault {
    pub kind: Kind,
    pub param: i64,
    pub node: u8,
    pub at: u64,
    pub dur: u64,
    pub salt: u32,
}

impl Fault {
    pub fn end(&self) -> Option<u64> {
        match self.kind {
            Kind::Crash => None,
            Kind::Seu => Some(self.at),
            _ => Some(self.at + self.dur),
        }
    }
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = NAMES.iter().find(|(k, _)| *k == self.kind).map_or("?", |(_, n)| n);
        write!(f, "{name}({})@{}+{}:r{}#{}", self.param, self.at / 1000, self.dur / 1000, self.node, self.salt)
    }
}

impl FromStr for Fault {
    type Err = String;

    fn from_str(s: &str) -> Result<Fault, String> {
        let err = || format!("bad fault spec '{s}', expected kind(param)@start_us+dur_us:rNODE#salt");
        let (name, rest) = s.split_once('(').ok_or_else(err)?;
        let (param, rest) = rest.split_once(")@").ok_or_else(err)?;
        let (at, rest) = rest.split_once('+').ok_or_else(err)?;
        let (dur, rest) = rest.split_once(":r").ok_or_else(err)?;
        let (node, salt) = rest.split_once('#').ok_or_else(err)?;
        let kind = NAMES.iter().find(|(_, n)| *n == name).ok_or_else(err)?.0;
        Ok(Fault {
            kind,
            param: param.parse().map_err(|_| err())?,
            node: node.parse().map_err(|_| err())?,
            at: at.parse::<u64>().map_err(|_| err())? * 1000,
            dur: dur.parse::<u64>().map_err(|_| err())? * 1000,
            salt: salt.parse().map_err(|_| err())?,
        })
    }
}

pub fn format_schedule(faults: &[Fault]) -> String {
    faults.iter().map(|f| f.to_string()).collect::<Vec<_>>().join(";")
}

pub fn parse_schedule(s: &str) -> Result<Vec<Fault>, String> {
    s.split(';').filter(|p| !p.trim().is_empty()).map(|p| p.trim().parse()).collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Profile {
    Hypothesis,
    Byzantine,
    Chaos,
}

impl FromStr for Profile {
    type Err = String;
    fn from_str(s: &str) -> Result<Profile, String> {
        match s {
            "hypothesis" => Ok(Profile::Hypothesis),
            "byzantine" => Ok(Profile::Byzantine),
            "chaos" => Ok(Profile::Chaos),
            _ => Err(format!("unknown profile '{s}' (hypothesis | byzantine | chaos)")),
        }
    }
}

pub const RECOVERY_GAP: u64 = 45 * FRAME_NS;

const SILENT: [Kind; 4] = [Kind::Restart, Kind::Hang, Kind::Slow, Kind::Crash];
const SYMMETRIC: [Kind; 16] = [
    Kind::Seu,
    Kind::Babble,
    Kind::WrongOutput,
    Kind::SensorStuck,
    Kind::SensorDrift,
    Kind::SensorHardOver,
    Kind::RxLoss,
    Kind::RxDelay,
    Kind::RxDup,
    Kind::RxCorrupt,
    Kind::RxReorder,
    Kind::TxLoss,
    Kind::TxDelay,
    Kind::TxDup,
    Kind::TxCorrupt,
    Kind::Partition,
];
const ARBITRARY: [Kind; 4] = [Kind::Byzantine, Kind::LinkLoss, Kind::LinkDelay, Kind::LinkCorrupt];

fn draw(rng: &mut Rng, kind: Kind, node: u8, at: u64) -> Fault {
    let pct = |r: &mut Rng| r.pick(&[10, 50, 100]);
    let sign = |r: &mut Rng| if r.chance(0.5) { 1 } else { -1 };
    let param = match kind {
        Kind::Slow => rng.pick(&[200, 1_500, 30_000]),
        Kind::Seu => rng.below(240) as i64,
        Kind::Babble => rng.pick(&[4, 20, 40]),
        Kind::WrongOutput => sign(rng) * rng.pick(&[1, 1_000, 100_000]),
        Kind::SensorDrift => sign(rng) * rng.range(3_000, 40_000) as i64,
        Kind::SensorHardOver => sign(rng),
        Kind::RxLoss | Kind::RxDup | Kind::RxCorrupt | Kind::RxReorder => pct(rng),
        Kind::TxLoss | Kind::TxDup | Kind::TxCorrupt | Kind::LinkLoss | Kind::LinkCorrupt => pct(rng),
        Kind::RxDelay => rng.pick(&[300, 3_000, 8_000]),
        Kind::TxDelay => rng.pick(&[500, 2_500, 5_000, 12_000, 30_000]),
        Kind::LinkDelay => rng.pick(&[1_000, 5_000, 9_000]),
        Kind::Split => rng.range(1, 6) as i64,
        _ => 0,
    };
    let dur = match kind {
        Kind::Crash | Kind::Seu => 0,
        _ => rng.range(50, 2_500) * MS,
    };
    Fault { kind, param, node, at, dur, salt: rng.next_u64() as u32 }
}

pub fn generate(seed: u64, n: u8, frames: u32, profile: Profile) -> Vec<Fault> {
    let mut rng = Rng::stream(seed, 0xFA17);
    let end = frames as u64 * FRAME_NS;
    let mut faults = Vec::new();
    match profile {
        Profile::Hypothesis | Profile::Byzantine => {
            let mut alive: Vec<u8> = (0..n).collect();
            let budget = rng.range(1, 6);
            let mut at = rng.range(200, 1_500) * MS;
            while (faults.len() as u64) < budget {
                let pool: Vec<Kind> = match (profile, alive.len()) {
                    (Profile::Byzantine, _) => vec![Kind::Byzantine],
                    (_, 0 | 1) => break,
                    (_, 2) => SILENT.to_vec(),
                    (_, 3) => [&SILENT[..], &SYMMETRIC[..]].concat(),
                    _ => [&SILENT[..], &SYMMETRIC[..], &ARBITRARY[..], &ARBITRARY[..]].concat(),
                };
                let mut kind = rng.pick(&pool);
                if kind == Kind::Crash && rng.chance(0.6) {
                    kind = Kind::Restart;
                }
                let node = rng.pick(&alive);
                let fault = draw(&mut rng, kind, node, at);
                if fault.at + fault.dur + RECOVERY_GAP + FRAME_NS > end {
                    break;
                }
                faults.push(fault);
                if kind == Kind::Crash {
                    alive.retain(|&r| r != node);
                }
                at = fault.at + fault.dur + RECOVERY_GAP + rng.range(0, 2_000) * MS;
            }
        }
        Profile::Chaos => {
            let all: Vec<Kind> = NAMES.iter().map(|(k, _)| *k).collect();
            for _ in 0..rng.range(2, 4) {
                let at = rng.range(200, (end / MS * 3 / 4).saturating_sub(2_500).max(300)) * MS;
                let kind = rng.pick(&all);
                let node = rng.below(n as u64) as u8;
                faults.push(draw(&mut rng, kind, node, at));
            }
            faults.sort_by_key(|f| f.at);
        }
    }
    faults
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schedules_round_trip_through_text() {
        for seed in 0..300 {
            for profile in [Profile::Hypothesis, Profile::Byzantine, Profile::Chaos] {
                let faults = generate(seed, 4, 1000, profile);
                assert_eq!(parse_schedule(&format_schedule(&faults)).unwrap(), faults);
            }
        }
        assert!(parse_schedule("crash(0)@12+0:r1").is_err());
        assert!(parse_schedule("teleport(0)@12+0:r1#0").is_err());
    }

    #[test]
    fn hypothesis_schedules_respect_the_hypothesis() {
        for seed in 0..2000 {
            for n in [3u8, 4] {
                let faults = generate(seed, n, 1000, Profile::Hypothesis);
                assert!(!faults.is_empty(), "seed {seed}");
                let mut healthy = n;
                let mut busy_until = 0;
                for f in &faults {
                    assert!(f.at >= busy_until, "seed {seed}: overlapping faults");
                    let allowed = match healthy {
                        4 => Class::Arbitrary,
                        3 => Class::Symmetric,
                        _ => Class::FailSilent,
                    };
                    assert!(healthy >= 2 && f.kind.class() <= allowed, "seed {seed}: {f} with {healthy} healthy");
                    busy_until = f.at + f.dur + RECOVERY_GAP;
                    if f.kind == Kind::Crash {
                        healthy -= 1;
                    }
                }
            }
        }
    }
}
