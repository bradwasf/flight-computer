use fcc_sim::campaign::{run_campaign, run_caught, strictness, Campaign};
use fcc_sim::check::{EXCLUSION_BOUND, READMIT_BOUND, SCRUB_BOUND};
use fcc_sim::design::{design, unstable_mode};
use fcc_sim::experiments;
use fcc_sim::faults::{format_schedule, generate, parse_schedule, Profile};
use fcc_sim::plant::{DEG, VEHICLE};
use fcc_sim::shrink::shrink;
use fcc_sim::sim::{Params, SKEW_BOUND};
use std::fmt::Write as _;
use std::process::ExitCode;

const HELP: &str = "\
fcc-sim: deterministic simulation testing of the redundant flight computer

USAGE: fcc-sim <command> [options]

  run        one flight      --n 3|4 --seed S [--profile P] [--faults SPEC]
                             [--frames F] [--shrink] [--trace FILE.csv] [--cold-start]
                             [--log A..B]   (print every report in frames A..B)
  campaign   many flights    --n 3|4 --seeds A..B [--profile P] [--jobs J]
                             [--frames F] [--stop-after K] [--json FILE]
  byzantine  3-vs-4 replica Byzantine experiment   --seeds A..B [--jobs J] [--json FILE]
  exhaustive every single-fault schedule on a grid --n 3|4 [--jobs J]
  outage     control-outage tolerance, analysis vs simulation  [--csv FILE]
  design     control design summary  [--emit]  (regenerates fcc-core gains)

  profiles:  hypothesis (default) | byzantine | chaos
  SPEC:      kind(param)@start_us+dur_us:rNODE#salt;...   (printed by `run`)
";

struct Args(Vec<String>);

impl Args {
    fn flag(&self, name: &str) -> bool {
        self.0.iter().any(|a| a == name)
    }
    fn value(&self, name: &str) -> Option<&str> {
        self.0.iter().position(|a| a == name).and_then(|i| self.0.get(i + 1)).map(String::as_str)
    }
    fn parse<T: std::str::FromStr>(&self, name: &str, default: T) -> Result<T, String> {
        match self.value(name) {
            Some(v) => v.parse().map_err(|_| format!("bad value '{v}' for {name}")),
            None => Ok(default),
        }
    }
    fn seeds(&self) -> Result<std::ops::Range<u64>, String> {
        let spec = self.value("--seeds").unwrap_or("0..1000");
        let (a, b) = spec.split_once("..").ok_or("--seeds expects A..B")?;
        Ok(a.parse().map_err(|_| "bad seed range")?..b.parse().map_err(|_| "bad seed range")?)
    }
}

fn main() -> ExitCode {
    let args = Args(std::env::args().skip(1).collect());
    let result = match args.0.first().map(String::as_str) {
        Some("run") => cmd_run(&args),
        Some("campaign") => cmd_campaign(&args),
        Some("byzantine") => experiments::byzantine(args.seeds(), args.parse("--jobs", 5), args.value("--json")),
        Some("exhaustive") => experiments::exhaustive(args.parse("--n", 3), args.parse("--jobs", 5)),
        Some("outage") => experiments::outage(args.value("--csv")),
        Some("design") => cmd_design(&args),
        _ => {
            print!("{HELP}");
            Ok(true)
        }
    };
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::from(2)
        }
    }
}

fn repro(n: u8, seed: u64, frames: u32, profile: Profile, schedule: &str) -> String {
    let mut s = format!("cargo run --release -p fcc-sim -- run --n {n} --seed {seed}");
    if frames != 1000 {
        let _ = write!(s, " --frames {frames}");
    }
    if profile != Profile::Hypothesis {
        let _ = write!(s, " --profile {}", format!("{profile:?}").to_lowercase());
    }
    let _ = write!(s, " --faults '{schedule}'");
    s
}

