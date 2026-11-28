use crate::codec::{self, Message, OutputMsg};
use crate::types::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Ballot {
    frame: Frame,
    cmd: i32,
    members: Members,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Applied {
    pub frame: Frame,
    pub cmd: i32,
    pub members: Members,
    pub degraded: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoterEvent {
    Applied(Applied),
    Failsafe,
}

#[derive(Clone, Debug)]
pub struct Voter {
    n: u8,
    timing: Timing,
    members: Members,
    last_applied: Option<Frame>,
    ballots: [Option<Ballot>; MAX_N],
    last_heard: [Option<u64>; MAX_N],
    epoch: Option<u64>,
    window_ends: Option<u64>,
    last_apply_at: Option<u64>,
    cmd: i32,
    failsafe: bool,
}

impl Voter {
    pub fn new(n: u8, timing: Timing, members: Members) -> Voter {
        Voter {
            n,
            timing,
            members,
            last_applied: None,
            ballots: [None; MAX_N],
            last_heard: [None; MAX_N],
            epoch: None,
            window_ends: None,
            last_apply_at: None,
            cmd: 0,
            failsafe: false,
        }
    }

    pub fn members(&self) -> Members {
        self.members
    }
    pub fn command(&self) -> i32 {
        self.cmd
    }
    pub fn failsafe(&self) -> bool {
        self.failsafe
    }
    pub fn last_applied(&self) -> Option<Frame> {
        self.last_applied
    }

    pub fn next_deadline(&self) -> Option<u64> {
        let watchdog = match (self.failsafe, self.last_apply_at) {
            (false, Some(t)) => Some(t + self.starvation()),
            _ => None,
        };
        match (self.window_ends, watchdog) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    fn starvation(&self) -> u64 {
        (self.timing.frame + self.timing.frame / 2) as u64
    }

    pub fn on_message(&mut self, now: u64, link: ReplicaId, bytes: &[u8]) -> Option<VoterEvent> {
        self.epoch.get_or_insert(now);
        if link >= self.n {
            return None;
        }
        let (frame, out) = match codec::decode(bytes) {
            Ok((h, Message::Output(o))) if h.src == link => (h.frame, o),
            _ => return None,
        };
        let OutputMsg { mode: Mode::Active, cmd, members, .. } = out else { return None };
        let l = link as usize;
        self.last_heard[l] = Some(now);
        let formed = !self.members.is_empty();
        if (formed && !self.members.contains(link))
            || !members.contains(link)
            || self.last_applied.is_some_and(|f| frame <= f)
            || self.ballots[l].is_some_and(|b| b.frame >= frame)
        {
            return None;
        }
        let ballot = Ballot { frame, cmd, members };
        self.ballots[l] = Some(ballot);
        let electorate = if formed { self.members } else { members };
        #[cfg(not(feature = "mut_voter_first_come"))]
        let carried = 2 * self.supporters(ballot, electorate, formed) > electorate.count();
        #[cfg(feature = "mut_voter_first_come")]
        let carried = electorate.contains(link);
        if carried {
            return Some(self.apply(now, ballot, electorate, false));
        }
        self.window_ends.get_or_insert(now + (self.timing.r3 - self.timing.r2) as u64);
        None
    }

    pub fn poll(&mut self, now: u64) -> Option<VoterEvent> {
        self.epoch.get_or_insert(now);
        if self.window_ends.is_some_and(|t| now >= t) {
            self.window_ends = None;
            let alive = self.alive(now);
            let winner = alive
                .iter()
                .filter_map(|p| self.ballots[p as usize])
                .find(|&b| 2 * self.supporters(b, alive, true) > alive.count());
            if let Some(ballot) = winner {
                return Some(self.apply(now, ballot, alive, true));
            }
        }
        let starved = self.last_apply_at.is_some_and(|t| now >= t + self.starvation());
        if starved && !self.failsafe {
            self.failsafe = true;
            return Some(VoterEvent::Failsafe);
        }
        None
    }

    fn supporters(&self, ballot: Ballot, electorate: Members, formed: bool) -> u32 {
        let agrees =
            |b: Ballot| b.frame == ballot.frame && b.cmd == ballot.cmd && (formed || b.members == ballot.members);
        electorate.iter().filter(|&p| self.ballots[p as usize].is_some_and(agrees)).count() as u32
    }

    fn alive(&self, now: u64) -> Members {
        let limit = if self.members.count() <= 2 { self.timing.frame / 2 } else { 7 * self.timing.frame / 2 } as u64;
        let mut alive = Members::EMPTY;
        for p in self.members.iter() {
            if self.last_heard[p as usize].or(self.epoch).is_some_and(|t| now < t + limit) {
                alive.insert(p);
            }
        }
        alive
    }

    fn apply(&mut self, now: u64, ballot: Ballot, electorate: Members, degraded: bool) -> VoterEvent {
        let backs = |b: Ballot, view: Members| b.frame == ballot.frame && b.cmd == ballot.cmd && b.members == view;
        let view = electorate.iter().filter_map(|p| self.ballots[p as usize]).map(|b| b.members).find(|&view| {
            let votes = electorate.iter().filter(|&p| self.ballots[p as usize].is_some_and(|b| backs(b, view))).count();
            2 * votes as u32 > electorate.count()
        });
        if let Some(view) = view {
            self.members = view;
        }
        self.cmd = ballot.cmd;
        self.last_applied = Some(ballot.frame);
        self.last_apply_at = Some(now);
        self.failsafe = false;
        self.window_ends = None;
        for slot in self.ballots.iter_mut() {
            if slot.is_some_and(|b| b.frame <= ballot.frame) {
                *slot = None;
            }
        }
        VoterEvent::Applied(Applied { frame: ballot.frame, cmd: ballot.cmd, members: self.members, degraded })
    }
}
