# Deterministic simulation testing

The protocol in `fcc-core` was not debugged on hardware or with unit tests.
It was debugged by flying it, hundreds of thousands of times, inside a
simulator that controls time, the network, the clocks, the sensors and the
faults, and that can replay any flight exactly from one integer. This is the
approach FoundationDB and TigerBeetle made well known for distributed
databases; here the system under test is a redundant flight computer and
the "database" is a rocket's attitude.

Why it finds bugs that unit tests cannot: every bug in
[`bugs-found.md`](bugs-found.md) is an *interaction* (a receive delay that
corrupts a clock that shifts a transmission onto a deadline that two
receivers judge differently). Nobody writes that unit test, because nobody
knows the interaction exists until a random schedule produces it. And once
a seed produces it, it produces it every time, with a debugger attached if
need be.

## Architecture

```mermaid
flowchart TB
    seed(["seed (u64)"]) --> streams["independent PRNG streams:<br/>each link, each sensor, wind, clocks,<br/>fault schedule, each fault"]
    streams --> gen["fault schedule generator<br/>hypothesis / byzantine / chaos"]
    gen --> sched[("fault schedule<br/>printable, parsable, shrinkable")]
    subgraph world ["single-threaded event loop in virtual time"]
        q[["event queue ordered by (time, sequence)"]]
        clocks["drifting clocks, wake-up jitter"]
        net["network: delay, loss, duplication,<br/>reordering, corruption, partitions"]
        inj["fault injector"]
        plant["vehicle, wind, redundant sensors"]
        voter["actuator voter (fcc-core)"]
        r["replicas (fcc-core):<br/>the code under test, unmodified"]
    end
    sched --> inj
    streams --> world
    r -->|reports| chk["checker + fault-free oracle"]
    voter -->|applied commands| chk
    plant --> chk
    chk --> verdict{"violation?"}
    verdict -->|yes| repro["one-line reproduction command<br/>+ delta-debugging shrinker"]
    verdict -->|no| stats["statistics"]
```

One flight (`crates/fcc-sim/src/sim.rs`, `run`) is a discrete-event
simulation: a priority queue of events ordered by `(virtual time, sequence
number)`. Events are replica wake-ups, datagram deliveries, voter deadlines,
fault onsets and ends. The replicas and the voter are the real `fcc-core`
code; they see only what the event loop hands them: a clock reading and
bytes.

The world model:

| Element | Model |
|---|---|
| Clocks | per replica: `hw(t) = base + t (1 + drift)`, drift within +/-100 ppm, 0 to 100 us initial offset; a reboot restarts the clock from (almost) zero |
| Scheduler | a replica wakes 0 to 20 us after the time it asked for |
| Links | point-to-point, per-message delay uniform in 50 to 250 us, independent stream per link |
| Sensors | one per replica: truth + constant bias + bounded noise, sampled at the replica's own sampling instant |
| Vehicle | section 2 of `design.md`, RK4 at 1 ms, integrated lazily to each event's time |
| Actuator | holds the last command the voter applied |

## How determinism is guaranteed

By construction:

* **No wall clock.** Time is a `u64` of nanoseconds advanced by the event
  loop. (`std::time` appears only around a whole campaign, to report
  throughput.)
* **No threads inside a flight.** Campaigns run many flights on worker
  threads; each flight is single-threaded and shares nothing.
* **No iteration order that depends on addresses or hashing.** There is no
  `HashMap` in the simulator or the core. The event queue breaks ties by a
  sequence number.
* **One seed.** All randomness comes from xoshiro256\*\* streams derived
  from the seed (`crates/fcc-sim/src/rng.rs`, implemented locally so that a
  dependency upgrade can never change what a seed means, with a reference
  vector pinned by a test).
* **No transcendental functions on the simulation path.** Noise is a sum of
  uniforms, the gust is a polynomial, the vehicle is integrated with `+ - *
  /` only, and Rust does not contract floating point into FMA. So a seed
  means the same flight on every IEEE-754 platform, not just on this
  machine. (Not verified on a second architecture: I only have this one.)
* **The code under test is sans-I/O.** `fcc-core` cannot read a clock or a
  socket even by accident: it is `no_std` and has no dependencies.

And tested (`crates/fcc-sim/tests/simulation.rs`):

* the same seed and schedule give the same *trace hash* (a hash over every
  event processed, every report and the vehicle state at every command) for
  25 seeds in each of four configurations, and a different seed gives a
  different hash;
* a campaign's results are identical with 1 and with 4 worker threads.

