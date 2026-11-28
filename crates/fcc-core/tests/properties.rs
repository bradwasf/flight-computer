use fcc_core::codec::{decode, encode, InputMsg, Message, OutputMsg, RelayMsg, StateMsg, SNAPSHOT_LEN};
use fcc_core::vote::{ft_midpoint, mid_value, strict_majority};
use fcc_core::{Config, Members, Mode, Outbox, Replica, Sample, Timing, Voter, VoterEvent};
use proptest::prelude::*;

fn sample() -> impl Strategy<Value = Sample> {
    (any::<i32>(), any::<i32>()).prop_map(|(theta, rate)| Sample { theta, rate })
}

fn mode() -> impl Strategy<Value = Mode> {
    prop_oneof![Just(Mode::Listen), Just(Mode::Integrating), Just(Mode::Shadow), Just(Mode::Active)]
}

fn members() -> impl Strategy<Value = Members> {
    (0u8..16).prop_map(Members)
}

fn message() -> impl Strategy<Value = Message> {
    prop_oneof![
        (sample(), mode(), any::<bool>()).prop_map(|(sample, mode, need_state)| Message::Input(InputMsg {
            sample,
            mode,
            need_state
        })),
        proptest::array::uniform4(proptest::option::of(sample())).prop_map(|vals| Message::Relay(RelayMsg { vals })),
        (mode(), any::<i32>(), any::<u64>(), members(), members(), members()).prop_map(
            |(mode, cmd, hash, members, accuse, admit)| Message::Output(OutputMsg {
                mode,
                cmd,
                hash,
                members,
                accuse,
                admit
            })
        ),
        proptest::array::uniform30(any::<u8>())
            .prop_map(|snapshot: [u8; SNAPSHOT_LEN]| Message::State(StateMsg { snapshot })),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2000))]

    #[test]
    fn codec_round_trips(src in 0u8..4, frame in any::<u32>(), msg in message()) {
        let datagram = encode(src, frame, &msg);
        let (header, decoded) = decode(datagram.bytes()).unwrap();
        prop_assert_eq!((header.src, header.frame), (src, frame));
        prop_assert_eq!(decoded, msg);
    }

    #[test]
    fn codec_rejects_up_to_three_bit_errors(
        src in 0u8..4, frame in any::<u32>(), msg in message(),
        flips in proptest::collection::btree_set(0usize..8 * 48, 1..=3),
    ) {
        let datagram = encode(src, frame, &msg);
        let mut bytes = datagram.bytes().to_vec();
        for bit in &flips {
            let bit = bit % (8 * bytes.len());
            bytes[bit / 8] ^= 1 << (bit % 8);
        }
        prop_assume!(bytes != datagram.bytes());
        prop_assert!(decode(&bytes).is_err());
    }

    #[test]
    fn codec_rejects_truncation_and_extension(src in 0u8..4, frame in any::<u32>(), msg in message(), cut in 1usize..20) {
        let datagram = encode(src, frame, &msg);
        let bytes = datagram.bytes();
        prop_assert!(decode(&bytes[..bytes.len().saturating_sub(cut)]).is_err());
        let mut longer = bytes.to_vec();
        longer.extend(std::iter::repeat_n(0u8, cut));
        prop_assert!(decode(&longer).is_err());
    }

    #[test]
    fn decode_is_total_and_canonical(bytes in proptest::collection::vec(any::<u8>(), 0..64)) {
        if let Ok((header, msg)) = decode(&bytes) {
            let datagram = encode(header.src, header.frame, &msg);
            prop_assert_eq!(datagram.bytes(), &bytes[..]);
        }
    }

    #[test]
    fn non_canonical_encodings_are_rejected(
        src in 0u8..4, frame in any::<u32>(), msg in message(), index in 0usize..44, value in any::<u8>(),
    ) {
        let datagram = encode(src, frame, &msg);
        let mut bytes = datagram.bytes().to_vec();
        let body = bytes.len() - 4;
        bytes[index % body] = value;
        let crc = fcc_core::crc::crc32(&bytes[..body]);
        bytes[body..].copy_from_slice(&crc.to_le_bytes());
        if let Ok((header, decoded)) = decode(&bytes) {
            let again = encode(header.src, header.frame, &decoded);
            prop_assert_eq!(again.bytes(), &bytes[..]);
        }
    }

    #[test]
    fn mid_value_stays_within_the_healthy_range(
        healthy in proptest::collection::vec(-1_000_000i32..1_000_000, 2..=3),
        faulty in any::<i32>(), position in 0usize..4,
    ) {
        let mut vals = healthy.clone();
        vals.insert(position.min(vals.len()), faulty);
        let voted = mid_value(&vals).unwrap();
        let (lo, hi) = (*healthy.iter().min().unwrap(), *healthy.iter().max().unwrap());
        prop_assert!(lo <= voted && voted <= hi, "{voted} not in {lo}..={hi}");
    }

    #[test]
    fn ft_midpoint_stays_within_the_healthy_range(
        healthy in proptest::collection::vec(-1_000_000i64..1_000_000, 2..=3),
        faulty in any::<i64>(), position in 0usize..4,
    ) {
        let mut readings = healthy.clone();
        readings.insert(position.min(readings.len()), faulty);
        let mid = ft_midpoint(&readings);
        let (lo, hi) = (*healthy.iter().min().unwrap(), *healthy.iter().max().unwrap());
        prop_assert!(lo <= mid && mid <= hi);
    }

    #[test]
    fn strict_majority_is_what_it_says(votes in proptest::collection::vec(0u8..3, 0..=4)) {
        let winner = strict_majority(&votes);
        for candidate in 0u8..3 {
            let count = votes.iter().filter(|&&v| v == candidate).count();
            prop_assert_eq!(winner == Some(candidate), 2 * count > votes.len());
        }
    }

    #[test]
    fn voter_cannot_be_steered_by_one_replica(
        n in 3u8..=4, traitor in 0u8..3,
        lies in proptest::collection::vec((0u64..2_000_000_000, 0u32..110, any::<i32>(), 0u8..16, mode()), 0..300),
    ) {
        let t = Timing::SIM;
        let mut voter = Voter::new(n, t, Members::all(n));
        let output = |frame: u32, cmd: i32, members: Members, mode: Mode| {
            Message::Output(OutputMsg { mode, cmd, hash: 0, members, accuse: Members::EMPTY, admit: Members::EMPTY })
            .pipe(|m| (frame, m))
        };
        let mut traffic = Vec::new();
        for frame in 0..100u32 {
            for id in (0..n).filter(|&id| id != traitor) {
                let at = frame as u64 * t.frame as u64 + t.r2 as u64 + 100_000 + 17_000 * id as u64;
                let (f, m) = output(frame, 1_000 + frame as i32, Members::all(n), Mode::Active);
                traffic.push((at, id, f, m));
            }
        }
        for (at, frame, cmd, claim, mode) in lies {
            let (f, m) = output(frame, cmd, Members(claim), mode);
            traffic.push((at, traitor, f, m));
        }
        traffic.sort_by_key(|x| x.0);
        let mut applied = Vec::new();
        let mut handle = |event: Option<VoterEvent>| match event {
            Some(VoterEvent::Applied(a)) => { applied.push(a); Ok(()) }
            Some(VoterEvent::Failsafe) => Err(TestCaseError::fail("fail-safe raised")),
            None => Ok(()),
        };
        for (at, link, frame, msg) in traffic {
            while let Some(deadline) = voter.next_deadline().filter(|&d| d <= at) {
                handle(voter.poll(deadline))?;
            }
            handle(voter.on_message(at, link, encode(link, frame, &msg).bytes()))?;
        }
        prop_assert_eq!(applied.len(), 100);
        for (frame, a) in applied.iter().enumerate() {
            prop_assert_eq!((a.frame, a.cmd, a.members), (frame as u32, 1_000 + frame as i32, Members::all(n)));
        }
    }

    #[test]
    fn replica_survives_arbitrary_input(
        n in 3u8..=4, cold in any::<bool>(),
        steps in proptest::collection::vec((0u64..3_000_000, 0u8..5, proptest::collection::vec(any::<u8>(), 0..50), message(), 0u32..40), 1..200),
    ) {
        let cfg = Config { n, id: 0, timing: Timing::SIM };
        let mut replica = if cold { Replica::new(cfg) } else { Replica::new_active(cfg) };
        let mut now = 0u64;
        for (advance, link, junk, msg, frame) in steps {
            now += advance;
            replica.on_message(now, link, &junk);
            replica.on_message(now, link, encode(link.min(3), frame, &msg).bytes());
            let mut out = Outbox::default();
            let wake = replica.poll(now, || Sample { theta: 1, rate: 2 }, &mut out);
            prop_assert!(wake > now);
        }
    }
}

trait Pipe: Sized {
    fn pipe<R>(self, f: impl FnOnce(Self) -> R) -> R {
        f(self)
    }
}
impl<T> Pipe for T {}
