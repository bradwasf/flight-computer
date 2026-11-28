use fcc_core::Members;
use fcc_node::cluster::{Cluster, Programs};
use fcc_node::telemetry::{ReplicaTelemetry, Telemetry};
use std::time::{Duration, Instant};

fn main() -> std::io::Result<()> {
    let n: u8 = fcc_node::arg("--n", 3);
    let seconds: u64 = fcc_node::arg("--seconds", 30);
    let dir = std::env::current_exe()?.parent().and_then(|p| p.parent()).expect("target dir").to_path_buf();
    let cluster = Cluster::launch(n, fcc_node::arg("--base-port", 46000), Programs::in_dir(&dir))?;

    let mut latest: Vec<Option<ReplicaTelemetry>> = vec![None; n as usize];
    let (mut formed_at, mut failsafes_at_formation, mut failsafes, mut frames) = (None, 0, 0, (0, 0));
    let (mut max_error, mut membership_changes, mut members) = (0.0f64, 0, Members::EMPTY);
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(seconds) {
        match cluster.next_telemetry() {
            Some(Telemetry::Replica(r)) => {
                let id = r.id as usize;
                latest[id] = Some(r);
            }
            Some(Telemetry::Plant(p)) => {
                if p.members != members {
                    members = p.members;
                    membership_changes += formed_at.is_some() as u32;
                }
                failsafes = p.failsafes;
                if formed_at.is_none() && p.members == Members::all(n) {
                    formed_at = Some(started.elapsed());
                    failsafes_at_formation = p.failsafes;
                    frames.0 = p.frame;
                }
                if formed_at.is_some() {
                    max_error = max_error.max((p.theta_deg - p.ref_deg).abs());
                    frames.1 = p.frame;
                }
            }
            None => {}
        }
    }
    println!("{n} replica processes + plant on loopback UDP, {seconds} s");
    match formed_at {
        Some(t) => println!("full membership formed from cold start after {:.2} s", t.as_secs_f64()),
        None => println!("membership never became full"),
    }
    println!(
        "after formation: {} frames commanded, max attitude error {max_error:.3} deg, voter membership changes {}, fail-safe episodes {}",
        frames.1 - frames.0,
        membership_changes,
        failsafes - failsafes_at_formation
    );
    for r in latest.iter().flatten() {
        println!(
            "  replica {}: {:?}, frame overruns {}, state scrubs {}, datagrams rejected {}",
            r.id, r.mode, r.overruns, r.scrubs, r.rejected
        );
    }
    Ok(())
}
