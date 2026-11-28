use fcc_core::codec::Datagram;
use fcc_core::{Applied, Config, Dest, Members, Mode, Outbox, Replica, Sample, Timing, Voter, VoterEvent};

const T: Timing = Timing::SIM;
const TICK: u64 = 50_000;

struct Bus {
    n: u8,
    now: u64,
    replicas: Vec<Option<Replica>>,
    wake: Vec<u64>,
    in_flight: Vec<(u64, usize, u8, Datagram)>,
    voter: Voter,
    applied: Vec<Applied>,
    failsafe: u32,
}

impl Bus {
    fn new(n: u8, cold: bool) -> Bus {
        let cfg = |id| Config { n, id, timing: T };
        let make = |id| if cold { Replica::new(cfg(id)) } else { Replica::new_active(cfg(id)) };
        let start = if cold { Members::EMPTY } else { Members::all(n) };
        Bus {
            n,
            now: 0,
            replicas: (0..n).map(|id| Some(make(id))).collect(),
            wake: vec![0; n as usize],
            in_flight: Vec::new(),
            voter: Voter::new(n, T, start),
            applied: Vec::new(),
            failsafe: 0,
        }
    }

    fn restart(&mut self, id: usize) {
        self.replicas[id] = Some(Replica::new(Config { n: self.n, id: id as u8, timing: T }));
        self.wake[id] = self.now;
    }

    fn on_voter(&mut self, event: Option<VoterEvent>) {
        match event {
            Some(VoterEvent::Applied(a)) => self.applied.push(a),
            Some(VoterEvent::Failsafe) => self.failsafe += 1,
            None => {}
        }
    }

    fn run_until_frame(&mut self, frame: u64) {
        while self.now < frame * T.frame as u64 {
            self.now += TICK;
            let now = self.now;
            let (due, later): (Vec<_>, Vec<_>) = self.in_flight.drain(..).partition(|m| m.0 <= now);
            self.in_flight = later;
            for (_, dst, link, datagram) in due {
                if dst == self.n as usize {
                    let event = self.voter.on_message(now, link, datagram.bytes());
                    self.on_voter(event);
                } else if let Some(r) = self.replicas[dst].as_mut() {
                    r.on_message(now, link, datagram.bytes());
                }
            }
            let event = self.voter.poll(now);
            self.on_voter(event);
            for id in 0..self.n as usize {
                let Some(r) = self.replicas[id].as_mut() else { continue };
                if now < self.wake[id] {
                    continue;
                }
                let mut out = Outbox::default();
                let sample = Sample { theta: 1_000 + 10 * id as i32, rate: -500 + 7 * id as i32 };
                self.wake[id] = r.poll(now, || sample, &mut out);
                for (dest, datagram) in out.datagrams() {
                    let plant = (dest == Dest::PeersAndPlant).then_some(self.n as usize);
                    for dst in (0..self.n as usize).filter(|&d| d != id).chain(plant) {
                        self.in_flight.push((now + T.link_delay as u64, dst, id as u8, *datagram));
                    }
                }
            }
        }
    }

    fn status(&self, id: usize) -> fcc_core::Status {
        self.replicas[id].as_ref().unwrap().status()
    }
}

fn assert_every_frame_applied(bus: &Bus) {
    for pair in bus.applied.windows(2) {
        assert_eq!(pair[1].frame, pair[0].frame + 1);
    }
    assert_eq!(bus.failsafe, 0);
}

#[test]
fn healthy_replicas_agree_and_command_every_frame() {
    for n in [3, 4] {
        let mut bus = Bus::new(n, false);
        bus.run_until_frame(100);
        assert_eq!(bus.applied.len(), 100);
        assert_eq!(bus.applied[0].frame, 0);
        assert_every_frame_applied(&bus);
        for id in 0..n as usize {
            let s = bus.status(id);
            assert_eq!((s.mode, s.members, s.fault_cnt), (Mode::Active, Members::all(n), [0; 4]));
        }
    }
}

#[test]
fn crashed_replica_is_excluded_and_restarted_replica_is_readmitted() {
    for n in [3, 4] {
        let mut bus = Bus::new(n, false);
        bus.run_until_frame(20);
        bus.replicas[1] = None;
        bus.run_until_frame(26);
        let survivors = Members::all(n).without(Members::only(1));
        assert_eq!(bus.status(0).members, survivors, "excluded within 6 frames");
        assert_eq!(bus.voter.members(), survivors);
        bus.run_until_frame(40);
        bus.restart(1);
        bus.run_until_frame(60);
        for id in 0..n as usize {
            assert_eq!((bus.status(id).mode, bus.status(id).members), (Mode::Active, Members::all(n)));
        }
        assert_eq!(bus.voter.members(), Members::all(n));
        assert_every_frame_applied(&bus);
    }
}

#[test]
fn flipped_state_bit_is_scrubbed_without_exclusion() {
    for bit in [3, 50, 133, 194, 212] {
        let mut bus = Bus::new(3, false);
        bus.run_until_frame(20);
        bus.replicas[2].as_mut().unwrap().flip_state_bit(bit);
        bus.run_until_frame(24);
        let s = bus.status(2);
        assert_eq!((s.mode, s.members, s.scrubs), (Mode::Active, Members::all(3), 1), "bit {bit}");
        bus.run_until_frame(40);
        assert_eq!(bus.status(0).members, Members::all(3));
        assert_eq!(bus.status(0).fault_cnt, [0; 4], "persistence counter decays");
        assert_every_frame_applied(&bus);
    }
}

#[test]
fn degrades_to_one_replica_and_rebuilds() {
    let mut bus = Bus::new(4, false);
    let mut alive = Members::all(4);
    for (frame, victim) in [(20, 3), (40, 0), (60, 2)] {
        bus.run_until_frame(frame);
        bus.replicas[victim] = None;
        alive.remove(victim as u8);
        bus.run_until_frame(frame + 8);
        assert_eq!(bus.voter.members(), alive);
    }
    assert_eq!(bus.status(1).members, Members::only(1));
    assert_every_frame_applied(&bus);
    for victim in [0, 2, 3] {
        bus.restart(victim);
        bus.run_until_frame(bus.now / T.frame as u64 + 25);
    }
    assert_eq!(bus.voter.members(), Members::all(4));
    assert_every_frame_applied(&bus);
}

#[test]
fn cold_start_forms_a_full_membership() {
    for n in [3, 4] {
        let mut bus = Bus::new(n, true);
        for (id, wake) in bus.wake.iter_mut().enumerate() {
            *wake = id as u64 * 7_300_000;
        }
        bus.run_until_frame(120);
        for id in 0..n as usize {
            assert_eq!((bus.status(id).mode, bus.status(id).members), (Mode::Active, Members::all(n)), "n={n} id={id}");
        }
        assert_eq!(bus.voter.members(), Members::all(n));
        assert!(bus.applied.len() > 60);
    }
}

#[test]
fn simultaneous_loss_of_two_of_three_is_survived_by_the_third() {
    let mut bus = Bus::new(3, false);
    bus.run_until_frame(20);
    bus.replicas[0] = None;
    bus.replicas[1] = None;
    bus.run_until_frame(60);
    assert!(bus.failsafe >= 1);
    assert_eq!(bus.status(2).members, Members::only(2));
    assert_eq!(bus.voter.members(), Members::only(2));
    assert!(bus.applied.last().unwrap().frame >= 58);
}