fn cmd_run(args: &Args) -> Result<bool, String> {
    let n: u8 = args.parse("--n", 3)?;
    let seed: u64 = args.parse("--seed", 0)?;
    let profile: Profile = args.parse("--profile", Profile::Hypothesis)?;
    let mut p = Params::new(n, seed, strictness(profile));
    p.frames = args.parse("--frames", 1000)?;
    p.cold_start = args.flag("--cold-start");
    p.record = args.value("--trace").is_some();
    if let Some((a, b)) = args.value("--log").and_then(|v| v.split_once("..")) {
        p.log = Some((a.parse().map_err(|_| "--log expects A..B")?, b.parse().map_err(|_| "--log expects A..B")?));
    }
    let faults = match args.value("--faults") {
        Some(spec) => parse_schedule(spec)?,
        None if p.cold_start => Vec::new(),
        None => generate(seed, n, p.frames, profile),
    };
    println!("replicas {n}, seed {seed}, {} frames, schedule:", p.frames);
    for f in &faults {
        println!("  {f}");
    }
    let outcome = run_caught(&p, &faults);
    let s = &outcome.stats;
    println!(
        "applied {} commands, {} events, max attitude error {:.3} deg, max clock skew {} ns (bound {SKEW_BOUND} ns)",
        s.frames_applied,
        outcome.events,
        s.max_error_rad / DEG,
        s.max_skew_ns
    );
    println!(
        "exclusions {} (slowest {} frames), readmissions {} (slowest {} frames), scrubs {} (slowest {} frames), fail-safe events {}",
        s.exclusions, s.max_exclusion_frames, s.readmissions, s.max_readmit_frames, s.scrubs, s.max_scrub_frames, s.failsafe_events
    );
    println!(
        "final modes {:?}, voter members {:#06b}, live replicas in agreement: {}, trace hash {:016x}",
        outcome.final_modes, outcome.voter_members.0, outcome.converged, outcome.trace_hash
    );
    if let Some(path) = args.value("--trace") {
        let mut csv =
            String::from("t,theta_deg,ref_deg,delta_deg,cmd_deg,voter_members,failsafe,mode0,mode1,mode2,mode3\n");
        for r in &outcome.trace {
            let modes: Vec<String> = r.modes.iter().map(|m| m.map_or(-1, |m| m as i32).to_string()).collect();
            let _ = writeln!(
                csv,
                "{:.3},{:.5},{:.5},{:.5},{:.5},{},{},{}",
                r.t,
                r.theta / DEG,
                r.reference / DEG,
                r.delta / DEG,
                r.cmd / DEG,
                r.voter_members,
                r.failsafe as u8,
                modes.join(",")
            );
        }
        std::fs::write(path, csv).map_err(|e| format!("{path}: {e}"))?;
        println!("trace written to {path}");
    }
    let Some(v) = &outcome.violation else {
        println!("OK: no invariant violated");
        return Ok(true);
    };
    println!("VIOLATION {:?} at frame {}: {}", v.rule, v.frame, v.detail);
    println!("reproduce: {}", repro(n, seed, p.frames, profile, &format_schedule(&faults)));
    if args.flag("--shrink") {
        let minimal = shrink(&p, &faults, |o| o.violation.as_ref().is_some_and(|w| w.rule == v.rule));
        println!("shrunk from {} to {} fault(s):", faults.len(), minimal.len());
        for f in &minimal {
            println!("  {f}");
        }
        if let Some(v) = run_caught(&p, &minimal).violation {
            println!("  -> {:?} at frame {}: {}", v.rule, v.frame, v.detail);
        }
        println!("reproduce: {}", repro(n, seed, p.frames, profile, &format_schedule(&minimal)));
    }
    Ok(false)
}

