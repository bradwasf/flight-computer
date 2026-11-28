use crate::check::{Checker, Stats, Strictness, View, Violation};
use crate::faults::{Fault, Kind, FRAME_NS, MS};
use crate::plant::{Plant, Wind, DEG};
use crate::rng::Rng;
use crate::single::measure;
use fcc_core::codec::{self, Message, MAX_LEN};
use fcc_core::control::reference_urad;
use fcc_core::{Config, Dest, Frame, Members, Mode, Outbox, Replica, Sample, Timing, Voter, VoterEvent, MAX_N};
use std::cmp::Ordering;
use std::collections::BinaryHeap;

pub const DELAY_MIN: u64 = 50_000;
pub const DELAY_MAX: u64 = 250_000;
pub const WAKE_JITTER: u64 = 20_000;
pub const DRIFT_PPB: i64 = 100_000;
pub const INITIAL_OFFSET: u64 = 100_000;

pub const READING_ERROR: i64 = ((DELAY_MAX - DELAY_MIN) / 2 + WAKE_JITTER) as i64;
pub const SKEW_BOUND: i64 = 4 * READING_ERROR + 4 * DRIFT_PPB * FRAME_NS as i64 / 1_000_000_000;

const PLANT: usize = MAX_N;

#[derive(Clone, Debug)]
pub struct Params {
    pub n: u8,
    pub frames: u32,
    pub seed: u64,
    pub strictness: Strictness,
    pub cold_start: bool,
    pub record: bool,
    pub log: Option<(Frame, Frame)>,
}

