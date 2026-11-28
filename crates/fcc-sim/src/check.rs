use crate::faults::{Fault, Kind};
use crate::plant::ENVELOPE_THETA;
use fcc_core::control::reference_urad;
use fcc_core::{Agreed, Applied, ComputeReport, Computed, Frame, FrameReport, Members, Mode, Replicated, Sample};
use fcc_core::{Verdict, VoterEvent, MAX_N};

pub const EXCLUSION_BOUND: u32 = 8;
pub const READMIT_BOUND: u32 = 30;
pub const SCRUB_BOUND: u32 = 4;
pub const SETTLE_FRAMES: u32 = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rule {
    Safety,
    Continuity,
    Agreement,
    Validity,
    HealthyExcluded,
    ExclusionLiveness,
    ReadmissionLiveness,
    ScrubLiveness,
    ClockSkew,
    Envelope,
    SilentWrongCommand,
    Panic,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Violation {
    pub rule: Rule,
    pub frame: Frame,
    pub detail: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Strictness {
    Hypothesis,
    DetectOnly,
}

pub struct View {
    pub samples: [Option<(Frame, Sample)>; MAX_N],
    pub clocks: [Option<i64>; MAX_N],
    pub theta: f64,
    pub skew_bound: i64,
}

fn corrupts_inputs(kind: Kind) -> bool {
    kind.is_sensor() || matches!(kind, Kind::Byzantine | Kind::Babble | Kind::Split)
}

#[derive(Clone, Copy, Debug, Default)]
struct Health {
    impaired: bool,
    active: u8,
    sensor_faults: u8,
    input_faults: u8,
    over_since: Option<Frame>,
    must_be_out_from: Option<Frame>,
    onset: Frame,
    scrub_only: bool,
    was_out: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Stats {
    pub frames_applied: u32,
    pub max_skew_ns: i64,
    pub max_error_rad: f64,
    pub max_exclusion_frames: u32,
    pub max_readmit_frames: u32,
    pub max_scrub_frames: u32,
    pub exclusions: u32,
    pub readmissions: u32,
    pub scrubs: u32,
    pub failsafe_events: u32,
    pub degraded_applies: u32,
}

pub struct Checker {
    strictness: Strictness,
    n: u8,
    oracle: Replicated,
    frame: Option<Frame>,
    agreed: Agreed,
    members: Members,
    computed: [Option<(Frame, Computed)>; 2],
    end_members: Option<(Frame, Members)>,
    health: [Health; MAX_N],
    clock_ok: [bool; MAX_N],
    pending: [Option<(ComputeReport, Replicated)>; MAX_N],
    last_applied: Option<Frame>,
    healthy_cmds: [Option<(Frame, i32)>; MAX_N],
    failsafe_seen: bool,
    electorate: Members,
    recent: [[Option<(Frame, u64)>; 2]; MAX_N],
    pub stats: Stats,
    pub violation: Option<Violation>,
}

impl Checker {
    pub fn new(n: u8, strictness: Strictness) -> Checker {
        Checker {
            strictness,
            n,
            oracle: Replicated::new(Members::all(n)),
            frame: None,
            agreed: [None; MAX_N],
            members: Members::all(n),
            computed: [None; 2],
            end_members: None,
            health: [Health::default(); MAX_N],
            clock_ok: [true; MAX_N],
            pending: [None; MAX_N],
            last_applied: None,
            healthy_cmds: [None; MAX_N],
            failsafe_seen: false,
            electorate: Members::all(n),
            recent: [[None; 2]; MAX_N],
            stats: Stats::default(),
            violation: None,
        }
    }

    fn strict(&self) -> bool {
        self.strictness == Strictness::Hypothesis
    }

    fn now(&self) -> Frame {
        self.frame.unwrap_or(0)
    }

    fn fail(&mut self, rule: Rule, detail: String) {
        if self.violation.is_none() {
            self.violation = Some(Violation { rule, frame: self.now(), detail });
        }
    }

    pub fn sensor_ok(&self, r: u8) -> bool {
        self.health[r as usize].input_faults == 0
    }

    pub fn fault_started(&mut self, f: &Fault) {
        let now = self.now();
        let nodes: Vec<u8> = if f.kind == Kind::Split { (0..self.n).collect() } else { vec![f.node] };
        for node in nodes {
            let h = &mut self.health[node as usize];
            h.input_faults += corrupts_inputs(f.kind) as u8;
            if f.kind.is_sensor() {
                h.sensor_faults += 1;
                continue;
            }
            if !h.impaired {
                h.was_out = false;
            }
            h.impaired = true;
            h.active += 1;
            h.over_since = None;
            h.onset = now;
            h.scrub_only = f.kind == Kind::Seu;
            let persistent = f.kind == Kind::Crash || f.dur >= (EXCLUSION_BOUND as u64 + 2) * crate::faults::FRAME_NS;
            if f.kind.must_exclude() && persistent {
                h.must_be_out_from = Some(now + EXCLUSION_BOUND);
            }
            self.pending[node as usize] = None;
        }
    }

    pub fn fault_ended(&mut self, f: &Fault) {
        let now = self.now();
        let nodes: Vec<u8> = if f.kind == Kind::Split { (0..self.n).collect() } else { vec![f.node] };
        for node in nodes {
            let h = &mut self.health[node as usize];
            h.input_faults -= corrupts_inputs(f.kind) as u8;
            if f.kind.is_sensor() {
                h.sensor_faults -= 1;
                continue;
            }
            h.active -= 1;
            if h.active == 0 {
                h.over_since = Some(now);
                h.must_be_out_from = None;
            }
        }
    }

    pub fn on_computed(&mut self, r: u8, rep: &ComputeReport, state: &Replicated, view: &View) {
        if rep.mode != Mode::Active {
            return;
        }
        let recent = &mut self.recent[r as usize];
        *recent = [Some((rep.frame, rep.computed.hash)), recent[0]];
        let h = self.health[r as usize];
        if h.impaired {
            let settled = h.scrub_only || h.over_since.is_some_and(|f| rep.frame >= f + SETTLE_FRAMES);
            if h.active == 0 && settled {
                if self.frame == Some(rep.frame) {
                    self.try_recover(r, rep, state);
                } else {
                    self.pending[r as usize] = Some((*rep, *state));
                }
            }
            return;
        }
        self.healthy_cmds[r as usize] = Some((rep.frame, rep.computed.cmd));
        if self.frame != Some(rep.frame) {
            self.advance_oracle(rep, view);
        }
        if self.strict()
            && (rep.agreed != self.agreed
                || rep.members != self.members
                || Some((rep.frame, rep.computed)) != self.computed[0]
                || state.snapshot() != self.oracle.snapshot())
        {
            self.fail(
                Rule::Agreement,
                format!(
                    "replica {r} computed {:?} from {:?} with members {:#06b}; oracle has {:?} from {:?} with {:#06b} (states equal: {})",
                    rep.computed,
                    rep.agreed,
                    rep.members.0,
                    self.computed[0],
                    self.agreed,
                    self.members.0,
                    state.snapshot() == self.oracle.snapshot()
                ),
            );
        }
    }

    fn advance_oracle(&mut self, rep: &ComputeReport, view: &View) {
        if self.strict() && self.frame.map_or(rep.frame != 0, |f| rep.frame != f + 1) {
            self.fail(Rule::Continuity, format!("healthy replica computed frame {} after {:?}", rep.frame, self.frame));
        }
        self.frame = Some(rep.frame);
        self.agreed = rep.agreed;
        self.members = rep.members;
        self.oracle.members = rep.members;
        let computed = self.oracle.step(rep.frame, &rep.agreed);
        self.computed = [Some((rep.frame, computed)), self.computed[0]];

        let error = (view.theta - reference_urad(rep.frame) as f64 * 1e-6).abs();
        self.stats.max_error_rad = self.stats.max_error_rad.max(error);
        let mut clocks = (i64::MAX, i64::MIN);
        let mut hull: Option<(Sample, Sample)> = None;
        for r in 0..self.n as usize {
            if let Some(c) = view.clocks[r].filter(|_| !self.health[r].impaired) {
                clocks = (clocks.0.min(c), clocks.1.max(c));
            }
            if let Some((frame, s)) = view.samples[r] {
                if frame == rep.frame {
                    let (lo, hi) = hull.unwrap_or((s, s));
                    hull = Some((
                        Sample { theta: lo.theta.min(s.theta), rate: lo.rate.min(s.rate) },
                        Sample { theta: hi.theta.max(s.theta), rate: hi.rate.max(s.rate) },
                    ));
                }
            }
        }
        let skew = if clocks.0 <= clocks.1 { clocks.1 - clocks.0 } else { 0 };
        for r in 0..self.n as usize {
            self.clock_ok[r] = view.clocks[r].is_none_or(|c| {
                clocks.0 > clocks.1 || (c - clocks.0 <= view.skew_bound && clocks.1 - c <= view.skew_bound)
            });
        }
        self.stats.max_skew_ns = self.stats.max_skew_ns.max(skew);
        if !self.strict() {
            return;
        }
        if error > ENVELOPE_THETA {
            self.fail(Rule::Envelope, format!("attitude error {:.3} deg", error.to_degrees()));
        }
        if skew > view.skew_bound {
            self.fail(Rule::ClockSkew, format!("skew {skew} ns exceeds bound {} ns", view.skew_bound));
        }
        if let Some((lo, hi)) = hull {
            let v = computed.voted;
            if v.theta < lo.theta || v.theta > hi.theta || v.rate < lo.rate || v.rate > hi.rate {
                self.fail(Rule::Validity, format!("voted {v:?} outside healthy sensor range {lo:?}..{hi:?}"));
            }
        }
        for r in 0..self.n {
            let i = r as usize;
            let is_member = rep.members.contains(r);
            let mut h = self.health[i];
            if !h.impaired {
                if !is_member {
                    self.fail(
                        Rule::HealthyExcluded,
                        format!("healthy replica {r} is not in members {:#06b}", rep.members.0),
                    );
                }
                continue;
            }
            if !is_member && !h.was_out {
                h.was_out = true;
                self.health[i] = h;
                self.stats.exclusions += 1;
                if h.must_be_out_from.is_some() {
                    self.stats.max_exclusion_frames =
                        self.stats.max_exclusion_frames.max(rep.frame.saturating_sub(h.onset));
                }
            }
            if h.must_be_out_from.is_some_and(|f| rep.frame >= f) && is_member {
                self.fail(
                    Rule::ExclusionLiveness,
                    format!("replica {r} faulty since frame {} is still a member", h.onset),
                );
            }
            if let Some(since) = h.over_since {
                let bound = if h.scrub_only { SCRUB_BOUND } else { READMIT_BOUND };
                if rep.frame > since + bound {
                    let rule = if h.scrub_only { Rule::ScrubLiveness } else { Rule::ReadmissionLiveness };
                    self.fail(
                        rule,
                        format!("replica {r} not recovered {bound} frames after its fault ended at frame {since}"),
                    );
                }
            }
            if let Some((p, state)) = self.pending[i].take() {
                if p.frame == rep.frame {
                    self.try_recover(r, &p, &state);
                }
            }
        }
    }

    fn try_recover(&mut self, r: u8, rep: &ComputeReport, state: &Replicated) {
        if Some((rep.frame, rep.computed)) != self.computed[0]
            || state.snapshot() != self.oracle.snapshot()
            || !self.clock_ok[r as usize]
        {
            return;
        }
        self.health[r as usize].impaired = false;
        let h = self.health[r as usize];
        let took = rep.frame.saturating_sub(h.over_since.unwrap_or(rep.frame));
        if h.scrub_only {
            self.stats.scrubs += 1;
            self.stats.max_scrub_frames = self.stats.max_scrub_frames.max(took);
            if h.was_out && self.strict() {
                self.fail(Rule::ScrubLiveness, format!("replica {r} was excluded because of a transient upset"));
            }
        } else if h.was_out {
            self.stats.readmissions += 1;
            self.stats.max_readmit_frames = self.stats.max_readmit_frames.max(took);
        }
        self.healthy_cmds[r as usize] = Some((rep.frame, rep.computed.cmd));
    }

    pub fn on_frame_end(&mut self, r: u8, rep: &FrameReport) {
        if !self.strict() || self.health[r as usize].impaired {
            return;
        }
        if rep.mode != Mode::Active || !matches!(rep.verdict, Verdict::Majority | Verdict::Unverified) {
            self.fail(
                Rule::HealthyExcluded,
                format!(
                    "healthy replica {r} ended frame {} as {:?} with verdict {:?}",
                    rep.frame, rep.mode, rep.verdict
                ),
            );
        }
        match self.end_members {
            Some((frame, members)) if frame == rep.frame => {
                if members != rep.members {
                    self.fail(
                        Rule::Agreement,
                        format!(
                            "membership views differ after frame {frame}: {:#06b} vs {:#06b}",
                            members.0, rep.members.0
                        ),
                    );
                }
            }
            _ => self.end_members = Some((rep.frame, rep.members)),
        }
        for q in 0..self.n {
            if !self.health[q as usize].impaired && !rep.members.contains(q) {
                self.fail(
                    Rule::HealthyExcluded,
                    format!("replica {r} excluded healthy replica {q} after frame {}", rep.frame),
                );
            }
        }
    }

    pub fn on_voter(&mut self, event: VoterEvent) {
        match event {
            VoterEvent::Failsafe => {
                self.stats.failsafe_events += 1;
                self.failsafe_seen = true;
                if self.strict() {
                    self.fail(Rule::Continuity, "actuator voter raised fail-safe".into());
                }
            }
            VoterEvent::Applied(Applied { frame, cmd, members, degraded }) => {
                self.stats.frames_applied += 1;
                self.stats.degraded_applies += degraded as u32;
                let consecutive = self.last_applied.map_or(frame == 0, |f| frame == f + 1);
                self.last_applied = Some(frame);
                let members = std::mem::replace(&mut self.electorate, members);
                if self.strict() {
                    if !consecutive {
                        self.fail(Rule::Continuity, format!("command for frame {frame} applied out of sequence"));
                    }
                    match self.computed.iter().flatten().find(|(f, _)| *f == frame) {
                        Some((_, oracle)) if oracle.cmd == cmd => {}
                        oracle => self.fail(
                            Rule::Safety,
                            format!(
                                "actuator applied {cmd} for frame {frame}; oracle computed {:?}",
                                oracle.map(|o| o.1.cmd)
                            ),
                        ),
                    }
                    return;
                }
                let fault_free = members.iter().filter(|&r| !self.health[r as usize].impaired).count() as u32;
                let protected =
                    2 * fault_free > members.count() || (2 * fault_free == members.count() && members.count() >= 4);
                let healthy: Vec<i32> =
                    self.healthy_cmds.iter().flatten().filter(|(f, _)| *f == frame).map(|c| c.1).collect();
                if !self.failsafe_seen && protected && !healthy.is_empty() && !healthy.contains(&cmd) {
                    self.fail(
                        Rule::SilentWrongCommand,
                        format!(
                            "actuator applied {cmd} for frame {frame} with voter members {:#06b}; fault-free replicas computed {healthy:?}",
                            members.0
                        ),
                    );
                }
            }
        }
    }

    pub fn converged(&self, live: impl Iterator<Item = usize> + Clone) -> bool {
        let Some(common) = live.clone().map(|r| self.recent[r][0].map(|c| c.0)).min().flatten() else { return false };
        let hash_at = |r: usize| self.recent[r].iter().flatten().find(|c| c.0 == common).map(|c| c.1);
        let mut hashes = live.map(hash_at);
        let first = hashes.next().flatten();
        first.is_some() && hashes.all(|h| h == first)
    }

    pub fn finish(&mut self, frames: u32) {
        if self.strict() && self.last_applied.is_none_or(|f| f + 3 < frames) {
            self.fail(Rule::Continuity, format!("last applied frame {:?} of {frames}", self.last_applied));
        }
    }
}
