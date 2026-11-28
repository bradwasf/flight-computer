# Bugs the simulator found

A running log, kept from the first day the simulator could inject a fault.
Every entry is a real defect that existed in this repository at the time: in
the protocol, in the checker, in the fault model, or in my own understanding
of what the fault hypothesis could promise. Entries are in the order they
were found. Nothing here is reconstructed after the fact.

Seeds and schedules refer to the code *as it was when the bug was found*;
the fault generator and the protocol have changed since, so an old seed does
not necessarily draw the same schedule today. Where a bug has a regression
test, the test pins the schedule explicitly.

Format: seed and schedule, what the checker reported, root cause, fix. The
schedule shown is the fault (or faults) active when the invariant broke,
taken from the drawn schedule; later faults of the same flight are elided
with `...`. In most cases I found the responsible fault by reading the
`--log` output of the failing frames rather than by running the shrinker,
so "minimal" here means "the one fault that was active", not a formally
shrunk schedule. Bugs 12 and 13 were not found by a campaign at all; their
entries say how.

## 1. Checker: "healthy sensor range" was computed from the wrong set

* **Found:** first campaign, triplex, seed 16 (and 19, 38, 44, 57, ...).
  `crash(0)@1083000+0:r2; restart(0)@2671000+2132000:r1; ...`
* **Report:** `Validity: voted Sample{theta: 23143} outside healthy sensor
  range 23445..23445`. The range had collapsed to a single sensor.
* **Root cause:** a bug in the checker, not the protocol. The range was
  built from the replicas that were healthy *when the control law ran*. A
  replica that sampled and broadcast at +1 ms and crashed at +4 ms had
  contributed a perfectly good reading that the survivors rightly used, but
  the checker no longer counted it. Likewise a replica that had rebooted and
  was still re-integrating has a healthy sensor even though its computer is
  not yet a trusted member.
* **Fix:** record sensor health at the instant each sample is taken
  (`Checker::sensor_ok`), and define a healthy reading as one taken while no
  fault that can falsify a reported reading (a sensor fault, a Byzantine or
  babbling sender) was active on that replica. It took two more rounds to
  get this definition right: seed 16 then failed because a rebooted replica
  that was still re-integrating was not counted, and seed 44 because a
  *slow* replica (late by less than the slack, so still transmitting) was
  not counted. Both have healthy sensors.

## 2. Checker: declared a replica "recovered" too early

* **Found:** first campaign, triplex, seed 3.
  `rxreorder(10)@1420000+292000:r1; ...`
* **Report:** `HealthyExcluded: healthy replica 1 ended frame 86 as Listen
  with verdict Demoted`, one frame after the fault had ended.
* **Root cause:** the fault persistence counters outlive the fault. With the
  leaky bucket at or above the trip level in both healthy peers when the
  fault ends, their accusation bits go out in the next `Output` and the
  exclusion completes one to two frames *after* the last faulty frame. The
  checker treated the replica as healthy from its first matching frame, so
  it saw a "healthy" replica being excluded. The protocol was behaving as
  designed; the convergence window had simply never been written down.
* **Fix:** made the window explicit: `SETTLE_FRAMES = 5`. A replica counts
  as recovered at the first matching frame at least five frames after its
  fault ended; the 30-frame readmission bound is measured from the end of
  the fault and includes it.

## 3. Protocol: a receive-delay fault turned into an asymmetric timing fault

* **Found:** first campaign, triplex, seeds 20 and 59 (agreement), 15 and 71
  (clock skew). Seed 20: `rxreorder(100)@559000+2480000:r0`.
* **Report:** `Agreement: replica 2 computed ... from [Some(..), Some(..),
  Some(..)]; oracle has ... from [None, Some(..), Some(..)]`: the two
  healthy replicas disagreed on whether replica 0's input had arrived.
* **Root cause:** every message *to* replica 0 was being held for up to
  6 ms. Clock synchronization reads peers' clocks from message arrival
  times, so replica 0 concluded its clock was fast and slewed it back by
  milliseconds. It then transmitted late, right at its peers' reception
  deadline, where one peer (clock slightly ahead) rejected the message and
  the other accepted it. A fault that only affects what one replica
  *receives* had become a "slightly-off-specification" fault that shows two
  faces, which three replicas cannot tolerate. One-way clock readings cannot
  distinguish "all my receptions are late" from "my clock is fast".
* **Fix (three parts, all in `fcc-core/src/replica.rs`):**
  1. *Precision window*: clock readings further than `sync_window` from the
     local clock are discarded.
  2. *Steering budget*: oscillators drift by parts per million, so
     corrections that accumulate faster than drift can explain mean the
     readings are lying. It took three attempts to turn that into a
     mechanism (see bugs 4 and 9). The shipped version limits the clock
     correction to `max_step` per frame, which bounds how *fast* a replica
     can walk away from its peers; their timing evidence then excludes it
     before it gets near a reception deadline.
  3. *Timing evidence*: members treat a peer whose clock reading is outside
     the window as faulty, and a shadowing replica earns no admission credit
     while its clock is outside the window.