impl Params {
    pub fn new(n: u8, seed: u64, strictness: Strictness) -> Params {
        Params { n, frames: 1000, seed, strictness, cold_start: false, record: false, log: None }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Row {
    pub t: f64,
    pub theta: f64,
    pub reference: f64,
    pub delta: f64,
    pub cmd: f64,
    pub voter_members: u8,
    pub failsafe: bool,
    pub modes: [Option<Mode>; MAX_N],
}

#[derive(Clone, Debug)]
pub struct Outcome {
    pub violation: Option<Violation>,
    pub trace_hash: u64,
    pub stats: Stats,
    pub events: u64,
    pub survived: bool,
    pub final_modes: [Option<Mode>; MAX_N],
    pub converged: bool,
    pub voter_members: Members,
    pub trace: Vec<Row>,
}

#[derive(Clone, Copy, Debug)]
struct HwClock {
    base: i64,
    ppb: i64,
}

impl HwClock {
    fn hw(&self, t: u64) -> u64 {
        (self.base + t as i64 + (t as i128 * self.ppb as i128 / 1_000_000_000) as i64).max(0) as u64
    }

    fn real_at(&self, hw: u64) -> u64 {
        let target = hw as i64 - self.base;
        let mut t = (target as i128 * 1_000_000_000 / (1_000_000_000 + self.ppb as i128)).max(0) as u64;
        while self.hw(t) < hw {
            t += 1;
        }
        t
    }
}

#[derive(Clone, Copy)]
struct Packet {
    len: u8,
    buf: [u8; MAX_LEN],
}

impl Packet {
    fn new(bytes: &[u8]) -> Packet {
        let mut buf = [0u8; MAX_LEN];
        buf[..bytes.len()].copy_from_slice(bytes);
        Packet { len: bytes.len() as u8, buf }
    }
    fn bytes(&self) -> &[u8] {
        &self.buf[..self.len as usize]
    }
    fn encode(src: u8, frame: Frame, msg: &Message) -> Packet {
        Packet::new(codec::encode(src, frame, msg).bytes())
    }
    fn flip_bits(&mut self, rng: &mut Rng) {
        let mut flipped = [usize::MAX; 3];
        for k in 0..rng.range(1, 3) as usize {
            let bit = loop {
                let bit = rng.below(self.len as u64 * 8) as usize;
                if !flipped.contains(&bit) {
                    break bit;
                }
            };
            flipped[k] = bit;
            self.buf[bit / 8] ^= 1 << (bit % 8);
        }
    }
}

enum Ev {
    Wake { r: usize, gen: u32 },
    Deliver { dst: usize, link: u8, pkt: Packet, rx_done: bool },
    VoterPoll { gen: u32 },
    FaultStart(usize),
    FaultEnd(usize),
    Babble { r: usize, fault: usize },
    Tick,
}

struct Event {
    at: u64,
    seq: u64,
    ev: Ev,
}

impl PartialEq for Event {
    fn eq(&self, other: &Self) -> bool {
        (self.at, self.seq) == (other.at, other.seq)
    }
}
impl Eq for Event {}
impl PartialOrd for Event {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Event {
    fn cmp(&self, other: &Self) -> Ordering {
        (other.at, other.seq).cmp(&(self.at, self.seq))
    }
}

struct Env {
    clock: HwClock,
    gen: u32,
    jitter: Rng,
    sensor: Rng,
    bias: (f64, f64),
    last_sample: Option<(Frame, Sample)>,
    stuck_at: Option<Sample>,
    faults: Vec<(usize, Fault, Rng)>,
    hung_until: u64,
}

impl Env {
    fn active(&self, kind: Kind) -> Option<&Fault> {
        self.faults.iter().find(|(_, f, _)| f.kind == kind).map(|(_, f, _)| f)
    }
    fn roll(&mut self, kind: Kind) -> Option<(i64, &mut Rng)> {
        self.faults.iter_mut().find(|(_, f, _)| f.kind == kind).map(|(_, f, r)| (f.param, r))
    }
    fn hit(&mut self, kind: Kind) -> bool {
        self.roll(kind).is_some_and(|(pct, rng)| rng.chance(pct as f64 / 100.0))
    }
}

struct Sim<'a> {
    p: &'a Params,
    faults: &'a [Fault],
    cfg: [Config; MAX_N],
    now: u64,
    seq: u64,
    queue: BinaryHeap<Event>,
    replicas: [Option<Replica>; MAX_N],
    env: Vec<Env>,
    links: Vec<Rng>,
    plant: Plant,
    voter: Voter,
    voter_gen: u32,
    voter_armed: Option<u64>,
    split: Option<u8>,
    chk: Checker,
    hash: u64,
    events: u64,
    max_error: f64,
    trace: Vec<Row>,
}

pub fn run(p: &Params, faults: &[Fault]) -> Outcome {
    let mut sim = Sim::new(p, faults);
    let end = p.frames as u64 * FRAME_NS;
    while let Some(event) = sim.queue.pop() {
        if event.at > end || sim.chk.violation.is_some() {
            break;
        }
        sim.now = event.at;
        sim.events += 1;
        sim.dispatch(event.ev);
    }
    sim.chk.finish(p.frames);
    Outcome {
        violation: sim.chk.violation.clone(),
        trace_hash: sim.hash,
        stats: sim.chk.stats,
        events: sim.events,
        survived: sim.max_error < 30.0 * DEG,
        final_modes: std::array::from_fn(|r| sim.replicas[r].as_ref().map(|x| x.status().mode)),
        converged: {
            let live = (0..MAX_N).filter(|&r| sim.replicas[r].is_some());
            live.clone().all(|r| sim.replicas[r].as_ref().is_some_and(|x| x.status().mode == Mode::Active))
                && sim.chk.converged(live)
        },
        voter_members: sim.voter.members(),
        trace: sim.trace,
    }
}

impl<'a> Sim<'a> {
    fn new(p: &'a Params, faults: &'a [Fault]) -> Sim<'a> {
        let n = p.n as usize;
        let cfg: [Config; MAX_N] = std::array::from_fn(|id| Config { n: p.n, id: id as u8, timing: Timing::SIM });
        let mut setup = Rng::stream(p.seed, 0x5E7);
        let env = (0..n)
            .map(|r| Env {
                clock: HwClock {
                    base: setup.range(0, INITIAL_OFFSET) as i64,
                    ppb: setup.range(0, 2 * DRIFT_PPB as u64) as i64 - DRIFT_PPB,
                },
                gen: 0,
                jitter: Rng::stream(p.seed, 0x100 + r as u64),
                sensor: Rng::stream(p.seed, 0x200 + r as u64),
                bias: (350.0 * (2.0 * setup.unit() - 1.0), 870.0 * (2.0 * setup.unit() - 1.0)),
                last_sample: None,
                stuck_at: None,
                faults: Vec::new(),
                hung_until: 0,
            })
            .collect();
        let wind = Wind::random(Rng::stream(p.seed, 0x400), p.frames as f64 * 0.02);
        let start = if p.cold_start { Members::EMPTY } else { Members::all(p.n) };
        let mut sim = Sim {
            p,
            faults,
            cfg,
            now: 0,
            seq: 0,
            queue: BinaryHeap::with_capacity(256),
            replicas: std::array::from_fn(|r| {
                (r < n).then(|| if p.cold_start { Replica::new(cfg[r]) } else { Replica::new_active(cfg[r]) })
            }),
            env,
            links: (0..(MAX_N + 1) * (MAX_N + 1)).map(|l| Rng::stream(p.seed, 0x300 + l as u64)).collect(),
            plant: Plant::new(wind),
            voter: Voter::new(p.n, Timing::SIM, start),
            voter_gen: 0,
            voter_armed: None,
            split: None,
            chk: Checker::new(p.n, p.strictness),
            hash: 0xcbf2_9ce4_8422_2325,
            events: 0,
            max_error: 0.0,
            trace: Vec::new(),
        };
        for r in 0..n {
            let at = if p.cold_start { setup.range(0, 200) * MS } else { 0 };
            sim.push(at, Ev::Wake { r, gen: 0 });
        }
        for (i, f) in faults.iter().enumerate() {
            if (f.node as usize) < n {
                sim.push(f.at, Ev::FaultStart(i));
            }
        }
        sim.push(FRAME_NS - MS, Ev::Tick);
        sim
    }

    fn push(&mut self, at: u64, ev: Ev) {
        self.seq += 1;
        self.queue.push(Event { at: at.max(self.now), seq: self.seq, ev });
    }

    fn logging(&self, frame: Frame) -> bool {
        self.p.log.is_some_and(|(a, b)| (a..=b).contains(&frame))
    }

    fn mix(&mut self, words: &[u64]) {
        for &w in words {
            self.hash = (self.hash ^ w).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }

    fn dispatch(&mut self, ev: Ev) {
        match ev {
            Ev::Wake { r, gen } => {
                if gen == self.env[r].gen {
                    self.wake(r);
                }
            }
            Ev::Deliver { dst, link, pkt, rx_done } => self.deliver(dst, link, pkt, rx_done),
            Ev::VoterPoll { gen } => {
                if gen == self.voter_gen {
                    self.voter_armed = None;
                    let event = self.voter.poll(self.now);
                    self.on_voter(event);
                }
            }
            Ev::FaultStart(i) => self.start_fault(i),
            Ev::FaultEnd(i) => self.end_fault(i),
            Ev::Babble { r, fault } => self.babble(r, fault),
            Ev::Tick => self.tick(),
        }
    }

    fn wake(&mut self, r: usize) {
        let now = self.now;
        let gen = self.env[r].gen;
        if now < self.env[r].hung_until {
            let until = self.env[r].hung_until;
            self.push(until, Ev::Wake { r, gen });
            return;
        }
        let Some(replica) = self.replicas[r].as_mut() else { return };
        let e = &mut self.env[r];
        let hw = e.clock.hw(now);
        let mut out = Outbox::default();
        let mut taken = None;
        let plant = &mut self.plant;
        let next_hw = replica.poll(
            hw,
            || {
                plant.advance(now);
                let s = sense(e, &plant.x, now);
                taken = Some(s);
                s
            },
            &mut out,
        );
        let e = &mut self.env[r];
        let status = replica.status();
        let state = *replica.replicated();
        if let Some(s) = taken {
            e.last_sample = self.chk.sensor_ok(r as u8).then_some((status.frame, s));
        }
        let mut late = e.jitter.range(0, WAKE_JITTER);
        if let Some((max_us, rng)) = e.roll(Kind::Slow) {
            late += rng.range(0, max_us as u64 * 1000);
        }
        let at = e.clock.real_at(next_hw).max(now + 1) + late;
        self.push(at, Ev::Wake { r, gen });
        self.mix(&[now, r as u64, next_hw]);

        if let Some(report) = out.computed {
            self.plant.advance(now);
            let view = View {
                samples: std::array::from_fn(|i| self.env.get(i).and_then(|e| e.last_sample)),
                clocks: std::array::from_fn(|i| {
                    self.replicas[i].as_ref().map(|x| x.logical(self.env[i].clock.hw(now)))
                }),
                theta: self.plant.x[0],
                skew_bound: SKEW_BOUND,
            };
            if self.logging(report.frame) {
                let c = report.computed;
                println!(
                    "{:>12} ns  r{r} f{} {:?} computed cmd {} hash {:016x} voted {:?} agreed {:?} members {:#06b}",
                    now, report.frame, report.mode, c.cmd, c.hash, c.voted, report.agreed, report.members.0
                );
            }
            self.chk.on_computed(r as u8, &report, &state, &view);
            self.mix(&[report.computed.hash, report.computed.cmd as u64]);
        }
        if let Some(report) = out.frame_end {
            if self.logging(report.frame) {
                println!(
                    "{:>12} ns  r{r} f{} end: {:?} {:?} members {:#06b} corr {} ns faults {:?} sensors_out {:#06b}",
                    now,
                    report.frame,
                    report.mode,
                    report.verdict,
                    report.members.0,
                    report.correction,
                    status.fault_cnt,
                    status.sensor_failed.0
                );
            }
            self.chk.on_frame_end(r as u8, &report);
            self.mix(&[report.members.0 as u64, report.mode as u64, report.correction as u64]);
        }
        for (dest, datagram) in out.datagrams() {
            self.broadcast(r, dest, Packet::new(datagram.bytes()));
        }
    }

    fn broadcast(&mut self, src: usize, dest: Dest, mut pkt: Packet) {
        let n = self.p.n as usize;
        let targets = (0..n).filter(move |&d| d != src).chain((dest == Dest::PeersAndPlant).then_some(PLANT));
        if self.env[src].faults.is_empty() {
            for dst in targets {
                self.transmit(src, dst, pkt, 0);
            }
            return;
        }
        let e = &mut self.env[src];
        if e.hit(Kind::TxLoss) {
            return;
        }
        let delay = e.active(Kind::TxDelay).map_or(0, |f| f.param as u64 * 1000);
        let copies = if e.hit(Kind::TxDup) { 2 } else { 1 };
        let garble = e.hit(Kind::TxCorrupt);
        if let Some(delta) = e.active(Kind::WrongOutput).map(|f| f.param) {
            if let Ok((h, Message::Output(mut o))) = codec::decode(pkt.bytes()) {
                o.cmd = o.cmd.wrapping_add(delta as i32);
                pkt = Packet::encode(h.src, h.frame, &Message::Output(o));
            }
        }
        for dst in targets {
            for _ in 0..copies {
                let e = &mut self.env[src];
                let (mut copy, mut extra) = (pkt, delay);
                if garble {
                    if let Some((_, rng)) = e.roll(Kind::TxCorrupt) {
                        copy.flip_bits(rng);
                    }
                }
                if e.hit(Kind::LinkLoss) {
                    continue;
                }
                if let Some((max_us, rng)) = e.roll(Kind::LinkDelay) {
                    extra += rng.range(0, max_us as u64 * 1000);
                }
                if e.hit(Kind::LinkCorrupt) {
                    if let Some((_, rng)) = e.roll(Kind::LinkCorrupt) {
                        copy.flip_bits(rng);
                    }
                }
                if e.active(Kind::Byzantine).is_some() {
                    self.byzantine(src, dst, copy, extra);
                } else {
                    self.transmit(src, dst, copy, extra);
                }
            }
        }
    }

    fn transmit(&mut self, src: usize, dst: usize, pkt: Packet, extra: u64) {
        let isolated = |s: &Sim, node: usize| node != PLANT && s.env[node].active(Kind::Partition).is_some();
        let side = |mask: u8, node: usize| node != PLANT && mask & (1 << node) != 0;
        if isolated(self, src) || isolated(self, dst) {
            return;
        }
        if let Some(mask) = self.split {
            if dst != PLANT && side(mask, src) != side(mask, dst) {
                return;
            }
        }
        let delay = self.links[src * (MAX_N + 1) + dst].range(DELAY_MIN, DELAY_MAX) + extra;
        self.push(self.now + delay, Ev::Deliver { dst, link: src as u8, pkt, rx_done: false });
    }

    fn deliver(&mut self, dst: usize, link: u8, mut pkt: Packet, rx_done: bool) {
        let now = self.now;
        if dst == PLANT {
            let event = self.voter.on_message(now, link, pkt.bytes());
            self.on_voter(event);
            return;
        }
        let e = &mut self.env[dst];
        if now < e.hung_until {
            return;
        }
        if !rx_done && !e.faults.is_empty() {
            if e.hit(Kind::RxLoss) {
                return;
            }
            if e.hit(Kind::RxCorrupt) {
                if let Some((_, rng)) = e.roll(Kind::RxCorrupt) {
                    pkt.flip_bits(rng);
                }
            }
            let mut requeue = [None, None];
            if e.hit(Kind::RxDup) {
                requeue[0] = e.roll(Kind::RxDup).map(|(_, rng)| rng.range(1_000, 500_000));
            }
            if let Some((max_us, rng)) = e.roll(Kind::RxDelay) {
                requeue[1] = Some(rng.range(0, max_us as u64 * 1000));
            } else if e.hit(Kind::RxReorder) {
                requeue[1] = e.roll(Kind::RxReorder).map(|(_, rng)| rng.range(0, 6 * MS));
            }
            for hold in requeue.into_iter().flatten() {
                self.push(now + hold, Ev::Deliver { dst, link, pkt, rx_done: true });
            }
            if requeue[1].is_some() {
                return;
            }
        }
        let hw = self.env[dst].clock.hw(now);
        if let Some(replica) = self.replicas[dst].as_mut() {
            replica.on_message(hw, link, pkt.bytes());
        }
    }

    fn on_voter(&mut self, event: Option<VoterEvent>) {
        if let Some(event) = event {
            if self.logging((self.now / FRAME_NS) as Frame) {
                println!("{:>12} ns  voter {event:?}", self.now);
            }
            if let VoterEvent::Applied(applied) = event {
                self.plant.advance(self.now);
                self.plant.cmd = applied.cmd as f64 * 1e-6;
                self.mix(&[self.now, applied.frame as u64, applied.cmd as u64, self.plant.x[0].to_bits()]);
            }
            self.chk.on_voter(event);
        }
        if let Some(deadline) = self.voter.next_deadline() {
            if self.voter_armed != Some(deadline) {
                self.voter_armed = Some(deadline);
                self.voter_gen += 1;
                self.push(deadline, Ev::VoterPoll { gen: self.voter_gen });
            }
        }
    }

    fn tick(&mut self) {
        self.plant.advance(self.now);
        let frame = (self.now / FRAME_NS) as Frame;
        let reference = reference_urad(frame) as f64 * 1e-6;
        self.max_error = self.max_error.max((self.plant.x[0] - reference).abs());
        if self.p.record {
            self.trace.push(Row {
                t: self.now as f64 * 1e-9,
                theta: self.plant.x[0],
                reference,
                delta: self.plant.x[3],
                cmd: self.plant.cmd,
                voter_members: self.voter.members().0,
                failsafe: self.voter.failsafe(),
                modes: std::array::from_fn(|r| self.replicas[r].as_ref().map(|x| x.status().mode)),
            });
        }
        self.push(self.now + FRAME_NS, Ev::Tick);
    }

    fn start_fault(&mut self, i: usize) {
        let f = self.faults[i];
        let r = f.node as usize;
        self.chk.fault_started(&f);
        self.mix(&[self.now, 0xFA, i as u64]);
        if self.logging((self.now / FRAME_NS) as Frame) {
            println!("{:>12} ns  FAULT START {f}", self.now);
        }
        let rng = Rng::stream(self.p.seed, (f.salt as u64) << 32 ^ f.at);
        match f.kind {
            Kind::Crash | Kind::Restart => {
                self.replicas[r] = None;
                self.env[r].gen += 1;
            }
            Kind::Hang => self.env[r].hung_until = f.at + f.dur,
            Kind::Seu => {
                if let Some(replica) = self.replicas[r].as_mut() {
                    replica.flip_state_bit(f.param as u32);
                }
                self.chk.fault_ended(&f);
                return;
            }
            Kind::Split => self.split = Some(f.param as u8),
            Kind::Babble => self.push(self.now, Ev::Babble { r, fault: i }),
            _ => {}
        }
        self.env[r].faults.push((i, f, rng));
        if let Some(end) = f.end() {
            self.push(end, Ev::FaultEnd(i));
        }
    }

    fn end_fault(&mut self, i: usize) {
        let f = self.faults[i];
        let r = f.node as usize;
        self.chk.fault_ended(&f);
        self.mix(&[self.now, 0xFE, i as u64]);
        if self.logging((self.now / FRAME_NS) as Frame) {
            println!("{:>12} ns  FAULT END   {f}", self.now);
        }
        let e = &mut self.env[r];
        e.faults.retain(|(idx, _, _)| *idx != i);
        match f.kind {
            Kind::Restart => {
                let mut rng = Rng::stream(self.p.seed, (f.salt as u64) << 32 ^ f.at ^ 1);
                let elapsed = e.clock.hw(self.now) as i64 - e.clock.base;
                e.clock.base = rng.range(0, MS) as i64 - elapsed;
                e.gen += 1;
                let gen = e.gen;
                self.replicas[r] = Some(Replica::new(self.cfg[r]));
                self.push(self.now, Ev::Wake { r, gen });
            }
            Kind::SensorStuck => e.stuck_at = None,
            Kind::Split => self.split = None,
            _ => {}
        }
    }

    fn babble(&mut self, r: usize, fault: usize) {
        let Some((param, salt)) =
            self.env[r].faults.iter().find(|(i, _, _)| *i == fault).map(|(_, f, _)| (f.param, f.salt))
        else {
            return;
        };
        let e = &mut self.env[r];
        let hw = e.clock.hw(self.now);
        let Some((_, rng)) = e.roll(Kind::Babble) else { return };
        let gap = FRAME_NS / param.max(1) as u64;
        let next = self.now + gap / 2 + rng.range(0, gap);
        let junk = self.replicas[r].as_ref().and_then(|replica| {
            let phase = replica.logical(hw).rem_euclid(FRAME_NS as i64) as u64;
            let quiet = [(2 * MS, 4 * MS), (6 * MS, 8 * MS), (21 * MS / 2, 25 * MS / 2), (29 * MS / 2, 19 * MS)];
            if !quiet.iter().any(|&(a, b)| (a..b).contains(&phase)) {
                return None;
            }
            let frame = replica.status().frame;
            let sample = Sample { theta: rng.next_u64() as i32 % 200_000, rate: rng.next_u64() as i32 % 200_000 };
            Some(match salt % 3 {
                0 => {
                    let mut p = Packet { len: rng.range(8, MAX_LEN as u64) as u8, buf: [0; MAX_LEN] };
                    p.buf.iter_mut().for_each(|b| *b = rng.next_u64() as u8);
                    p
                }
                1 => Packet::encode(
                    r as u8,
                    frame,
                    &Message::Input(codec::InputMsg { sample, mode: Mode::Active, need_state: false }),
                ),
                _ => Packet::encode(
                    r as u8,
                    frame,
                    &Message::Output(codec::OutputMsg {
                        mode: Mode::Active,
                        cmd: sample.theta,
                        hash: rng.next_u64(),
                        members: Members::all(self.p.n),
                        accuse: Members::EMPTY,
                        admit: Members::EMPTY,
                    }),
                ),
            })
        });
        if let Some(pkt) = junk {
            for dst in (0..self.p.n as usize).filter(|&d| d != r).chain(Some(PLANT)) {
                self.transmit(r, dst, pkt, 0);
            }
        }
        self.push(next, Ev::Babble { r, fault });
    }

    fn byzantine(&mut self, src: usize, dst: usize, pkt: Packet, extra: u64) {
        let n = self.p.n;
        let e = &mut self.env[src];
        let style = e.active(Kind::Byzantine).map_or(0, |f| f.salt % 4);
        let Some((_, rng)) = e.roll(Kind::Byzantine) else { return };
        let decoded = codec::decode(pkt.bytes()).ok();
        let two_faced = |sign_for: usize, magnitude: i32| if sign_for % 2 == 0 { magnitude } else { -magnitude };
        let mut sends: [Option<(Packet, u64)>; 2] = [Some((pkt, extra)), None];
        match (style, decoded) {
            (1, Some((h, Message::Input(mut m)))) => {
                let magnitude = [150, 2_500, 60_000][(h.frame / 64 % 3) as usize];
                m.sample.theta = m.sample.theta.saturating_add(two_faced(dst, magnitude));
                sends[0] = Some((Packet::encode(h.src, h.frame, &Message::Input(m)), extra));
            }
            (1, _) => {}
            (2, Some((_, Message::Input(_)))) if dst % 2 == 0 => {
                sends[0] = Some((pkt, extra + rng.range(300_000, 900_000)));
            }
            (2, _) => {}
            (_, decoded) => match rng.below(100) {
                0..=34 => {}
                35..=44 => sends[0] = None,
                45..=54 => sends[0] = Some((pkt, extra + rng.range(0, 8 * MS))),
                55..=59 => {
                    let mut forged = pkt;
                    forged.buf[3] = rng.below(n as u64) as u8;
                    sends[1] = Some((forged, extra));
                }
                roll => {
                    if let Some((h, msg)) = decoded {
                        let lie = Packet::encode(h.src, h.frame, &mutate(msg, rng, n));
                        if roll < 90 {
                            sends[0] = Some((lie, extra));
                        } else {
                            sends[1] = Some((lie, extra + rng.range(0, 300_000)));
                        }
                    }
                }
            },
        }
        for (pkt, extra) in sends.into_iter().flatten() {
            self.transmit(src, dst, pkt, extra);
        }
    }
}

fn sense(e: &mut Env, x: &[f64; 4], now: u64) -> Sample {
    let mut s = measure(x, e.bias, &mut e.sensor);
    for (_, f, _) in &e.faults {
        match f.kind {
            Kind::SensorStuck => s = *e.stuck_at.get_or_insert(s),
            Kind::SensorDrift => {
                let ramp = f.param as f64 * (now - f.at) as f64 * 1e-9;
                s.theta = s.theta.saturating_add(ramp as i32);
            }
            Kind::SensorHardOver => {
                s = Sample { theta: f.param as i32 * 500_000, rate: f.param as i32 * 1_000_000 };
            }
            _ => {}
        }
    }
    s
}

fn mutate(msg: Message, rng: &mut Rng, n: u8) -> Message {
    let offset = |rng: &mut Rng| {
        let magnitude = rng.pick(&[1, 40, 3_000, 80_000, i32::MAX / 2]);
        if rng.chance(0.5) {
            magnitude
        } else {
            -magnitude
        }
    };
    let some_bit = |rng: &mut Rng| 1u8 << rng.below(n as u64);
    match msg {
        Message::Input(mut m) => {
            match rng.below(4) {
                0 => m.need_state = !m.need_state,
                1 => m.mode = rng.pick(&[Mode::Listen, Mode::Integrating, Mode::Shadow, Mode::Active]),
                2 => m.sample.rate = m.sample.rate.saturating_add(offset(rng)),
                _ => m.sample.theta = m.sample.theta.saturating_add(offset(rng)),
            }
            Message::Input(m)
        }
        Message::Relay(mut m) => {
            let i = rng.below(n as u64) as usize;
            m.vals[i] = match m.vals[i] {
                Some(s) if rng.chance(0.7) => Some(Sample { theta: s.theta.saturating_add(offset(rng)), ..s }),
                Some(_) => None,
                None => Some(Sample { theta: offset(rng), rate: offset(rng) }),
            };
            Message::Relay(m)
        }
        Message::Output(mut m) => {
            match rng.below(6) {
                0 => m.cmd = m.cmd.saturating_add(offset(rng)),
                1 => m.hash ^= 1 << rng.below(64),
                2 => m.members.0 ^= some_bit(rng),
                3 => m.accuse.0 |= some_bit(rng),
                4 => m.admit.0 |= some_bit(rng),
                _ => m.mode = rng.pick(&[Mode::Shadow, Mode::Integrating, Mode::Active]),
            }
            Message::Output(m)
        }
        Message::State(mut m) => {
            let i = rng.below(m.snapshot.len() as u64) as usize;
            m.snapshot[i] ^= 1 << rng.below(8);
            Message::State(m)
        }
    }
}
