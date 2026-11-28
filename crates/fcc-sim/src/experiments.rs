use crate::campaign::{run_campaign, run_caught, strictness, Campaign, Summary};
use crate::check::{Rule, Strictness};
use crate::design::unstable_mode;
use crate::faults::{format_schedule, generate, Class, Fault, Kind, Profile, FRAME_NS, MS, RECOVERY_GAP};
use crate::plant::{DEG, VEHICLE};
use crate::shrink::shrink;
use crate::sim::Params;
use crate::single::{fly, Outage};
use std::fmt::Write as _;
use std::ops::Range;
use std::sync::atomic::{AtomicUsize, Ordering};

type Outcome = Result<bool, String>;

pub fn byzantine(seeds: Result<Range<u64>, String>, jobs: Result<usize, String>, json: Option<&str>) -> Outcome {
    let (seeds, jobs) = (seeds?, jobs?);
    let campaign = |n, strictness| Campaign {
        n,
        frames: 1000,
        profile: Profile::Byzantine,
        strictness,
        seeds: seeds.clone(),
        jobs,
        stop_after: usize::MAX,
    };
    let three = run_campaign(&campaign(3, None));
    let effects = run_campaign(&campaign(3, Some(Strictness::DetectOnly)));
    let four = run_campaign(&campaign(4, None));
    let four_effects = run_campaign(&campaign(4, Some(Strictness::DetectOnly)));
    let pct = |count: u64, s: &Summary| 100.0 * count as f64 / s.flights as f64;
    println!(
        "one Byzantine replica at a time, seeds {}..{} ({} flights per configuration)",
        seeds.start, seeds.end, three.flights
    );
    println!(
        "  3 replicas: {} flights violate an invariant ({:.2} %)",
        three.violations.len(),
        pct(three.violations.len() as u64, &three)
    );
    let mut by_rule: Vec<(Rule, usize)> = Vec::new();
    for (_, v) in &three.violations {
        match by_rule.iter_mut().find(|(r, _)| *r == v.rule) {
            Some(entry) => entry.1 += 1,
            None => by_rule.push((v.rule, 1)),
        }
    }
    by_rule.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    for (rule, count) in &by_rule {
        println!("      first invariant violated: {rule:?} in {count} flights");
    }
    let lost = effects.flights - effects.survived;
    println!(
        "      consequences: actuator voter lost its majority (fail-safe raised) in {} flights ({:.2} %), vehicle lost in {} ({:.2} %), wrong command applied silently in {}",
        effects.failsafe_flights,
        pct(effects.failsafe_flights, &effects),
        lost,
        pct(lost, &effects),
        effects.violations.len()
    );
    println!(
        "  4 replicas: {} flights violate an invariant ({:.2} %)",
        four.violations.len(),
        pct(four.violations.len() as u64, &four)
    );
    println!(
        "      consequences: fail-safe raised in {} flights, vehicle lost in {}",
        four_effects.failsafe_flights,
        four_effects.flights - four_effects.survived
    );
    for (seed, v) in four.violations.iter().take(5) {
        println!("      seed {seed}: {:?} at frame {}: {}", v.rule, v.frame, v.detail);
    }

    let mut example = String::new();
    let detect = |seed| Params::new(3, seed, Strictness::DetectOnly);
    let first = seeds.clone().find(|&seed| {
        run_caught(&detect(seed), &generate(seed, 3, 1000, Profile::Byzantine)).stats.failsafe_events > 0
    });
    if let Some(seed) = first {
        let original = generate(seed, 3, 1000, Profile::Byzantine);
        let minimal = shrink(&detect(seed), &original, |o| o.stats.failsafe_events > 0);
        let schedule = format_schedule(&minimal);
        let strict = run_caught(&Params::new(3, seed, Strictness::Hypothesis), &minimal).violation;
        let quad = run_caught(&Params::new(4, seed, Strictness::Hypothesis), &minimal);
        println!(
            "  minimal counterexample (seed {seed}, shrunk from {} to {} fault(s)): {schedule}",
            original.len(),
            minimal.len()
        );
        if let Some(v) = &strict {
            println!("      3 replicas: {:?} at frame {}: {}", v.rule, v.frame, v.detail);
        }
        println!("      3 replicas, letting it run: actuator voter raises fail-safe");
        println!(
            "      4 replicas, same seed and schedule: {}, fail-safe events {}",
            quad.violation.as_ref().map_or("no violation".to_string(), |v| format!("{:?}", v.rule)),
            quad.stats.failsafe_events
        );
        println!("      reproduce: cargo run --release -p fcc-sim -- run --n 3 --seed {seed} --profile byzantine --faults '{schedule}'");
        example = format!(",\n  \"example_seed\": {seed},\n  \"example_schedule\": \"{schedule}\"");
    }
    if let Some(path) = json {
        let rules: Vec<String> = by_rule.iter().map(|(r, c)| format!("\"{r:?}\": {c}")).collect();
        let text = format!(
            "{{\n  \"seed_start\": {},\n  \"seed_end\": {},\n  \"flights_each\": {},\n  \"triplex_flights_violating_an_invariant\": {},\n  \"triplex_violation_rate_percent\": {:.3},\n  \"triplex_first_violated_rule\": {{{}}},\n  \"triplex_failsafe_flights\": {},\n  \"triplex_failsafe_rate_percent\": {:.3},\n  \"triplex_vehicles_lost\": {},\n  \"triplex_silent_wrong_command_flights\": {},\n  \"quad_flights_violating_an_invariant\": {},\n  \"quad_failsafe_flights\": {},\n  \"quad_vehicles_lost\": {}{example}\n}}\n",
            seeds.start, seeds.end, three.flights, three.violations.len(), pct(three.violations.len() as u64, &three),
            rules.join(", "), effects.failsafe_flights, pct(effects.failsafe_flights, &effects), lost,
            effects.violations.len(), four.violations.len(), four_effects.failsafe_flights,
            four_effects.flights - four_effects.survived
        );
        std::fs::write(path, text).map_err(|e| format!("{path}: {e}"))?;
    }
    Ok(four.violations.is_empty() && !three.violations.is_empty())
}