fn cmd_campaign(args: &Args) -> Result<bool, String> {
    let c = Campaign {
        n: args.parse("--n", 3)?,
        frames: args.parse("--frames", 1000)?,
        profile: args.parse("--profile", Profile::Hypothesis)?,
        strictness: None,
        seeds: args.seeds()?,
        jobs: args.parse("--jobs", 5)?,
        stop_after: args.parse("--stop-after", usize::MAX)?,
    };
    let s = run_campaign(&c);
    let hours = s.flight_hours(c.frames);
    println!(
        "{} replicas, profile {:?}, seeds {}..{}: {} flights, {} faults injected, {:.1} simulated flight-hours",
        c.n, c.profile, c.seeds.start, c.seeds.end, s.flights, s.faults, hours
    );
    println!(
        "wall {:.1} s on {} workers: {:.0} flights/s, {:.1} M events/s, {:.0}x real time per worker",
        s.wall_seconds,
        c.jobs,
        s.flights as f64 / s.wall_seconds,
        s.events as f64 / s.wall_seconds / 1e6,
        hours * 3600.0 / s.wall_seconds / c.jobs as f64
    );
    println!(
        "worst case: attitude error {:.3} deg, clock skew {} ns (bound {SKEW_BOUND}), exclusion {} frames (bound {EXCLUSION_BOUND}), readmission {} frames (bound {READMIT_BOUND}), scrub {} frames (bound {SCRUB_BOUND})",
        s.max.max_error_rad / DEG,
        s.max.max_skew_ns,
        s.max.max_exclusion_frames,
        s.max.max_readmit_frames,
        s.max.max_scrub_frames
    );
    println!(
        "exclusions {}, readmissions {}, scrubs {}, flights with fail-safe {}, vehicles lost {}",
        s.exclusions,
        s.readmissions,
        s.scrubs,
        s.failsafe_flights,
        s.flights - s.survived
    );
    println!("flights ending with all live replicas active and in agreement: {} of {}", s.converged, s.flights);
    if !s.unconverged.is_empty() {
        println!("  first seeds that did not: {:?}", s.unconverged);
    }
    println!("violations: {}", s.violations.len());
    for (seed, v) in s.violations.iter().take(10) {
        println!("  seed {seed}: {:?} at frame {}: {}", v.rule, v.frame, v.detail);
        let schedule = format_schedule(&generate(*seed, c.n, c.frames, c.profile));
        println!("    reproduce: {}", repro(c.n, *seed, c.frames, c.profile, &schedule));
    }
    if let Some(path) = args.value("--json") {
        let first = s.violations.first().map_or("null".to_string(), |(seed, _)| seed.to_string());
        let rule = s.violations.first().map_or("null".to_string(), |(_, v)| format!("\"{:?}\"", v.rule));
        let json = format!(
            "{{\n  \"replicas\": {},\n  \"profile\": \"{:?}\",\n  \"seed_start\": {},\n  \"seed_end\": {},\n  \"flights\": {},\n  \"faults_injected\": {},\n  \"flight_hours\": {:.2},\n  \"wall_seconds\": {:.2},\n  \"workers\": {},\n  \"flights_per_second\": {:.1},\n  \"events\": {},\n  \"violations\": {},\n  \"first_failing_seed\": {},\n  \"first_violated_rule\": {},\n  \"max_attitude_error_deg\": {:.4},\n  \"max_clock_skew_ns\": {},\n  \"clock_skew_bound_ns\": {},\n  \"max_exclusion_frames\": {},\n  \"max_readmission_frames\": {},\n  \"max_scrub_frames\": {},\n  \"exclusions\": {},\n  \"readmissions\": {},\n  \"scrubs\": {},\n  \"failsafe_flights\": {},\n  \"vehicles_lost\": {}\n}}\n",
            c.n, c.profile, c.seeds.start, c.seeds.end, s.flights, s.faults, hours, s.wall_seconds, c.jobs,
            s.flights as f64 / s.wall_seconds, s.events, s.violations.len(), first, rule,
            s.max.max_error_rad / DEG, s.max.max_skew_ns, SKEW_BOUND, s.max.max_exclusion_frames,
            s.max.max_readmit_frames, s.max.max_scrub_frames, s.exclusions, s.readmissions, s.scrubs,
            s.failsafe_flights, s.flights - s.survived
        );
        std::fs::write(path, json).map_err(|e| format!("{path}: {e}"))?;
    }
    Ok(s.violations.is_empty())
}

fn cmd_design(args: &Args) -> Result<bool, String> {
    let d = design();
    if args.flag("--emit") {
        let path = "crates/fcc-core/src/gains.rs";
        std::fs::write(path, d.emit()).map_err(|e| format!("{path}: {e} (run from the workspace root)"))?;
        println!("wrote {path}");
    }
    let mode = unstable_mode(&VEHICLE);
    println!("unstable pole {:.3} rad/s, time to double {:.3} s", mode.lambda, std::f64::consts::LN_2 / mode.lambda);
    println!("LQR gain K [theta_err, q, delta, integral] = {:.4?}", d.k.d);
    println!("Kalman gain L (rows theta, q, delta, b) = {:.4?}", d.l.d);
    println!(
        "recoverable region of the unstable mode with full authority: |z| < {:.2} deg",
        mode.recoverable(VEHICLE.delta_max) / DEG
    );
    let flights: Vec<_> = (0..200).map(|seed| fcc_sim::single::fly(seed, 1000, true, None, &mode.w)).collect();
    let worst = |f: fn(&fcc_sim::single::Flight) -> f64| flights.iter().map(f).fold(0.0, f64::max) / DEG;
    println!(
        "200 windy single-string flights: worst attitude error {:.2} deg, worst deflection {:.2} deg of {:.0}, all stable: {}",
        worst(|f| f.max_err),
        worst(|f| f.max_delta),
        VEHICLE.delta_max / DEG,
        flights.iter().all(|f| f.recovered)
    );
    Ok(true)
}
