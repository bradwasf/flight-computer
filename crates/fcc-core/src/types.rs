pub const MAX_N: usize = 4;

pub type ReplicaId = u8;
pub type Frame = u32;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sample {
    pub theta: i32,
    pub rate: i32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Members(pub u8);

impl Members {
    pub const EMPTY: Members = Members(0);

    pub const fn all(n: u8) -> Members {
        Members((1u8 << n) - 1)
    }
    pub const fn only(id: ReplicaId) -> Members {
        Members(1 << id)
    }
    pub const fn contains(self, id: ReplicaId) -> bool {
        (id as usize) < MAX_N && self.0 & (1 << id) != 0
    }
    pub fn insert(&mut self, id: ReplicaId) {
        self.0 |= 1 << id;
    }
    pub fn remove(&mut self, id: ReplicaId) {
        self.0 &= !(1 << id);
    }
    pub const fn without(self, other: Members) -> Members {
        Members(self.0 & !other.0)
    }
    pub const fn and(self, other: Members) -> Members {
        Members(self.0 & other.0)
    }
    pub const fn count(self) -> u32 {
        (self.0 & 0x0f).count_ones()
    }
    pub const fn is_empty(self) -> bool {
        self.0 & 0x0f == 0
    }
    pub fn lowest(self) -> Option<ReplicaId> {
        self.iter().next()
    }
    pub fn iter(self) -> impl Iterator<Item = ReplicaId> {
        (0..MAX_N as u8).filter(move |&i| self.contains(i))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Mode {
    Listen = 0,
    Integrating = 1,
    Shadow = 2,
    Active = 3,
}

impl Mode {
    pub const fn from_u8(v: u8) -> Option<Mode> {
        match v {
            0 => Some(Mode::Listen),
            1 => Some(Mode::Integrating),
            2 => Some(Mode::Shadow),
            3 => Some(Mode::Active),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timing {
    pub frame: i64,
    pub tx: i64,
    pub r1: i64,
    pub r2: i64,
    pub r3: i64,
    pub slack: i64,
    pub link_delay: i64,
    pub sync_window: i64,
    pub max_step: i64,
}

impl Timing {
    pub const SIM: Timing = Timing {
        frame: 20_000_000,
        tx: 1_000_000,
        r1: 5_000_000,
        r2: 9_000_000,
        r3: 13_000_000,
        slack: 300_000,
        link_delay: 150_000,
        sync_window: 1_000_000,
        max_step: 150_000,
    };
    pub const HOST: Timing = Timing {
        frame: 20_000_000,
        tx: 1_000_000,
        r1: 6_000_000,
        r2: 11_000_000,
        r3: 16_000_000,
        slack: 3_500_000,
        link_delay: 100_000,
        sync_window: 4_800_000,
        max_step: 500_000,
    };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    pub n: u8,
    pub id: ReplicaId,
    pub timing: Timing,
}

impl Config {
    pub const fn relay_round(&self) -> bool {
        self.n >= 4
    }
    pub const fn all(&self) -> Members {
        Members::all(self.n)
    }
}

pub const FAULT_INC: u8 = 2;
pub const FAULT_DEC: u8 = 1;
#[cfg(not(feature = "mut_persistence_off_by_one"))]
pub const FAULT_TRIP: u8 = 5;
#[cfg(feature = "mut_persistence_off_by_one")]
pub const FAULT_TRIP: u8 = 4;
pub const FAULT_MAX: u8 = 12;
pub const SILENT_FRAMES: u8 = 8;
pub const BABBLE_LIMIT: u8 = 16;
pub const SHADOW_FRAMES: u8 = 5;
pub const LISTEN_FRAMES: i64 = 3;
pub const COLD_START_BASE: i64 = 10;
pub const COLD_START_STEP: i64 = 5;
pub const STARTUP_FRAMES: u32 = 250;
pub const LOST_SYNC_FRAMES: u8 = 5;
pub const INTEGRATE_TIMEOUT: u16 = 25;

pub const SENSOR_THR_THETA: i32 = 5_236;
pub const SENSOR_THR_RATE: i32 = 13_963;
pub const SENSOR_INC: u8 = 2;
pub const SENSOR_DEC: u8 = 1;
pub const SENSOR_TRIP: u8 = 6;
pub const SENSOR_MAX: u8 = 12;
