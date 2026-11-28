# Results

Raw output of `scripts/run_experiments.sh` on the code in this repository.
Nothing here is edited by hand; the tables in the top-level README and in
`docs/` are copied from these files.

| File | Produced by | What |
|---|---|---|
| `campaign_triplex.{txt,json}` | `fcc-sim campaign --n 3` | fault-injected flights inside the hypothesis, three replicas |
| `campaign_quad.{txt,json}` | `fcc-sim campaign --n 4` | the same, four replicas |
| `byzantine.{txt,json}` | `fcc-sim byzantine` | one Byzantine replica, three versus four replicas on the same seeds, with a shrunk counterexample |
| `chaos_triplex.{txt,json}`, `chaos_quad.{txt,json}` | `fcc-sim campaign --profile chaos` | overlapping faults outside the hypothesis, detect-only checks |
| `exhaustive.txt` | `fcc-sim exhaustive` | bounded-exhaustive enumeration |
| `outage.{txt,csv}` | `fcc-sim outage` | control-outage tolerance, analysis against simulation |
| `mutation_check.{md,json}` | `scripts/mutation_check.py` | ten planted bugs |
| `embedded_size.txt` | `scripts/embedded_size.sh` | section sizes of the Cortex-M4F image |
| `bench.txt` | `cargo bench -p fcc-core` | criterion timings |
| `soak_triplex.txt`, `soak_quad.txt` | `cargo run --release -p fcc-node --example soak` | fault-free soak of the UDP runtime |
| `jitter.txt` | `cargo run --release -p fcc-node --example jitter` | wake-up latency of this machine |
| `design.txt` | `fcc-sim design` | control design summary and nominal closed-loop performance |
