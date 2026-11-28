use crate::campaign::run_caught;
use crate::faults::{Fault, Kind, FRAME_NS};
use crate::sim::{Outcome, Params};

pub fn shrink(p: &Params, faults: &[Fault], still_fails: impl Fn(&Outcome) -> bool) -> Vec<Fault> {
    let fails = |candidate: &[Fault]| still_fails(&run_caught(p, candidate));
    if fails(&[]) {
        return Vec::new();
    }
    let mut current = faults.to_vec();
    let mut parts = 2;
    while current.len() >= 2 {
        let chunk = current.len().div_ceil(parts);
        let mut reduced = false;
        for start in (0..current.len()).step_by(chunk) {
            let end = (start + chunk).min(current.len());
            let subset = current[start..end].to_vec();
            let complement: Vec<Fault> = [&current[..start], &current[end..]].concat();
            if fails(&subset) {
                current = subset;
                parts = 2;
                reduced = true;
                break;
            }
            if fails(&complement) {
                current = complement;
                parts = (parts - 1).max(2);
                reduced = true;
                break;
            }
        }
        if !reduced {
            if parts >= current.len() {
                break;
            }
            parts = (parts * 2).min(current.len());
        }
    }
    for i in 0..current.len() {
        while current[i].dur > FRAME_NS && !matches!(current[i].kind, Kind::Crash | Kind::Seu) {
            let mut shorter = current.clone();
            shorter[i].dur = (current[i].dur / 2).max(FRAME_NS);
            if !fails(&shorter) {
                break;
            }
            current = shorter;
        }
    }
    current
}
