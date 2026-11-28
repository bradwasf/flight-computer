use fcc_core::{Members, Mode};
use fcc_node::cluster::{Cluster, Programs};
use fcc_node::telemetry::Telemetry;
use std::path::Path;
use std::time::{Duration, Instant};

#[derive(Default)]
struct Observed {
    plant_members: Members,
    max_error_deg: f64,
    modes: [Option<Mode>; 4],
    views: [Members; 4],
    failsafes: u32,
    plant_lines: u32,
}

impl Observed {
    fn absorb(&mut self, cluster: &Cluster, track_error: bool) {
        match cluster.next_telemetry() {
            Some(Telemetry::Plant(p)) => {
                self.plant_members = p.members;
                self.failsafes = p.failsafes;
                self.plant_lines += 1;
                if track_error {
                    self.max_error_deg = self.max_error_deg.max((p.theta_deg - p.ref_deg).abs());
                }
            }
            Some(Telemetry::Replica(r)) => {
                self.modes[r.id as usize] = Some(r.mode);
                self.views[r.id as usize] = r.members;
            }
            None => {}
        }
    }
}

fn wait_for(cluster: &Cluster, seen: &mut Observed, timeout: Duration, what: &str, done: impl Fn(&Observed) -> bool) {
    let started = Instant::now();
    while !done(seen) {
        assert!(
            started.elapsed() < timeout,
            "timed out waiting for {what}: plant members {:#06b}, modes {:?}",
            seen.plant_members.0,
            seen.modes
        );
        seen.absorb(cluster, true);
    }
}

fn fly(cluster: &Cluster, seen: &mut Observed, duration: Duration) {
    let started = Instant::now();
    while started.elapsed() < duration {
        seen.absorb(cluster, true);
    }
}

#[test]
fn sigkilled_replica_is_voted_out_and_a_fresh_process_is_readmitted() {
    let base = 20_000 + (std::process::id() % 20_000) as u16;
    let bin_dir = Path::new(env!("CARGO_BIN_EXE_fcc-replica")).parent().expect("bin dir");
    let mut cluster = Cluster::launch(3, base, Programs::in_dir(bin_dir)).expect("launch cluster");
    let mut seen = Observed::default();
    let all = Members::all(3);
    let all_active = |s: &Observed| s.plant_members == all && s.modes[..3].iter().all(|m| *m == Some(Mode::Active));

    wait_for(&cluster, &mut seen, Duration::from_secs(20), "the membership to form", all_active);
    seen.max_error_deg = 0.0;
    fly(&cluster, &mut seen, Duration::from_secs(3));

    cluster.kill(1).expect("kill");
    let survivors = Members(0b101);
    wait_for(&cluster, &mut seen, Duration::from_secs(3), "the dead replica to be voted out", |s| {
        s.plant_members == survivors && s.views[0] == survivors && s.views[2] == survivors
    });
    fly(&cluster, &mut seen, Duration::from_secs(2));
    assert_eq!(seen.plant_members, survivors);

    seen.modes[1] = None;
    cluster.restart(1).expect("restart");
    wait_for(&cluster, &mut seen, Duration::from_secs(10), "the new process to be readmitted", all_active);
    fly(&cluster, &mut seen, Duration::from_secs(3));

    assert!(all_active(&seen), "membership did not stay full after re-integration");
    assert!(seen.plant_lines > 400, "plant telemetry stalled");
    assert!(seen.max_error_deg < 2.0, "attitude error reached {:.2} deg", seen.max_error_deg);
    eprintln!(
        "max attitude error {:.3} deg over {} plant samples, fail-safe episodes {}",
        seen.max_error_deg, seen.plant_lines, seen.failsafes
    );
}
