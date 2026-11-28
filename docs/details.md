# Fault-tolerant flight computer

![Four replica processes fly an unstable launch vehicle. One is killed with SIGKILL, restarted, another has a bit flipped in its control state, another is cut off the network. The vehicle holds attitude throughout.](demo.gif)

*Four OS processes fly an unstable rocket over UDP. One is `SIGKILL`ed
(voted out 0.08 s later), restarted with no state (a voting member again
after 0.26 s), one gets a bit flipped in its control state (scrubbed from
the majority within 0.04 s), one is cut off the network and reconnected.
The attitude trace never notices. Times are from the event log in this
recording, which has 20 ms resolution.*

A redundant (triplex and quad) flight control computer in Rust, controlling
an aerodynamically unstable launch vehicle whose attitude error doubles
every 0.41 s. The replica is a `no_std`, allocation-free, `unsafe`-free,
sans-I/O state machine: frame sequencer, fault-tolerant clock
synchronization, Byzantine input agreement (OM(1)), exact-match output
voting, fault detection and membership, state scrubbing and re-integration.
Its correctness under crashes, reboots, memory corruption, network faults,
clock drift and Byzantine behavior is established by **deterministic
simulation testing** in the style of FoundationDB and TigerBeetle: the same
code runs in a simulator that owns time, the network and the faults, and
replays any flight from one integer.

## Results

All measured by `scripts/run_experiments.sh`; raw output in [`results/`](../results/).

| | 3 replicas | 4 replicas |
|---|---|---|
| **Fault-injected flights inside the fault hypothesis** | 1,000,000 | 1,000,000 |
| faults injected | 3,447,502 | 3,454,940 |
| simulated flight time | 5,556 h | 5,556 h |
| **invariant violations** | **0** | **0** |
| wall time on 5 cores (flights per second) | 9 min 02 s (1,844/s) | 18 min 51 s (884/s) |
| **One Byzantine replica**, same 100,000 seeds: flights violating an invariant | 91,585 (91.6 %) | **0** |
| ... flights where the actuator voter lost its majority | 90,848 (90.8 %) | 0 |
| Every single-fault schedule on a 1 ms grid, plus every ordered pair on a coarse grid | 15,660 schedules, 0 violations | 33,264 schedules, 0 violations |