## 4. Protocol: the fix for bug 3 excluded healthy replicas

* **Found:** triplex, seed 70 (and 47, 48, 63, 76, ...), right after the
  first fix for bug 3. `rxdelay(300)@1300000+1315000:r0`.
* **Report:** `HealthyExcluded: healthy replica 2 ended frame 77 as Listen
  with verdict Demoted`.
* **Root cause:** the first steering-budget implementation made a replica
  re-listen when its accumulated clock corrections exceeded 0.5 ms. But a
  single slow clock drags the *healthy* clocks too. Replica 0, hearing
  everything 0 to 0.3 ms late, lagged. Of the two healthy replicas,
  whichever was ahead saw both other clocks behind it and stepped back to
  the median; reading noise then made the other one the leader, which
  stepped back in turn. The ensemble ratcheted backwards by about 0.1 ms per
  frame, each healthy replica exhausted its budget within 8 frames, and
  declared itself out of sync. Median-based synchronization with three
  clocks bounds the *skew* in the presence of one consistently wrong clock,
  but not the *rate* at which that clock can drag the others.
* **Fix (second attempt, also wrong, see bug 9):** clamp instead of trip.
  The correction applied each frame was limited so the accumulated steering
  never exceeded a budget that leaked at 6 us per frame, just above the
  worst relative oscillator drift of 4 us per frame.

## 5. Fault injector: a "corrupted" datagram that was not corrupted

* **Found:** triplex, seed 630. `txcorrupt(10)@4261000+1798000:r2`.
* **Report:** `Agreement` at frame 255: replica 1 used replica 2's input,
  replica 0 did not have it.
* **Root cause:** the fault model "every copy of the broadcast is corrupted,
  each differently" flipped one to three random bits per copy. Two flips of
  the same bit cancel, so about one two-flip copy in 170 went out intact.
  One receiver got garbage (dropped by the CRC), the other got the genuine
  message: an asymmetric omission, which is outside the triplex hypothesis.
  The protocol was right to fail; the injector was violating the hypothesis
  it claimed to be inside.
* **Fix:** `Packet::flip_bits` flips distinct bits.

## 6. Protocol: a replica could be legally late and illegally late at once

* **Found:** triplex degraded to two replicas, seed 238.
  `...; crash(0)@2947000+0:r0; slow(1500)@5218000+520000:r2`.
* **Report:** `Continuity: actuator voter raised fail-safe` at frame 283.
* **Root cause:** two thresholds contradicted each other. A replica's own
  overrun check let it transmit up to `slack` = 2 ms late. Its peers'
  timing evidence (added for bug 3) called it faulty when its clock reading
  was more than `sync_window` = 1 ms off. A replica running 1 to 2 ms late
  was therefore transmitting in good conscience while being accused. In a
  pair, the accuser excluded it unilaterally while it was still alive and
  talking; for one frame the two disagreed about membership, the actuator
  voter (which compared command *and* membership) found no majority, held
  the last command, and the next command came 43 ms after the previous one.
* **Fix:** (a) `slack` is now 0.3 ms, with the documented constraint
  `slack + skew + reading error < sync_window`: a replica is either
  punctual enough to look synchronized to every peer, or silent. (b) The
  actuator voter votes on the command and on the membership separately, so
  the frame in which a pair disagrees about membership but agrees on the
  command is applied normally.

## 7. Protocol: a bit flip in the membership word defeated self-diagnosis

* **Found:** triplex, seed 2392. `seu(194)@4213000+0:r0` (bit 194 is bit 2
  of the membership byte).
* **Report:** `ScrubLiveness: replica 0 not recovered 4 frames after its
  fault ended`; the log shows replica 0 ending every frame with verdict
  `NoMajority` until its peers excluded it.
* **Root cause:** a replica decides whether it is in the minority by
  comparing outputs over *its own* membership view. The upset removed
  replica 2 from replica 0's view, leaving a "membership" of two in which
  replica 0 and replica 1 disagreed one against one: no majority, and since
  replica 0 had the lowest id it kept its state instead of scrubbing. The
  state used to judge the corruption was the state that was corrupted.
* **Fix:** after the output comparison, a replica also checks the
  membership view held by a self-consistent quorum of its peers
  (`quorum_view`). If that view includes it but differs from its own, its
  view is corrupt and it requests a scrub. The scrub itself already used
  the peers' quorum view rather than the local one.

