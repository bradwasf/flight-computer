#![no_std]
#![forbid(unsafe_code)]

pub mod codec;
pub mod control;
pub mod crc;
pub mod gains;
pub mod replica;
pub mod state;
pub mod types;
pub mod vote;
pub mod voter;

pub use replica::{ComputeReport, Dest, FrameReport, Outbox, Replica, Status, Verdict};
pub use state::{Agreed, Computed, Replicated};
pub use types::{Config, Frame, Members, Mode, ReplicaId, Sample, Timing, MAX_N};
pub use voter::{Applied, Voter, VoterEvent};
