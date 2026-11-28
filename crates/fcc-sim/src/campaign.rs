use crate::check::{Rule, Stats, Strictness, Violation};
use crate::faults::{generate, Fault, Profile};
use crate::sim::{run, Outcome, Params};
use std::ops::Range;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

pub fn run_caught(p: &Params, faults: &[Fault]) -> Outcome {
    catch_unwind(AssertUnwindSafe(|| run(p, faults))).unwrap_or_else(|payload| {
        let detail = payload
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| payload.downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap_or_else(|| "panic".into());
        Outcome {
            violation: Some(Violation { rule: Rule::Panic, frame: 0, detail }),
            trace_hash: 0,
            stats: Stats::default(),
            events: 0,
            survived: false,
            final_modes: [None; 4],
            converged: false,
            voter_members: fcc_core::Members::EMPTY,
            trace: Vec::new(),
        }
    })
}

pub fn strictness(profile: Profile) -> Strictness {
    match profile {
        Profile::Hypothesis | Profile::Byzantine => Strictness::Hypothesis,
        Profile::Chaos => Strictness::DetectOnly,
    }
}

#[derive(Clone, Debug)]
pub struct Campaign {
    pub n: u8,
    pub frames: u32,
    pub profile: Profile,
    pub strictness: Option<Strictness>,
    pub seeds: Range<u64>,
    pub jobs: usize,
    pub stop_after: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Summary {
    pub flights: u64,
    pub faults: u64,
    pub events: u64,
    pub frames_applied: u64,
    pub violations: Vec<(u64, Violation)>,
    pub survived: u64,
    pub converged: u64,
    pub unconverged: Vec<u64>,
    pub failsafe_flights: u64,
    pub max: Stats,
    pub exclusions: u64,
    pub readmissions: u64,
    pub scrubs: u64,
    pub wall_seconds: f64,
}

impl Summary {
    fn absorb(&mut self, seed: u64, faults: usize, o: Outcome) {
        self.flights += 1;
        self.faults += faults as u64;
        self.events += o.events;
        self.frames_applied += o.stats.frames_applied as u64;
        self.survived += o.survived as u64;
        self.converged += o.converged as u64;
        if !o.converged && self.unconverged.len() < 16 {
            self.unconverged.push(seed);
        }
        self.failsafe_flights += (o.stats.failsafe_events > 0) as u64;
        self.exclusions += o.stats.exclusions as u64;
        self.readmissions += o.stats.readmissions as u64;
        self.scrubs += o.stats.scrubs as u64;
        let m = &mut self.max;
        m.max_skew_ns = m.max_skew_ns.max(o.stats.max_skew_ns);
        m.max_error_rad = m.max_error_rad.max(o.stats.max_error_rad);
        m.max_exclusion_frames = m.max_exclusion_frames.max(o.stats.max_exclusion_frames);
        m.max_readmit_frames = m.max_readmit_frames.max(o.stats.max_readmit_frames);
        m.max_scrub_frames = m.max_scrub_frames.max(o.stats.max_scrub_frames);
        if let Some(v) = o.violation {
            self.violations.push((seed, v));
        }
    }

    fn merge(&mut self, other: Summary) {
        self.flights += other.flights;
        self.faults += other.faults;
        self.events += other.events;
        self.frames_applied += other.frames_applied;
        self.survived += other.survived;
        self.converged += other.converged;
        self.unconverged.extend(other.unconverged);
        self.failsafe_flights += other.failsafe_flights;
        self.exclusions += other.exclusions;
        self.readmissions += other.readmissions;
        self.scrubs += other.scrubs;
        let (m, o) = (&mut self.max, other.max);
        m.max_skew_ns = m.max_skew_ns.max(o.max_skew_ns);
        m.max_error_rad = m.max_error_rad.max(o.max_error_rad);
        m.max_exclusion_frames = m.max_exclusion_frames.max(o.max_exclusion_frames);
        m.max_readmit_frames = m.max_readmit_frames.max(o.max_readmit_frames);
        m.max_scrub_frames = m.max_scrub_frames.max(o.max_scrub_frames);
        self.violations.extend(other.violations);
    }

    pub fn flight_hours(&self, frames: u32) -> f64 {
        self.flights as f64 * frames as f64 * 0.02 / 3600.0
    }
}

pub fn run_campaign(c: &Campaign) -> Summary {
    const BATCH: u64 = 32;
    let started = Instant::now();
    let next = AtomicU64::new(c.seeds.start);
    let found = AtomicU64::new(0);
    let stop = AtomicBool::new(false);
    let mut total = Summary::default();
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..c.jobs.max(1))
            .map(|_| {
                scope.spawn(|| {
                    let mut local = Summary::default();
                    while !stop.load(Ordering::Relaxed) {
                        let first = next.fetch_add(BATCH, Ordering::Relaxed);
                        if first >= c.seeds.end {
                            break;
                        }
                        for seed in first..(first + BATCH).min(c.seeds.end) {
                            let mut p = Params::new(c.n, seed, c.strictness.unwrap_or(strictness(c.profile)));
                            p.frames = c.frames;
                            let faults = generate(seed, c.n, c.frames, c.profile);
                            let outcome = run_caught(&p, &faults);
                            if outcome.violation.is_some()
                                && found.fetch_add(1, Ordering::Relaxed) + 1 >= c.stop_after as u64
                            {
                                stop.store(true, Ordering::Relaxed);
                            }
                            local.absorb(seed, faults.len(), outcome);
                        }
                    }
                    local
                })
            })
            .collect();
        for w in workers {
            total.merge(w.join().expect("worker thread"));
        }
    });
    total.violations.sort_by_key(|(seed, _)| *seed);
    total.unconverged.sort_unstable();
    total.unconverged.truncate(16);
    total.wall_seconds = started.elapsed().as_secs_f64();
    total
}
