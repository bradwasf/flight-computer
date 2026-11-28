use fcc_core::{Members, Mode};
use fcc_sim::campaign::{run_campaign, run_caught, strictness, Campaign};
use fcc_sim::check::{Rule, Strictness};
use fcc_sim::faults::{format_schedule, generate, parse_schedule, Kind, Profile};
use fcc_sim::shrink::shrink;
use fcc_sim::sim::{run, Params, SKEW_BOUND};

fn strict(n: u8, seed: u64) -> Params {
    Params::new(n, seed, Strictness::Hypothesis)
}

fn campaign(n: u8, profile: Profile, seeds: std::ops::Range<u64>, jobs: usize) -> Campaign {
    Campaign { n, frames: 1000, profile, strictness: None, seeds, jobs, stop_after: usize::MAX }
}

#[test]
fn fault_free_flights_hold_every_invariant() {
    for n in [3, 4] {
        for seed in 0..20 {
            let o = run(&strict(n, seed), &[]);
            assert_eq!(o.violation, None, "n={n} seed={seed}");
            assert_eq!(o.stats.frames_applied, 1000);
            assert!(o.stats.max_skew_ns <= SKEW_BOUND);
            assert!(o.stats.max_error_rad.to_degrees() < 1.5);
        }
    }
}

#[test]
fn same_seed_same_flight_bit_for_bit() {
    for (n, profile) in
        [(3, Profile::Hypothesis), (4, Profile::Hypothesis), (4, Profile::Byzantine), (3, Profile::Chaos)]
    {
        for seed in 0..25 {
            let faults = generate(seed, n, 1000, profile);
            let p = Params::new(n, seed, strictness(profile));
            let (a, b) = (run(&p, &faults), run(&p, &faults));
            assert_eq!((a.trace_hash, a.events, &a.violation), (b.trace_hash, b.events, &b.violation));
            let other = run(&Params::new(n, seed + 1000, strictness(profile)), &faults);
            assert_ne!(a.trace_hash, other.trace_hash, "different seeds must differ");
        }
    }
}

#[test]
fn campaign_results_do_not_depend_on_the_number_of_workers() {
    let one = run_campaign(&campaign(4, Profile::Chaos, 0..120, 1));
    let four = run_campaign(&campaign(4, Profile::Chaos, 0..120, 4));
    assert_eq!((one.flights, one.events, one.frames_applied), (four.flights, four.events, four.frames_applied));
    assert_eq!(one.violations, four.violations);
    assert_eq!(
        (one.max.max_skew_ns, one.failsafe_flights, one.survived),
        (four.max.max_skew_ns, four.failsafe_flights, four.survived)
    );
}

#[test]
fn no_violation_inside_the_fault_hypothesis() {
    for n in [3, 4] {
        let s = run_campaign(&campaign(n, Profile::Hypothesis, 0..400, 4));
        assert_eq!(s.violations, vec![], "n={n}");
        assert!(s.exclusions > 300 && s.readmissions > 300 && s.scrubs > 10, "campaign must exercise the mechanisms");
    }
}

#[test]
fn three_replicas_cannot_tolerate_a_byzantine_fault_but_four_can() {
    let three = run_campaign(&campaign(3, Profile::Byzantine, 0..150, 4));
    let four = run_campaign(&campaign(4, Profile::Byzantine, 0..150, 4));
    assert!(three.violations.len() > 100, "only {} of 150 triplex flights failed", three.violations.len());
    assert_eq!(four.violations, vec![]);
}

#[test]
fn outside_the_hypothesis_nothing_panics_and_no_wrong_command_goes_undetected() {
    for n in [3, 4] {
        let s = run_campaign(&campaign(n, Profile::Chaos, 0..400, 4));
        assert_eq!(s.violations, vec![], "n={n}");
        assert!(s.failsafe_flights > 0, "chaos must exercise the fail-safe path");
    }
}

