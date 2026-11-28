use crate::codec::{self, Datagram, InputMsg, Message, OutputMsg, RelayMsg, StateMsg, SNAPSHOT_LEN};
use crate::state::{Agreed, Computed, Replicated};
use crate::types::*;
use crate::vote::{ft_midpoint, strict_majority};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dest {
    Peers,
    PeersAndPlant,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Majority,
    Minority,
    NoMajority,
    Unverified,
    Installed,
    Waiting,
    Demoted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ComputeReport {
    pub frame: Frame,
    pub mode: Mode,
    pub members: Members,
    pub agreed: Agreed,
    pub computed: Computed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameReport {
    pub frame: Frame,
    pub mode: Mode,
    pub members: Members,
    pub verdict: Verdict,
    pub correction: i64,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Outbox {
    msgs: [Option<(Dest, Datagram)>; 2],
    pub computed: Option<ComputeReport>,
    pub frame_end: Option<FrameReport>,
}

impl Outbox {
    pub fn datagrams(&self) -> impl Iterator<Item = (Dest, &Datagram)> {
        self.msgs.iter().flatten().map(|(d, m)| (*d, m))
    }

    fn push(&mut self, dest: Dest, datagram: Datagram) {
        if let Some(slot) = self.msgs.iter_mut().find(|s| s.is_none()) {
            *slot = Some((dest, datagram));
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Status {
    pub mode: Mode,
    pub frame: Frame,
    pub members: Members,
    pub sensor_failed: Members,
    pub fault_cnt: [u8; MAX_N],
    pub need_state: bool,
    pub clock_adj: i64,
    pub rejected: u32,
    pub overruns: u32,
    pub scrubs: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Tx,
    R1,
    R2,
    R3,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Need {
    None,
    Majority,
    TieBreak,
}

#[derive(Clone, Copy, Debug)]
struct FrameRx {
    input: [Option<(InputMsg, i64)>; MAX_N],
    relay: [Option<RelayMsg>; MAX_N],
    output: [Option<OutputMsg>; MAX_N],
    state: [Option<StateMsg>; MAX_N],
    foreign: [Option<Members>; MAX_N],
    heard: Members,
    equivocated: Members,
    count: [u8; MAX_N],
}

impl FrameRx {
    const EMPTY: FrameRx = FrameRx {
        input: [None; MAX_N],
        relay: [None; MAX_N],
        output: [None; MAX_N],
        state: [None; MAX_N],
        foreign: [None; MAX_N],
        heard: Members::EMPTY,
        equivocated: Members::EMPTY,
        count: [0; MAX_N],
    };
}

#[derive(Clone, Copy, Debug, Default)]
struct Listen {
    since: Option<u64>,
    first_heard: Option<u64>,
    estimate: [Option<i64>; MAX_N],
}

#[derive(Clone, Debug)]
pub struct Replica {
    cfg: Config,
    mode: Mode,
    adj: i64,
    frame: Frame,
    phase: Phase,
    rep: Replicated,
    rx: FrameRx,
    own_sample: Sample,
    computed: Option<Computed>,
    sent_bits: Option<(Members, Members)>,
    fault_cnt: [u8; MAX_N],
    silent_cnt: [u8; MAX_N],
    shadow_ok: [u8; MAX_N],
    need: Need,
    requested: bool,
    listen: Listen,
    unsynced: u8,
    waited: u16,
    active_frames: u32,
    rejected: u32,
    overruns: u32,
    scrubs: u32,
}

impl Replica {
    pub fn new(cfg: Config) -> Replica {
        Replica {
            cfg,
            mode: Mode::Listen,
            adj: 0,
            frame: 0,
            phase: Phase::Tx,
            rep: Replicated::new(Members::EMPTY),
            rx: FrameRx::EMPTY,
            own_sample: Sample::default(),
            computed: None,
            sent_bits: None,
            fault_cnt: [0; MAX_N],
            silent_cnt: [0; MAX_N],
            shadow_ok: [0; MAX_N],
            need: Need::None,
            requested: false,
            listen: Listen::default(),
            unsynced: 0,
            waited: 0,
            active_frames: 0,
            rejected: 0,
            overruns: 0,
            scrubs: 0,
        }
    }

    pub fn new_active(cfg: Config) -> Replica {
        Replica { mode: Mode::Active, rep: Replicated::new(cfg.all()), ..Replica::new(cfg) }
    }

    pub fn status(&self) -> Status {
        Status {
            mode: self.mode,
            frame: self.frame,
            members: self.rep.members,
            sensor_failed: self.rep.sensor_failed,
            fault_cnt: self.fault_cnt,
            need_state: self.need != Need::None,
            clock_adj: self.adj,
            rejected: self.rejected,
            overruns: self.overruns,
            scrubs: self.scrubs,
        }
    }

    pub fn replicated(&self) -> &Replicated {
        &self.rep
    }

    pub fn logical(&self, hw: u64) -> i64 {
        hw as i64 + self.adj
    }

    #[cfg(feature = "fault-injection")]
    pub fn flip_state_bit(&mut self, bit: u32) {
        let mut raw = self.rep.snapshot();
        let bit = bit as usize % (8 * SNAPSHOT_LEN);
        raw[bit / 8] ^= 1 << (bit % 8);
        self.rep = Replicated::from_snapshot(&raw);
    }

    pub fn on_message(&mut self, now: u64, link: ReplicaId, bytes: &[u8]) {
        if link >= self.cfg.n || link == self.cfg.id {
            return;
        }
        let l = link as usize;
        self.rx.count[l] = self.rx.count[l].saturating_add(1);
        let (header, msg) = match codec::decode(bytes) {
            Ok((h, m)) if h.src == link => (h, m),
            _ => {
                self.rejected = self.rejected.saturating_add(1);
                return;
            }
        };
        let t = self.cfg.timing;
        if self.mode == Mode::Listen {
            if let Message::Input(InputMsg { mode: Mode::Active, .. }) = msg {
                let sent_at = header.frame as i64 * t.frame + t.tx + t.link_delay;
                let estimate = sent_at - now as i64;
                self.listen.estimate[l] = Some(self.listen.estimate[l].map_or(estimate, |e| e.max(estimate)));
                self.listen.first_heard.get_or_insert(now);
            }
            return;
        }
        if let Message::Output(OutputMsg { mode: Mode::Active, members, .. }) = msg {
            self.rx.foreign[l] = Some(members);
        }
        let at = self.logical(now);
        let start = self.frame as i64 * t.frame;
        let deadline = match msg {
            Message::Input(_) => t.r1,
            Message::Relay(_) => t.r2,
            Message::Output(_) | Message::State(_) => t.r3,
        };
        if header.frame != self.frame || at >= start + deadline {
            self.rejected = self.rejected.saturating_add(1);
            return;
        }
        self.rx.heard.insert(link);
        let duplicate_differs = match msg {
            Message::Input(m) => match self.rx.input[l] {
                Some((first, _)) => first != m,
                None => {
                    self.rx.input[l] = Some((m, at));
                    false
                }
            },
            Message::Relay(m) => differs(&mut self.rx.relay[l], m),
            Message::Output(m) => differs(&mut self.rx.output[l], m),
            Message::State(m) => differs(&mut self.rx.state[l], m),
        };
        if duplicate_differs {
            self.rx.equivocated.insert(link);
        }
    }

    pub fn poll(&mut self, now: u64, mut sensor: impl FnMut() -> Sample, out: &mut Outbox) -> u64 {
        loop {
            if self.mode == Mode::Listen {
                if let Some(wake) = self.poll_listen(now) {
                    return wake;
                }
                continue;
            }
            let t = self.cfg.timing;
            let due = self.frame as i64 * t.frame
                + match self.phase {
                    Phase::Tx => t.tx,
                    Phase::R1 => t.r1,
                    Phase::R2 => t.r2,
                    Phase::R3 => t.r3,
                };
            let at = self.logical(now);
            if at < due {
                return (due - self.adj).max(0) as u64;
            }
            if at - due > t.slack {
                self.overrun(at);
                continue;
            }
            match self.phase {
                Phase::Tx => self.phase_tx(sensor(), out),
                Phase::R1 => self.phase_r1(out),
                Phase::R2 => self.phase_r2(out),
                Phase::R3 => self.phase_r3(out),
            }
        }
    }

    fn overrun(&mut self, at: i64) {
        self.overruns = self.overruns.saturating_add(1);
        match self.mode {
            Mode::Active if self.need == Need::None => self.need = Need::Majority,
            Mode::Shadow => self.mode = Mode::Integrating,
            _ => {}
        }
        let next = at.div_euclid(self.cfg.timing.frame) + 1;
        self.start_frame(next.clamp(0, Frame::MAX as i64) as Frame);
    }

    fn start_frame(&mut self, frame: Frame) {
        self.frame = frame;
        self.phase = Phase::Tx;
        self.rx = FrameRx::EMPTY;
        self.computed = None;
        self.sent_bits = None;
        self.requested = false;
    }

    fn enter_listen(&mut self) {
        self.mode = Mode::Listen;
        self.listen = Listen::default();
        self.unsynced = 0;
        self.need = Need::None;
        self.fault_cnt = [0; MAX_N];
        self.shadow_ok = [0; MAX_N];
    }

    fn poll_listen(&mut self, now: u64) -> Option<u64> {
        let t = self.cfg.timing;
        let since = *self.listen.since.get_or_insert(now);
        if let Some(first) = self.listen.first_heard {
            let ready = first + (LISTEN_FRAMES * t.frame) as u64;
            if now < ready {
                return Some(ready);
            }
            let mut readings = [0i64; MAX_N];
            let mut n = 0;
            for e in self.listen.estimate.iter().flatten() {
                readings[n] = *e;
                n += 1;
            }
            self.adj = ft_midpoint(&readings[..n]);
            self.mode = Mode::Integrating;
            self.waited = 0;
            let next = self.logical(now).div_euclid(t.frame) + 1;
            self.start_frame(next.clamp(0, Frame::MAX as i64) as Frame);
            return None;
        }
        let cold = since + ((COLD_START_BASE + COLD_START_STEP * self.cfg.id as i64) * t.frame) as u64;
        if now < cold {
            return Some(cold.min(now + t.frame as u64));
        }
        self.adj = -(now as i64);
        self.mode = Mode::Active;
        self.rep = Replicated::new(Members::only(self.cfg.id));
        self.active_frames = 0;
        self.start_frame(0);
        None
    }

    fn phase_tx(&mut self, sample: Sample, out: &mut Outbox) {
        let me = self.cfg.id;
        self.own_sample = sample;
        if self.mode == Mode::Active {
            self.active_frames = self.active_frames.saturating_add(1);
            if self.rep.members == Members::only(me) {
                self.need = Need::None;
            }
        }
        self.requested = match self.mode {
            Mode::Integrating => true,
            Mode::Active => self.need != Need::None,
            _ => false,
        };
        let msg = InputMsg { sample, mode: self.mode, need_state: self.requested };
        out.push(Dest::Peers, codec::encode(me, self.frame, &Message::Input(msg)));
        self.phase = if self.cfg.relay_round() { Phase::R1 } else { Phase::R2 };
    }

    fn phase_r1(&mut self, out: &mut Outbox) {
        if self.mode == Mode::Active {
            let mut vals = [None; MAX_N];
            for id in 0..self.cfg.n {
                vals[id as usize] = if id == self.cfg.id { Some(self.own_sample) } else { self.usable_input(id) };
            }
            let msg = Message::Relay(RelayMsg { vals });
            out.push(Dest::Peers, codec::encode(self.cfg.id, self.frame, &msg));
        }
        self.phase = Phase::R2;
    }

    fn phase_r2(&mut self, out: &mut Outbox) {
        let me = self.cfg.id;
        let is_member = self.mode == Mode::Active && self.rep.members.contains(me);
        if self.mode == Mode::Active && !is_member && self.need == Need::None {
            self.need = Need::Majority;
        }
        if (is_member && !self.requested) || (self.mode == Mode::Shadow && self.unsynced == 0) {
            let agreed = self.agree();
            let computed = self.rep.step(self.frame, &agreed);
            self.computed = Some(computed);
            let (accuse, admit) = if is_member { self.ballots() } else { (Members::EMPTY, Members::EMPTY) };
            self.sent_bits = Some((accuse, admit));
            let msg = OutputMsg {
                mode: self.mode,
                cmd: computed.cmd,
                hash: computed.hash,
                members: self.rep.members,
                accuse,
                admit,
            };
            out.push(Dest::PeersAndPlant, codec::encode(me, self.frame, &Message::Output(msg)));
            out.computed =
                Some(ComputeReport { frame: self.frame, mode: self.mode, members: self.rep.members, agreed, computed });
            if is_member && self.rx.input.iter().flatten().any(|(m, _)| m.need_state) {
                let msg = Message::State(StateMsg { snapshot: self.rep.snapshot() });
                out.push(Dest::Peers, codec::encode(me, self.frame, &msg));
            }
        }
        self.phase = Phase::R3;
    }

    fn phase_r3(&mut self, out: &mut Outbox) {
        for id in 0..self.cfg.n as usize {
            self.silent_cnt[id] =
                if self.rx.heard.contains(id as u8) { 0 } else { self.silent_cnt[id].saturating_add(1) };
        }
        let correction = self.clock_correction();
        let mut verdict = match self.mode {
            Mode::Active => self.r3_active(),
            Mode::Shadow => self.r3_shadow(),
            _ => self.r3_integrating(),
        };
        self.adj += correction;
        if self.unsynced >= LOST_SYNC_FRAMES && self.mode != Mode::Listen {
            self.enter_listen();
            verdict = Verdict::Demoted;
        }
        out.frame_end =
            Some(FrameReport { frame: self.frame, mode: self.mode, members: self.rep.members, verdict, correction });
        if self.mode != Mode::Listen {
            self.start_frame(self.frame.saturating_add(1));
        }
    }

    fn r3_active(&mut self) -> Verdict {
        let me = self.cfg.id;
        let mut verdict = Verdict::Waiting;
        if self.requested {
            if self.install() {
                self.need = Need::None;
                verdict = Verdict::Installed;
            } else if self.rx.state.iter().all(|s| s.is_none()) {
                self.need = Need::None;
                verdict = Verdict::Unverified;
            } else {
                self.need = Need::TieBreak;
            }
        }
        let members = self.rep.members;
        let majority = self.majority_tuple(members);
        if !self.requested {
            let mine = self.computed.map(tuple);
            verdict = match (mine, majority) {
                (Some(t), Some(m)) if t == m => Verdict::Majority,
                (_, Some(_)) => {
                    self.need = Need::Majority;
                    Verdict::Minority
                }
                (Some(t), None) => {
                    if members.iter().all(|p| self.tuple_of(p).is_none_or(|o| o == t)) {
                        Verdict::Unverified
                    } else {
                        let reference = members.iter().find_map(|p| self.tuple_of(p));
                        if reference != Some(t) {
                            self.need = Need::TieBreak;
                        }
                        Verdict::NoMajority
                    }
                }
                (None, None) => Verdict::Unverified,
            };
            if self.quorum_view().is_some_and(|v| v.contains(me) && v != members) {
                self.need = Need::Majority;
                verdict = Verdict::Minority;
            }
        }

        for p in 0..self.cfg.n {
            let i = p as usize;
            if p == me || !members.contains(p) {
                self.fault_cnt[i] = 0;
                continue;
            }
            let output_ok = match (self.tuple_of(p), majority) {
                (Some(t), Some(m)) => t == m,
                (Some(_), None) => true,
                (None, _) => false,
            };
            let healthy = self.usable_input(p).is_some()
                && self.in_window(p)
                && (!self.cfg.relay_round() || self.rx.relay[i].is_some())
                && output_ok
                && !self.rx.equivocated.contains(p)
                && self.rx.count[i] <= BABBLE_LIMIT;
            self.fault_cnt[i] = if healthy {
                self.fault_cnt[i].saturating_sub(FAULT_DEC)
            } else {
                self.fault_cnt[i].saturating_add(FAULT_INC).min(FAULT_MAX)
            };
        }

        for j in 0..self.cfg.n {
            let i = j as usize;
            let matches = !members.contains(j)
                && self.in_window(j)
                && self.rx.output[i].is_some_and(|o| {
                    o.mode == Mode::Shadow
                        && (cfg!(feature = "mut_admit_without_shadow") || majority == Some((o.cmd, o.hash)))
                });
            self.shadow_ok[i] = if matches { self.shadow_ok[i].saturating_add(1) } else { 0 };
        }

        let next = self.transition(members);
        self.rep.members = next;
        if (members.contains(me) && !next.contains(me)) || self.superseded() {
            self.enter_listen();
            return Verdict::Demoted;
        }
        verdict
    }

    fn r3_shadow(&mut self) -> Verdict {
        let members = self.rep.members;
        let matches = match (self.computed.map(tuple), self.majority_tuple(members)) {
            (Some(t), Some(m)) => t == m,
            (Some(_), None) => true,
            (None, _) => false,
        };
        self.rep.members = self.transition(members);
        if !matches {
            self.mode = Mode::Integrating;
            self.waited = 0;
            Verdict::Minority
        } else {
            if self.rep.members.contains(self.cfg.id) {
                self.mode = Mode::Active;
            }
            Verdict::Majority
        }
    }

    fn r3_integrating(&mut self) -> Verdict {
        if self.install() {
            let members = self.rep.members;
            self.rep.members = self.transition(members);
            self.mode = if self.rep.members.contains(self.cfg.id) { Mode::Active } else { Mode::Shadow };
            self.need = Need::None;
            return Verdict::Installed;
        }
        self.waited += 1;
        if self.waited > INTEGRATE_TIMEOUT {
            self.enter_listen();
            return Verdict::Demoted;
        }
        Verdict::Waiting
    }

    fn usable_input(&self, id: ReplicaId) -> Option<Sample> {
        self.rx.input[id as usize].and_then(|(m, _)| (m.mode == Mode::Active).then_some(m.sample))
    }

    fn agree(&self) -> Agreed {
        let me = self.cfg.id;
        let members = self.rep.members;
        let is_member = members.contains(me);
        let mut agreed = [None; MAX_N];
        for s in members.iter() {
            let direct = if s == me { Some(self.own_sample) } else { self.usable_input(s) };
            agreed[s as usize] = if !self.cfg.relay_round() || cfg!(feature = "mut_no_relay_majority") {
                direct
            } else {
                let mut votes = [None; MAX_N];
                let mut n = 0;
                if is_member && s != me {
                    votes[n] = direct;
                    n += 1;
                }
                for p in members.iter().filter(|&p| p != s && p != me) {
                    if let Some(relay) = self.rx.relay[p as usize] {
                        votes[n] = relay.vals[s as usize];
                        n += 1;
                    }
                }
                match votes[..n] {
                    [] => direct,
                    [only] => only,
                    [a, b] => {
                        if a == b {
                            a
                        } else {
                            a.xor(b)
                        }
                    }
                    _ => strict_majority(&votes[..n]).flatten(),
                }
            };
        }
        agreed
    }

    fn in_window(&self, id: ReplicaId) -> bool {
        let t = self.cfg.timing;
        let expected = self.frame as i64 * t.frame + t.tx + t.link_delay;
        self.rx.input[id as usize].is_some_and(|(_, at)| (expected - at).abs() <= t.sync_window)
    }

    fn tuple_of(&self, id: ReplicaId) -> Option<(i32, u64)> {
        if id == self.cfg.id {
            return if self.mode == Mode::Active { self.computed.map(tuple) } else { None };
        }
        self.active_output(id).map(|o| (o.cmd, o.hash))
    }

    fn active_output(&self, id: ReplicaId) -> Option<OutputMsg> {
        self.rx.output[id as usize].filter(|o| o.mode == Mode::Active)
    }

    fn majority_tuple(&self, members: Members) -> Option<(i32, u64)> {
        members
            .iter()
            .filter_map(|p| self.tuple_of(p))
            .find(|&t| 2 * members.iter().filter(|&p| self.tuple_of(p) == Some(t)).count() > members.count() as usize)
    }

    fn ballots(&self) -> (Members, Members) {
        let (mut accuse, mut admit) = (Members::EMPTY, Members::EMPTY);
        for p in (0..self.cfg.n).filter(|&p| p != self.cfg.id) {
            if self.rep.members.contains(p) {
                if self.fault_cnt[p as usize] >= FAULT_TRIP {
                    accuse.insert(p);
                }
            } else if self.shadow_ok[p as usize] >= SHADOW_FRAMES {
                admit.insert(p);
            }
        }
        (accuse, admit)
    }

    fn transition(&self, members: Members) -> Members {
        let me = self.cfg.id;
        let silent = self.silent();
        let ballot = |p: ReplicaId| -> Option<(Members, Members)> {
            if p == me {
                self.sent_bits
            } else {
                self.active_output(p).map(|o| (o.accuse, o.admit))
            }
        };
        let mut next = members;
        for j in 0..self.cfg.n {
            if members.contains(j) {
                let voters = members.without(Members::only(j)).without(silent);
                let yes = voters.iter().filter(|&p| ballot(p).is_some_and(|b| b.0.contains(j))).count();
                #[cfg(not(feature = "mut_single_accuser_excludes"))]
                let carried = 2 * yes > voters.count() as usize;
                #[cfg(feature = "mut_single_accuser_excludes")]
                let carried = yes >= 1;
                let mutual = j == me
                    && voters.count() == 1
                    && self.sent_bits.is_some_and(|(accuse, _)| !accuse.and(voters).is_empty());
                if carried && !mutual {
                    next.remove(j);
                }
            } else {
                let voters = members.without(silent);
                let yes = voters.iter().filter(|&p| ballot(p).is_some_and(|b| b.1.contains(j))).count();
                if 2 * yes > voters.count() as usize {
                    next.insert(j);
                }
            }
        }
        next
    }

    fn silent(&self) -> Members {
        let mut silent = Members::EMPTY;
        for p in (0..self.cfg.n).filter(|&p| p != self.cfg.id) {
            if self.silent_cnt[p as usize] >= SILENT_FRAMES {
                silent.insert(p);
            }
        }
        silent
    }

    fn superseded(&self) -> bool {
        let me = self.cfg.id;
        let others = self.rep.members.without(Members::only(me));
        self.rx.foreign.iter().flatten().any(|&view| {
            if view.contains(me) {
                return false;
            }
            let mut supporters = Members::EMPTY;
            for p in view.iter() {
                if self.rx.foreign[p as usize] == Some(view) {
                    supporters.insert(p);
                }
            }
            if 2 * supporters.count() <= view.count() {
                return false;
            }
            if others.is_empty() {
                supporters.count() >= 2
                    || (self.active_frames < STARTUP_FRAMES && supporters.lowest().is_some_and(|p| p < me))
            } else {
                2 * supporters.and(others).count() > others.count()
            }
        })
    }

    fn quorum_view(&self) -> Option<Members> {
        let me = self.cfg.id;
        let mut best: Option<(Members, usize)> = None;
        let mut tie = false;
        for p in (0..self.cfg.n).filter(|&p| p != me) {
            let Some(view) = self.active_output(p).map(|o| o.members) else { continue };
            let mut supporters =
                view.iter().filter(|&q| q != me && self.active_output(q).is_some_and(|o| o.members == view)).count();
            if self.mode == Mode::Active && view.contains(me) && self.rep.members == view {
                supporters += 1;
            }
            if 2 * supporters <= view.count() as usize {
                continue;
            }
            match best {
                Some((b, n)) if n > supporters || b == view => {}
                Some((_, n)) if n == supporters => tie = true,
                _ => {
                    best = Some((view, supporters));
                    tie = false;
                }
            }
        }
        if tie {
            None
        } else {
            best.map(|(v, _)| v)
        }
    }

    fn install(&mut self) -> bool {
        let me = self.cfg.id;
        let corroborated = || {
            let mine = self.rep.members;
            let confirms = |p: ReplicaId| p != me && self.active_output(p).is_some_and(|o| o.members == mine);
            (self.mode == Mode::Active && mine.contains(me) && mine.iter().any(confirms)).then_some(mine)
        };
        let Some(view) = self.quorum_view().or_else(corroborated) else { return false };
        let others = view.without(Members::only(me)).without(self.silent());
        let from = |p: ReplicaId| self.rx.state[p as usize].map(|s| s.snapshot);
        #[cfg(not(feature = "mut_state_from_single_peer"))]
        let agreed = others
            .iter()
            .filter_map(from)
            .find(|s| 2 * others.iter().filter(|&p| from(p) == Some(*s)).count() > others.count() as usize);
        #[cfg(feature = "mut_state_from_single_peer")]
        let agreed = (0..self.cfg.n).filter(|&p| p != me).find_map(from);
        let chosen: Option<[u8; SNAPSHOT_LEN]> =
            agreed.or_else(|| (self.need == Need::TieBreak).then(|| others.iter().find_map(from)).flatten());
        match chosen {
            Some(snapshot) => {
                self.rep = Replicated::from_snapshot(&snapshot);
                self.scrubs = self.scrubs.saturating_add(1);
                true
            }
            None => false,
        }
    }

    fn clock_correction(&mut self) -> i64 {
        let t = self.cfg.timing;
        let expected = self.frame as i64 * t.frame + t.tx + t.link_delay;
        let is_member = self.mode == Mode::Active && self.rep.members.contains(self.cfg.id);
        let mut readings = [0i64; MAX_N];
        let mut n = usize::from(is_member);
        let (mut heard, mut usable) = (false, false);
        for p in (0..self.cfg.n).filter(|&p| p != self.cfg.id) {
            if is_member && !self.rep.members.contains(p) {
                continue;
            }
            if let Some((InputMsg { mode: Mode::Active, .. }, at)) = self.rx.input[p as usize] {
                heard = true;
                if (expected - at).abs() <= t.sync_window {
                    usable = true;
                    readings[n] = expected - at;
                    n += 1;
                }
            }
        }
        if usable {
            self.unsynced = 0;
        } else if heard {
            self.unsynced = self.unsynced.saturating_add(1);
        }
        let raw = ft_midpoint(&readings[..n]);
        if is_member {
            raw.clamp(-t.max_step, t.max_step)
        } else {
            raw
        }
    }
}

fn tuple(c: Computed) -> (i32, u64) {
    (c.cmd, c.hash)
}

fn differs<T: Copy + PartialEq>(slot: &mut Option<T>, value: T) -> bool {
    match slot {
        Some(first) => *first != value,
        None => {
            *slot = Some(value);
            false
        }
    }
}