## 8. Protocol: in a pair, an excluded replica kept flying for one frame

* **Found:** triplex degraded to two replicas, seed 2358.
  `...; crash(0)@1851000+0:r0; slow(30000)@3830000+53000:r2`.
* **Report:** `Continuity: actuator voter raised fail-safe` at frame 196.
* **Root cause:** replica 2 went silent for three frames, came back, and
  scrubbed its state from replica 1 in exactly the frame in which replica
  1's accusation counter tripped. To avoid "mutual accusation leaves nobody
  in command" I had made a replica ignore its own exclusion when only one
  peer voted for it, so replica 2 carried on as a member for one more frame
  while replica 1 was already flying alone: two different commands at the
  voter, no majority, a 44 ms gap between commands.
* **Fix:** the exception now applies only to *mutual* accusation. A replica
  accepts exclusion by its single peer unless it is itself accusing that
  peer in the same frame.

## 9. Protocol: the steering budget remembered too much

* **Found:** triplex, seed 18702, the only failure in 20,000 flights after
  the fix for bug 4. `...; txdelay(500)@10811000+1497000:r0; ...`
* **Report:** `ClockSkew: skew 515484 ns exceeds bound 488000 ns`, 12
  frames after the fault had ended.
* **Root cause:** replica 0's transmissions left 0.5 ms late, so its peers
  saw a slow clock and (bug 4's ratchet) drifted toward it, by 0.5 ms in
  total. Replica 0, hearing them on time, followed them and spent its whole
  steering budget doing so. When the fault ended its peers saw it 0.5 ms
  *ahead*; it needed to step back by 0.5 ms and its budget allowed 6 us per
  frame. An accumulator with a slow leak is memory, and here the memory
  outlived the fault by 80 frames.
* **Fix:** dropped the accumulator. A member's clock correction is now
  simply limited to `max_step` = 150 us per frame (just above the 120 us
  reading error). That still bounds how fast wrong readings can walk a
  clock (the property bug 3 needs: timing evidence at the peers excludes
  the replica after it has drifted about 2 ms, against 3.3 ms of margin to
  the reception deadline; the arithmetic is in `docs/design.md`), has no
  memory, and lets every clock re-converge within 4 frames of a fault
  ending. The price, stated in the design doc: one consistently wrong clock
  can drag a triplex ensemble's *rate* by up to 0.75 % while it is faulty.

## 10. Checker: "recovered" has to include the clock

* **Found:** triplex, seeds 1471, 4072, 16395 (of 50,000) after the fix for
  bug 9. Seed 1471: `rxdelay(3000)@627000+1985000:r2`.
* **Report:** `HealthyExcluded: replica 0 excluded healthy replica 2 after
  frame 134` (seed 1471); `ClockSkew: 724168 ns` (seed 4072).
* **Root cause:** a checker bug. With corrections limited to `max_step`,
  a replica whose receptions were delayed for two seconds ended the fault
  about 1.1 ms behind its peers: just outside the precision window in both
  directions. It kept computing bit-identical outputs for a few frames (it
  still received everything in time), so the checker declared it recovered,
  while its peers were, correctly, accumulating timing evidence and about
  to exclude it so that it would resynchronize from scratch.
* **Fix:** recovery now requires the state hash to match the oracle *and*
  the replica's clock to be within the skew bound of every healthy clock.
  The replica in question is then still (correctly) counted as impaired
  while it is excluded, re-listens and re-integrates, all inside the
  30-frame readmission bound.

## 11. Protocol: a source trusted its own sample instead of the agreement

* **Found:** first quad campaign, seed 2 (and 38 more of 3,000), always
  with three members left (one replica excluded or rebooting).
* **Report:** `Agreement` at frame 522: replica 0 computed from
  `[Some(own), None, Some, Some]`, the oracle from `[None, None, Some,
  Some]`. Healthy replicas disagreed about replica 0's *own* input.
* **Root cause:** in the OM(1) input agreement, each receiver decided the
  value of source `s` by majority over its direct reception and the relays,
  but `s` itself used its own sample as a shortcut. With three members
  there are two votes on each source; when a third, receive-faulty member
  relayed "nothing" for `s`, the other receiver saw one vote each way and
  dropped the input, while `s` kept using it.
* **Fix:** interactive consistency means the source evaluates the same
  votes as everyone else. The value of `s` is decided by the receptions at
  every *other* member, and `s` learns them from the relays like anyone
  else. Also, with exactly two votes, "one witness has it" now decides in
  favor of the value rather than dropping it (two votes can mask omissions
  but never lies, and with three or more votes strict majority still
  applies).

## 12. Protocol: two suspects waiting for each other, forever

* **Found:** not by a campaign but by the live demo on the UDP runtime,
  then reproduced in the simulator:
  `cargo run --release -p fcc-sim -- run --n 4 --seed 5 --profile chaos --faults 'crash(0)@1000000+0:r2#1;hang(0)@3000000+30000:r1#2;hang(0)@3000000+30000:r3#3'`
  (before the fix: `live replicas in agreement: false` at the end of the
  flight; after: `true`).
* **Symptom:** on a heavily loaded desktop two of the three remaining
  replica processes were descheduled in the same frame. From then on the
  dashboard showed both stuck with verdict `Waiting`, the third flying
  alone as `Unverified`, and a restarted fourth replica cycling between
  `LISTEN` and `INTEGRATING` without ever being admitted.
* **Root cause:** a replica that overruns a frame marks its state stale and
  asks for a snapshot agreed by a *majority* of the other members. With two
  of three members stale at once (outside the fault hypothesis), each was
  waiting for a majority that included the other, who was sending no state
  because it was itself waiting. Neither could be excluded either: an
  exclusion needs a majority of ballots, and a suspect replica casts none.
  The campaigns had not caught it because outside the hypothesis I checked
  safety but not recovery.
* **Fix:** if a state request is answered but no majority agrees, the
  replica falls back to the tie-break rule on the next frame and takes the
  snapshot of the lowest-id member offering one. Inside the hypothesis the
  first request always succeeds, so this path only runs after a multiple
  fault. Also added a recovery statistic to every campaign ("flights ending
  with all live replicas active and in agreement") and a regression test.

## 13. Simulator: the Byzantine clock was too crude to matter

* **Found:** by the first run of the mutation check
  (`scripts/mutation_check.py`), not by a campaign: the mutant that replaces
  the fault-tolerant midpoint by a plain average survived 20,000 flights on
  both configurations.
* **Root cause:** a weakness of the fault model. The Byzantine "two-faced
  clock" delayed its messages by 3 to 4 ms toward some peers. Readings that
  far off are discarded by the precision window before they reach the clock
  vote, so the vote was never actually attacked.
* **Fix:** the two-faced clock now lies by 0.3 to 0.9 ms, inside the window.
  The mutant still survives, and `docs/dst.md` explains why (window and step
  limit keep even a plain average inside the 488 us bound); it is reported
  as not caught.

## 14. Checker: judged a vote by the membership it produced

* **Found:** `chaos` campaign, three replicas, seed 3403.
  `crash(0)@1433000+0:r1; ...; rxreorder(50)@11371000+1656000:r2`.
* **Report:** `SilentWrongCommand: actuator applied 30320 for frame 584 with
  voter members 0b0101; fault-free replicas computed [28633]`.
* **Root cause:** a checker bug. The "detect or be right" rule asks whether
  fault-free replicas were at least half of the voter's membership *when the
  vote was taken*. The checker used the membership reported with the applied
  command, which is the membership *after* the vote; in this flight a
  replica had been admitted by that very command. At the time of the vote
  the electorate was a single, impaired replica, about which nothing is
  claimed.
* **Fix:** the checker tracks the electorate going into each vote. The same
  investigation tightened the claim itself: with only two voter members the
  voter follows whichever is talking, so the rule is asserted only when
  fault-free replicas are a strict majority, or exactly half of at least
  four (`docs/design.md`, section 8).

## 15. Checker: a subtraction that assumed frame numbers only go up

* **Found:** the final 100,000-flight `chaos` campaign on three replicas,
  seed 82640 (the first 30,000 seeds had been clean).
  `linkdelay(5000)@9317000+2417000:r1; wrongout(-1)@10255000+2491000:r1;
  babble(20)@11395000+1169000:r1; seu(12)@11535000+0:r1`.
* **Report:** `Panic: attempt to subtract with overflow` at
  `check.rs`, in the statistics of how long a recovery took.
* **Root cause:** a checker bug. Outside the hypothesis every replica can
  end up re-listening at once; the first one to cold-start begins a new
  membership at frame 0. A replica then "recovered" at a frame number lower
  than the frame its fault had ended in, and `frame - ended` underflowed.
  (The release profile keeps overflow checks on precisely so that this
  panics instead of wrapping into a nonsense statistic.)
* **Fix:** saturating subtraction. The protocol was not involved; the
  campaign runner reports a panic in a flight as a violation of that flight
  rather than aborting, which is how it surfaced.

## Found and not fixed

* **Two pairs do not re-merge after a symmetric split** (`chaos`, four
  replicas, any schedule with a `split` fault, for example seed 32). Each
  pair ends up with a membership that excludes the other and neither
  yields; the convergence statistic of the `chaos` campaigns counts these
  flights. Outside the fault hypothesis.
* **Two surviving mutants** in the mutation check: see `docs/dst.md`.