pub fn exhaustive(n: Result<u8, String>, jobs: Result<usize, String>) -> Outcome {
    let (n, jobs) = (n?, jobs?);
    let allowed = if n >= 4 { Class::Arbitrary } else { Class::Symmetric };
    let menu = |fine: bool| -> Vec<(Kind, i64, u64)> {
        use Kind::*;
        let mut m = Vec::new();
        let durations: &[u64] = if fine { &[60, 400, 1_500] } else { &[400] };
        let mut add = |kind: Kind, params: &[i64]| {
            let params = if fine { params } else { &params[..1] };
            for &param in params {
                for &d in if matches!(kind, Crash | Seu) { &[0][..] } else { durations } {
                    m.push((kind, param, d * MS));
                }
            }
        };
        add(Crash, &[0]);
        add(Restart, &[0]);
        add(Hang, &[0]);
        add(Slow, &[1_500, 200, 30_000]);
        add(Seu, &[37, 3, 70, 101, 130, 164, 190, 196, 204, 210, 230]);
        add(Babble, &[20, 4, 40]);
        add(WrongOutput, &[1, -100_000]);
        add(SensorStuck, &[0]);
        add(SensorDrift, &[20_000, -3_000]);
        add(SensorHardOver, &[1, -1]);
        for kind in [RxLoss, RxDup, RxCorrupt, RxReorder, TxLoss, TxDup, TxCorrupt] {
            add(kind, &[50, 100, 10]);
        }
        add(RxDelay, &[3_000, 300, 8_000]);
        add(TxDelay, &[2_500, 500, 5_000, 12_000, 30_000]);
        add(Partition, &[0]);
        add(Byzantine, &[0]);
        add(LinkLoss, &[50, 10, 100]);
        add(LinkDelay, &[5_000, 1_000, 9_000]);
        add(LinkCorrupt, &[50, 100]);
        m.retain(|(k, _, _)| k.class() <= allowed);
        m
    };
    let mut schedules: Vec<Vec<Fault>> = Vec::new();
    let base = 40 * FRAME_NS;
    for &(kind, param, dur) in &menu(true) {
        for node in 0..n {
            for ms in 0..20 {
                let salts: &[u32] = if kind == Kind::Byzantine { &[0, 1, 2, 3, 5, 6, 7, 9] } else { &[ms as u32] };
                for &salt in salts {
                    schedules.push(vec![Fault { kind, param, node, at: base + ms * MS, dur, salt }]);
                }
            }
        }
    }
    let depth1 = schedules.len();
    let coarse = menu(false);
    for &(k1, p1, d1) in &coarse {
        if k1 == Kind::Crash {
            continue;
        }
        for &(k2, p2, d2) in &coarse {
            for n1 in 0..n {
                for n2 in 0..n {
                    for phase in [3u64, 11] {
                        let first = Fault { kind: k1, param: p1, node: n1, at: base + phase * MS, dur: d1, salt: 1 };
                        let at = first.at + d1 + RECOVERY_GAP + phase * MS;
                        schedules.push(vec![first, Fault { kind: k2, param: p2, node: n2, at, dur: d2, salt: 2 }]);
                    }
                }
            }
        }
    }
    println!("{n} replicas: {depth1} single-fault schedules + {} two-fault schedules", schedules.len() - depth1);
    let next = AtomicUsize::new(0);
    let started = std::time::Instant::now();
    let mut failures: Vec<(usize, Rule, String)> = Vec::new();
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..jobs.max(1))
            .map(|_| {
                scope.spawn(|| {
                    let mut found = Vec::new();
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        let Some(faults) = schedules.get(i) else { break };
                        let last = faults.last().map_or(0, |f| f.at + f.dur);
                        let mut p = Params::new(n, 0xE0 + i as u64 % 7, strictness(Profile::Hypothesis));
                        p.frames = ((last + RECOVERY_GAP) / FRAME_NS) as u32 + 10;
                        if let Some(v) = run_caught(&p, faults).violation {
                            found.push((
                                i,
                                v.rule,
                                format!(
                                    "seed {} frames {} '{}': {}",
                                    p.seed,
                                    p.frames,
                                    format_schedule(faults),
                                    v.detail
                                ),
                            ));
                        }
                    }
                    found
                })
            })
            .collect();
        for w in workers {
            failures.extend(w.join().expect("worker thread"));
        }
    });
    failures.sort_by_key(|f| f.0);
    println!(
        "{} schedules in {:.1} s, {} violations",
        schedules.len(),
        started.elapsed().as_secs_f64(),
        failures.len()
    );
    for (_, rule, detail) in failures.iter().take(10) {
        println!("  {rule:?}: {detail}");
    }
    Ok(failures.is_empty())
}