## Fault injection

A fault schedule is a list of `kind(param)@start_us+dur_us:rNODE#salt`
(`crates/fcc-sim/src/faults.rs`). It prints, parses back, and together with
the seed determines the flight. The 25 fault kinds and their classes are
listed in `design.md` section 4. Mechanically:

| Faults | How they are injected |
|---|---|
| `crash`, `restart` | the replica object is dropped; on restart a fresh one is created with an empty memory and a reset clock |
| `hang` | no wake-ups and no receptions for the duration; memory and clock intact |
| `slow` | every wake-up is late by a random amount up to the parameter |
| `seu` | one bit of the replica's 240-bit replicated state is flipped |
| sensor faults | applied where the sample is taken |
| `rx*` | applied to each datagram on arrival at the node |
| `tx*` | applied once per broadcast, identically for every receiver |
| `link*` | applied independently per copy of a broadcast |
| `partition`, `split` | datagrams across the cut are dropped |
| `wrongout` | the command in every `Output` is altered, the same for all receivers, with a valid checksum |
| `babble` | junk datagrams (garbage, fake inputs, fake outputs with valid checksums) broadcast up to 40 times per frame |
| `byzantine` | every copy of every message may be delivered, dropped, delayed, altered field by field with a valid checksum, duplicated in two versions, or sent under a forged source. Styles: random; a consistent two-faced sensor (high to some peers, low to others); a two-faced clock that stays inside the peers' precision window |

Each fault draws from its own stream, keyed by its own salt and onset
rather than by its position in the schedule; environment streams (links,
sensors, wind) do not depend on the schedule at all. So deleting one fault
leaves the others behaving as before, which is what makes shrinking work.

Three schedule profiles:

* `hypothesis`: one to six faults per 20 s flight, one faulty replica at a
  time, each fault of a class the current membership tolerates (a permanent
  crash reduces the membership and with it the class allowed next), at
  least 0.9 s of quiet after each fault. A unit test checks that generated
  schedules obey this.
* `byzantine`: the same, with Byzantine faults only, whatever the number of
  replicas.
* `chaos`: two to four faults of any kind on any replicas at any time,
  overlapping freely.

## The checker and the oracle

`crates/fcc-sim/src/check.rs`. The checker knows what the protocol cannot:
which replicas the schedule has touched.

* A replica is **impaired** from the onset of a fault until the fault is
  over and the replica has demonstrably **recovered**: at least 5 frames
  after the fault ended, it is an active member whose full state equals the
  oracle's and whose clock is within the skew bound of every healthy clock.
  Everything else is **healthy**. (Both qualifications, the 5 frames and
  the clock, were added because the simulator showed the naive definition
  to be wrong: bugs 2 and 10.)
* The **oracle** is a second copy of the replicated state machine that no
  fault ever touches. Each frame it is stepped with the input vector the
  first healthy replica agreed on, and from then on everything is compared
  against it: every other healthy replica's inputs, voted values, command,
  *entire state byte for byte* (not just the hash, which is itself code
  under test), and the command the actuator voter applies.
* The inputs themselves are checked for **validity**: the voted value must
  lie within the range of the readings actually taken that frame by
  fault-free sensors. Together with the envelope check on the simulated
  vehicle this closes the loop: agreed inputs are sane, the command is the
  one a fault-free computer derives from them, and the vehicle flies.

The invariants are listed in `design.md` section 9. Outside the hypothesis
(`chaos`) only "detect or be right" is asserted (`design.md` section 8), and
recovery is reported as a statistic.

A violation prints the rule, the frame, the evidence, and a command that
reproduces it:

```text
VIOLATION Agreement at frame 25: replica 1 computed ... ; oracle has ...
reproduce: cargo run --release -p fcc-sim -- run --n 3 --seed 0 --profile byzantine --faults 'byzantine(0)@483000+20000:r2#4269788619'
```

`--log A..B` prints every replica report and voter event in a frame range;
that and the reproduction command were the whole debugging workflow.

## Shrinking