#[test]
fn regressions_from_the_bug_log() {
    let cases: [(u8, u64, &str); 12] = [
        (3, 16, "crash(0)@1083000+0:r2#2206544685;restart(0)@2671000+2132000:r1#4191124508;restart(0)@7119000+2451000:r1#3857210604"),
        (3, 3, "rxreorder(10)@1420000+292000:r1#2211382819;stuck(0)@2644000+1880000:r0#2563950278;txdup(10)@5943000+126000:r0#959537662"),
        (3, 20, "rxreorder(100)@559000+2480000:r0#56694607;babble(4)@4982000+309000:r0#1039200233"),
        (3, 70, "rxdelay(300)@1300000+1315000:r0#3206053283;rxreorder(10)@5260000+1481000:r1#1994026556;txdup(50)@8241000+328000:r0#3079316778;hang(0)@11235000+58000:r0#369629051"),
        (3, 630, "txcorrupt(100)@824000+1024000:r0#978450420;txcorrupt(10)@4261000+1798000:r2#2029254417;rxloss(10)@7555000+1444000:r0#2788025537;babble(4)@11475000+2315000:r0#838683144;hang(0)@16222000+1101000:r0#167466511"),
        (3, 238, "babble(20)@634000+836000:r0#2259901082;crash(0)@2947000+0:r0#3028145792;slow(1500)@5218000+520000:r2#2036989495;restart(0)@7368000+740000:r2#366337063;slow(30000)@9534000+1964000:r1#3785595769"),
        (3, 2392, "rxcorrupt(100)@572000+1472000:r1#1711619368;seu(194)@4213000+0:r0#231131324;rxcorrupt(10)@5287000+475000:r0#2608831798;restart(0)@8275000+1642000:r0#1458739211"),
        (3, 2358, "rxdelay(300)@596000+314000:r0#1890863702;crash(0)@1851000+0:r0#3826212572;slow(30000)@3830000+53000:r2#4245549927;hang(0)@4831000+2032000:r1#4165368880;restart(0)@8758000+1267000:r1#1058954660"),
        (3, 18702, "txloss(50)@453000+1375000:r2#2985217606;wrongout(-1000)@3314000+1770000:r1#2091637454;stuck(0)@7470000+2134000:r2#1682666900;txdelay(500)@10811000+1497000:r0#3239705298;restart(0)@14103000+2386000:r1#1140164878"),
        (3, 1471, "rxdelay(3000)@627000+1985000:r2#1683255437"),
        (3, 4072, "rxdelay(3000)@312000+1462000:r0#2139916491"),
        (4, 2, "restart(0)@802000+1762000:r2#2220379691;crash(0)@4503000+0:r1#2316991315;wrongout(1000)@6958000+2165000:r2#3961397709;rxcorrupt(50)@10436000+1982000:r2#3244741670;txdelay(2500)@13679000+700000:r2#3854485583;rxcorrupt(50)@16190000+1277000:r0#3169077155"),
    ];
    for (n, seed, schedule) in cases {
        let o = run(&strict(n, seed), &parse_schedule(schedule).unwrap());
        assert_eq!(o.violation, None, "n={n} seed={seed}");
    }
}

#[test]
fn shrinking_isolates_the_one_fault_that_matters() {
    let schedule = "restart(0)@400000+300000:r0#1;rxloss(50)@2600000+400000:r1#2;\
                    byzantine(0)@5200000+900000:r2#7;seu(40)@9000000+0:r0#4;hang(0)@11000000+500000:r1#5";
    let faults = parse_schedule(schedule).unwrap();
    let p = strict(3, 11);
    let rule = run(&p, &faults).violation.expect("a Byzantine replica must break three replicas").rule;
    assert_eq!(rule, Rule::Agreement);
    let minimal = shrink(&p, &faults, |o| o.violation.as_ref().is_some_and(|v| v.rule == rule));
    assert_eq!(minimal.len(), 1, "shrunk to {}", format_schedule(&minimal));
    assert_eq!(minimal[0].kind, Kind::Byzantine);
    assert!(minimal[0].dur <= 900_000_000);
    assert!(run(&p, &minimal).violation.is_some());
    assert_eq!(run(&p, &[]).violation, None, "1-minimal: removing the last fault removes the failure");
    assert_eq!(run(&strict(4, 11), &minimal).violation, None);
}

#[test]
fn simultaneous_transients_on_two_replicas_are_ridden_through() {
    let cases = [
        (4, "crash(0)@1000000+0:r2#1;hang(0)@3000000+30000:r1#2;hang(0)@3000000+30000:r3#3"),
        (3, "hang(0)@3000000+30000:r1#2;hang(0)@3000000+30000:r2#3"),
        (4, "seu(150)@3000000+0:r0#1;seu(27)@3000000+0:r3#2"),
        (3, "hang(0)@3000000+45000:r0#1;hang(0)@3000000+45000:r1#2;hang(0)@3000000+45000:r2#3"),
    ];
    for (n, schedule) in cases {
        let o = run(&Params::new(n, 5, Strictness::DetectOnly), &parse_schedule(schedule).unwrap());
        assert_eq!(o.violation, None, "{schedule}");
        assert!(o.converged && o.survived, "{schedule}: converged {} survived {}", o.converged, o.survived);
        assert!(o.stats.max_error_rad.to_degrees() < 3.0, "{schedule}");
    }
}

#[test]
fn cold_start_forms_a_membership_despite_drift_and_jitter() {
    for n in [3u8, 4] {
        for seed in 0..10 {
            let mut p = Params::new(n, seed, Strictness::DetectOnly);
            p.cold_start = true;
            p.frames = 250;
            let o = run_caught(&p, &[]);
            assert_eq!(o.violation, None);
            assert_eq!(o.voter_members, Members::all(n), "n={n} seed={seed}");
            let modes = &o.final_modes[..n as usize];
            assert!(modes.iter().all(|m| *m == Some(Mode::Active)), "n={n} seed={seed}: {modes:?}");
            assert!(o.survived && o.stats.frames_applied > 150);
        }
    }
}

#[test]
fn the_skew_bound_is_the_welch_lynch_bound() {
    assert_eq!(SKEW_BOUND, 488_000);
}