Inside the hypothesis (one faulty replica at a time; any fault at all with
four replicas, any fault that shows every peer the same face with three)
**the command applied to the actuator equalled a fault-free oracle's in
every frame of every flight**, healthy replicas held bit-identical state, no
healthy replica was ever excluded, every persistently faulty one was
excluded within 5 frames, and every one that healed was a voting member
again within 19 frames. With three replicas and one Byzantine
replica the same checks fail in 91.6 % of flights; the minimal
counterexample found by the shrinker is a single fault lasting
150 ms ([explained below](#why-three-is-not-enough)).

**Mutation check.** Ten deliberate protocol bugs, planted one at a time
behind feature flags; does the same campaign notice?

| Planted bug | 3 replicas | 4 replicas |
|---|---|---|
| Fault persistence threshold off by one (accuse after 2 faulty frames instead of 3) (`mut_persistence_off_by_one`) | caught at seed 6 (HealthyExcluded) | caught at seed 26 (HealthyExcluded) |
| Codec does not verify the CRC (`mut_skip_crc`) | caught at seed 0 (Agreement) | caught at seed 10 (Continuity) |
| Sensor vote takes the mean instead of the mid-value (`mut_mean_vote`) | caught at seed 1 (Validity) | caught at seed 1 (Validity) |
| State snapshot accepted from a single peer instead of a majority (`mut_state_from_single_peer`) | not caught | not caught |
| One accusation is enough to exclude a member (`mut_single_accuser_excludes`) | caught at seed 2 (HealthyExcluded) | caught at seed 2 (HealthyExcluded) |
| Quad input agreement skips the OM(1) relay vote (`mut_no_relay_majority`) | n/a (no relay round) | caught at seed 0 (Agreement) |
| Actuator voter applies the first command it receives (`mut_voter_first_come`) | caught at seed 1 (Safety) | caught at seed 2 (Safety) |
| Clock sync averages all readings instead of the fault-tolerant midpoint (`mut_clock_plain_average`) | not caught | not caught |
| State hash does not cover the integrator (`mut_hash_skips_integrator`) | caught at seed 3615 (ScrubLiveness) | caught at seed 3445 (ScrubLiveness) |
| Readmission without requiring matching shadow outputs (`mut_admit_without_shadow`) | caught at seed 9 (ExclusionLiveness) | caught at seed 2 (ExclusionLiveness) |

8 of 10 caught, most within ten flights. The two misses are
explained, not hidden, in [`docs/dst.md`](dst.md#does-the-test-system-have-teeth-the-mutation-check).

**Bugs found.** [`docs/bugs-found.md`](bugs-found.md) is the running
log of the 15 real defects found while I was building this: 13 by the
simulator's campaigns, one by the mutation check and one by the live demo
(then reproduced in the simulator). They are in the protocol, in the fault
models, in the checker, and in my own understanding of what three replicas
can promise; each entry has the seed and schedule, the root cause and the
fix.

Also measured: the whole protocol links into **17,372 bytes of flash** on a
Cortex-M4F (`scripts/embedded_size.sh`); one frame of all four replicas
takes **1.7 µs** on a laptop core (`cargo bench -p fcc-core`); wire
messages are 21 to 45 bytes.

![Pitch response through five faults](fault_sequence.png)

## Run it

Needs Rust (stable). `rust-toolchain.toml` pins the toolchain and
components, so `rustup` fetches everything on first use.

```sh
cargo run --release -p fcc-tui -- --n 4                               # the live dashboard above; break things with k r p c h
cargo run --release -p fcc-sim -- campaign --n 4 --seeds 0..20000     # 20,000 fault-injected flights, about a minute
cargo test --workspace --release                                      # 49 tests, including the multi-process SIGKILL test
```

More:

```sh
cargo run --release -p fcc-sim -- byzantine --seeds 0..2000    # 3 versus 4 replicas against a Byzantine replica
cargo run --release -p fcc-sim -- run --n 3 --seed 0 --profile byzantine --shrink   # one failing flight, shrunk
cargo run --release -p fcc-sim -- run --n 4 --seed 7 --log 100..104   # every report of every replica in frames 100 to 104
cargo run --release -p fcc-sim -- exhaustive --n 3             # bounded-exhaustive enumeration
cargo run --release -p fcc-sim -- outage                       # control-outage analysis against simulation
python3 scripts/mutation_check.py                              # the mutation check (rebuilds ten times)
scripts/run_experiments.sh                                     # everything in the table above, about 40 minutes on 5 cores
scripts/embedded_size.sh                                       # build for thumbv7em-none-eabihf and print section sizes
uv run scripts/plot.py                                         # regenerate the figures
vhs scripts/demo.tape                                          # regenerate the GIF (brew install vhs)
```

No Rust yet? On macOS: `brew install rustup`, put
`/opt/homebrew/opt/rustup/bin` on your `PATH`, then
`rustup toolchain install stable`. Elsewhere: <https://rustup.rs>.

## How it works

```mermaid
flowchart LR
    subgraph core ["fcc-core: no_std, no allocator, no unsafe, no I/O"]
        direction TB
        seq["frame sequencer"] --> sync["clock sync<br/>fault-tolerant midpoint"]
        seq --> agree["input agreement<br/>mid-value select / OM(1)"]
        agree --> ctl["control law<br/>Kalman + LQR + integral"]
        ctl --> cmp["output and state-hash<br/>comparison"]
        cmp --> fdi["fault counters, membership,<br/>scrub, re-integration"]
        codec["fixed-size codec + CRC-32"]
        voter["actuator voter"]
    end
    sim["fcc-sim: deterministic simulator<br/>virtual time, drifting clocks, network,<br/>sensors, vehicle, 25 fault models,<br/>oracle + invariants, shrinker"] -->|drives| core
    node["fcc-node: one OS process per replica,<br/>UDP sockets, monotonic clock"] -->|drives| core
    tui["fcc-tui: live dashboard<br/>and chaos keys"] --> node
```

Every 20 ms frame, on each replica's own (synchronized) clock:

1. **Sample and exchange.** Each replica broadcasts its sensor reading. The
   arrival times double as clock readings; a Welch-Lynch fault-tolerant
   midpoint keeps the clocks within a bound (488 µs in the simulated
   environment; measured worst case 350 µs).
2. **Agree on inputs.** Three replicas: mid-value select, which masks one
   wrong-but-consistent value. Four replicas: one relay round and a majority
   over receptions (Oral Messages, OM(1)), so healthy replicas hold
   *bit-identical* input vectors even if one replica tells each peer
   something different.
3. **Compute.** Identical inputs and identical state give bit-identical
   commands (the control law avoids every floating-point operation that
   could differ between platforms). Each replica sends its command and a
   hash of its state to its peers and to the actuator.
4. **Vote at the actuator.** The actuator-side voter applies the command as
   soon as a majority has sent exactly the same one. The last vote is at the
   effector because anything voted earlier can still be corrupted on its
   way there.
5. **Compare and reconfigure.** A replica outvoted on command or state hash
   scrubs its state from a snapshot that a majority sent identically (a bit
   flip costs it two frames, not its membership). Persistent faults fill a
   leaky bucket; a replica is excluded only when a majority of the others
   accuse it in the same frame, so one faulty replica cannot evict a healthy
   one. A rebooted replica resynchronizes its clock, receives
   majority-agreed state, shadows for five matching frames and is voted back
   in.

The design document derives, from the unstable pole and the actuator limit,
how long the vehicle survives without valid commands (0.52 s from the worst
nominal state; analysis and simulation agree to within two frames), which
is what makes "mask single faults with zero outage" the requirement rather
than "detect and recover".

### Why three is not enough

The shrinker's minimal counterexample is one fault lasting 150 ms:

```sh
cargo run --release -p fcc-sim -- run --n 3 --seed 0 --profile byzantine --faults 'byzantine(0)@483000+150250:r2#4269788619'
```

Replica 2 starts telling its two peers slightly different things; the first
lie is a sensor reading that differs by one micro-radian between them. Each
healthy replica votes over three plausible numbers, but not the same three,
so they no longer hold the same inputs, and nothing either of them received
was invalid. Two frames later healthy replica 0 finds itself outvoted (the
liar sided with replica 1) and dutifully scrubs its state. A frame after
that the actuator sees no majority and holds its last command. Two frames
later replica 1 and the liar exclude replica 0, then the liar is excluded
too, and the actuator goes three more frames without a command until the
voter accepts the lone survivor. All of this within 150 ms of one replica
misbehaving, and no replica ever saw a malformed message. (Run it with
`--profile chaos --log 24..34` to watch; the vehicle survives this one.)

With four replicas the relay round lets every healthy replica see what the
others were told, and the same seed and schedule fly clean. That is the
`3f + 1` bound of Pease, Shostak and Lamport, reproduced rather than cited.
Over 100,000 seeds the three-replica system lost its actuator majority in
90.8 % of flights and the vehicle in 891; the four-replica system in none.

## Documentation

* [`docs/design.md`](design.md): fault hypothesis, frame timing,
  protocol, why three replicas tolerate a symmetric fault but not a
  Byzantine one, degraded modes and fail-safe policy, the control-outage
  analysis, what is and is not guaranteed outside the hypothesis.
* [`docs/dst.md`](dst.md): simulator architecture, how determinism is
  guaranteed and tested, fault models, the oracle, shrinking, the mutation
  check, what is not modeled.
* [`docs/bugs-found.md`](bugs-found.md): the bugs.

## Repository

| Crate | What | Lines |
|---|---|---|
| `crates/fcc-core` | the replica, control law, codec and actuator voter. `#![no_std]`, `#![forbid(unsafe_code)]`, zero dependencies | 2,229 |
| `crates/fcc-sim` | deterministic simulator, fault models, checker, shrinker, experiments, control design. Zero dependencies | 3,331 |
| `crates/fcc-node` | the UDP runtime: `fcc-replica`, `fcc-plant`, a cluster supervisor, the SIGKILL integration test | 577 |
| `crates/fcc-tui` | terminal dashboard (ratatui) | 325 |
| `crates/fcc-embedded` | bare-metal harness used only to measure flash size | 62 |

## References

* L. Lamport, R. Shostak, M. Pease, "The Byzantine Generals Problem", ACM
  TOPLAS 4(3), 1982. M. Pease, R. Shostak, L. Lamport, "Reaching Agreement
  in the Presence of Faults", JACM 27(2), 1980.
* J. Lundelius Welch, N. Lynch, "A New Fault-Tolerant Algorithm for Clock
  Synchronization", Information and Computation 77(1), 1988.
* K. Driscoll, B. Hall, H. Sivencrona, P. Zumsteg, "Byzantine Fault
  Tolerance, from Theory to Reality", SAFECOMP 2003.
* H. Kopetz, *Real-Time Systems: Design Principles for Distributed Embedded
  Applications*, Springer, 2nd ed. 2011 (time-triggered architecture,
  membership, fail-silence).
* J. Wensley et al., "SIFT: Design and Analysis of a Fault-Tolerant Computer
  for Aircraft Control", Proc. IEEE 66(10), 1978. A. Hopkins, T. B. Smith,
  J. Lala, "FTMP: A Highly Reliable Fault-Tolerant Multiprocessor for
  Aircraft", same issue.
* J. R. Sklaroff, "Redundancy Management Technique for Space Shuttle
  Computers", IBM J. Res. Dev. 20(1), 1976. Y. C. Yeh, "Triple-Triple
  Redundant 777 Primary Flight Computer", IEEE Aerospace Applications
  Conference, 1996.
* A. L. Greensite, *Analysis and Design of Space Vehicle Flight Control
  Systems*, Spartan Books, 1970. B. Wie, *Space Vehicle Dynamics and
  Control*, AIAA, 2nd ed. 2008.
* J. Zhou et al., "FoundationDB: A Distributed Unbundled Transactional Key
  Value Store", SIGMOD 2021 (simulation testing); W. Wilson, "Testing
  Distributed Systems w/ Deterministic Simulation", Strange Loop 2014;
  TigerBeetle, "VOPR" simulator documentation.
* A. Zeller, R. Hildebrandt, "Simplifying and Isolating Failure-Inducing
  Input", IEEE TSE 28(2), 2002.
* P. Koopman, "32-Bit Cyclic Redundancy Codes for Internet Applications",
  DSN 2002.

MIT license.
