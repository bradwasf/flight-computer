Mutation check, budget 20000 seeds per configuration: 8 of 10 mutants caught.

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