pub fn outage(csv: Option<&str>) -> Outcome {
    let mode = unstable_mode(&VEHICLE);
    let limit = mode.recoverable(VEHICLE.delta_max);
    println!(
        "unstable pole lambda = {:.3} rad/s (time to double {:.3} s)",
        mode.lambda,
        std::f64::consts::LN_2 / mode.lambda
    );
    println!("modal coordinate z = theta + {:.3} q + {:.5} z_dot + {:.4} delta", mode.w[1], mode.w[2], mode.w[3]);
    println!("recoverable region with {:.0} deg of deflection: |z| < {:.2} deg", VEHICLE.delta_max / DEG, limit / DEG);
    println!("\n  z at outage start   tolerable outage, analytic   tolerable outage, simulated");
    let mut rows = String::from("z0_deg,analytic_s,simulated_s\n");
    let start = 900;
    for kick_deg in [0.1, 0.2, 0.5, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0] {
        let kick = kick_deg * DEG / mode.w[1];
        let attempt = |frames: u32| fly(1, start + frames + 400, false, Some(Outage { start, frames, kick }), &mode.w);
        let mut frames = 0;
        while frames < 240 && attempt(frames + 1).recovered {
            frames += 1;
        }
        let at_start = attempt(1);
        let z0 = at_start.mode_at_outage;
        let analytic = mode.outage_tolerance(z0, at_start.cmd_at_outage, VEHICLE.delta_max);
        println!(
            "  {:>10.2} deg       {:>10.3} s                 {:>10.3} s",
            z0 / DEG,
            analytic,
            frames as f64 * 0.02
        );
        let _ = writeln!(rows, "{:.4},{:.4},{:.3}", z0 / DEG, analytic, frames as f64 * 0.02);
    }
    let mut worst: f64 = 0.0;
    for seed in 0..200 {
        worst = worst.max(fly(seed, 1000, true, None, &mode.w).max_mode);
    }
    println!(
        "\nworst |z| over 200 nominal windy flights: {:.2} deg -> tolerable outage from there: {:.3} s",
        worst / DEG,
        mode.outage_tolerance(worst, 0.0, VEHICLE.delta_max)
    );
    if let Some(path) = csv {
        std::fs::write(path, rows).map_err(|e| format!("{path}: {e}"))?;
    }
    Ok(true)
}