`fcc-sim run ... --shrink` (`crates/fcc-sim/src/shrink.rs`) applies delta
debugging (Zeller and Hildebrandt's `ddmin`) to the fault list: try halves,
then complements, at increasing granularity, keeping any subset that still
fails in the same way, until removing any single fault makes the failure
disappear. It then halves the duration of each surviving fault while the
failure persists. A test plants one Byzantine fault among four benign ones
on three replicas and checks that exactly that fault survives.

## Bounded-exhaustive mode

Random sampling can miss a corner forever; enumeration cannot, within its
bounds. `fcc-sim exhaustive` flies **every** schedule on a grid:

* depth 1: every fault kind the hypothesis allows x every replica x every
  millisecond of a frame as onset x several parameters x three durations;
* depth 2: every ordered pair of faults from a coarser grid, on every pair
  of replicas, the second striking after the first has been recovered from.

Three replicas: 15,660 schedules. Four replicas: 33,264 schedules.
Violations: 0.

## Does the test system have teeth? The mutation check

A simulator that reports zero violations is only as convincing as its
ability to report some. `scripts/mutation_check.py` plants ten deliberate
protocol bugs, one at a time (cargo features `mut_*` in `fcc-core`),
rebuilds, and runs the ordinary campaign until the first violation.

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

Read "caught at seed N" as: flights 0 to N-1 passed and flight N exposed
the bug. The two survivors are worth more than a clean sweep would be:

* **State from a single peer.** Inside the single-fault hypothesis the only
  replica that ever installs state is the faulty one, and everyone it can
  receive state from is healthy. The majority rule is defense in depth
  against a *second* fault during re-integration, which the hypothesis
  excludes by definition, so no in-hypothesis campaign can observe its
  absence. I did not find an honest way to make the simulator catch this
  mutant without widening the hypothesis, so it stays reported as missed.
* **Plain average for clock synchronization.** The first run of this check
  showed that the simulator's Byzantine model only told gross timing lies,
  which the precision window discards before the vote. I added a two-faced
  clock that stays inside the window. The mutant still survives, for a
  better reason: with lies limited to the 1 ms window and corrections
  limited to 0.15 ms per frame, a plain average holds the skew near 0.3 ms,
  inside the 488 us bound. The other two mechanisms make the third one's
  bug invisible at these settings. The fault-tolerant midpoint is what the
  theory requires; this simulator, with this bound, cannot tell the
  difference.

Preparing this check also improved the checker. The checker used to compare
replica state with the oracle through the state hash, which is itself code
under test: a hash that skips a field (`mut_hash_skips_integrator`) would
have hidden its own bug. The checker now compares the full state byte for
byte, and that mutant is caught as a scrub that never completes.

## Throughput

| | 3 replicas | 4 replicas |
|---|---|---|
| flights | 1,000,000 | 1,000,000 |
| events | 26.7 billion | 58.2 billion |
| wall time, 5 workers | 9 min 02 s | 18 min 51 s |
| flights per second | 1,844 | 884 |
| speed-up over real time, per worker | 7,375 x | 3,536 x |

Measured on an Apple M5 Pro while other heavy jobs were running on the same
machine, so these are lower bounds. A 20 s flight of three replicas is about
27,000 events.

## What is and is not modeled

Modeled: everything in the tables above; message-level behavior of an
asynchronous network with bounded delay in the fault-free case; clock drift
and scheduling jitter; sensor noise, bias and faults; rigid-body vehicle
dynamics with wind; all 25 fault kinds; arbitrary single-replica behavior
at the message level.

Not modeled, and therefore not claimed:

* **Faults of the actuator voter or the vehicle interface.** The voter is
  one fault-free instance.
* **Correlated and common-mode faults** (a shared software bug, a power
  transient hitting all replicas, a sensor design flaw) other than the
  schedules the `chaos` profile happens to draw.
* **Byzantine behavior below the message level.** A marginal signal on a
  wire that two receivers decode differently is represented by its effect
  (different receivers get different datagrams), not by its cause.
* **Memory corruption outside the replicated state.** `seu` flips bits in
  the 240 bits that are hashed and transferred. Flips in the fault counters,
  the clock correction, the receive buffers or the program counter are not
  injected individually; the Byzantine model covers their worst case in
  quad, nothing covers them in triplex.
* **Processing time.** Replicas compute in zero virtual time. The `slow`
  fault moves their wake-ups, which is where a real overrun would show.
* **Start-up faults.** Flights begin with all replicas synchronized at frame
  0, as after a pad start-up. Cold start is tested without faults (ten seeds
  per configuration in the simulator, plus the UDP runtime).
* **Sensor physics.** Sensors are sampled instantaneously; there is no
  anti-alias filter, quantization beyond 1 urad, or latency model.

A simulator's zero is a statement about its model. The honest reading of
"zero violations in two million flights" is: under these fault models and
this timing model, the invariants hold, and ten planted bugs showed that
eight kinds of violation would have been seen.
