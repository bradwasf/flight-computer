use criterion::{black_box, criterion_group, criterion_main, Criterion};
use fcc_core::codec::{decode, encode, Datagram, Message, OutputMsg};
use fcc_core::{Config, Members, Mode, Outbox, Replica, Replicated, Sample, Timing};

const T: Timing = Timing::SIM;

struct System {
    replicas: Vec<Replica>,
    frame: u64,
}

impl System {
    fn new(n: u8) -> System {
        System { replicas: (0..n).map(|id| Replica::new_active(Config { n, id, timing: T })).collect(), frame: 0 }
    }

    fn run_frame(&mut self) {
        let n = self.replicas.len();
        let start = self.frame * T.frame as u64;
        for phase in [T.tx, T.r1, T.r2, T.r3] {
            let now = start + phase as u64;
            let mut sent: Vec<(usize, Datagram)> = Vec::with_capacity(2 * n);
            for (id, replica) in self.replicas.iter_mut().enumerate() {
                let mut out = Outbox::default();
                replica.poll(now, || Sample { theta: 1_000 + id as i32, rate: -300 }, &mut out);
                sent.extend(out.datagrams().map(|(_, d)| (id, *d)));
            }
            for (from, datagram) in sent {
                for (id, replica) in self.replicas.iter_mut().enumerate() {
                    if id != from {
                        replica.on_message(now + T.link_delay as u64, from as u8, datagram.bytes());
                    }
                }
            }
        }
        self.frame += 1;
    }
}

fn benches(c: &mut Criterion) {
    for n in [3u8, 4] {
        let mut system = System::new(n);
        c.bench_function(&format!("one frame, all {n} replicas (every message of the protocol)"), |b| {
            b.iter(|| system.run_frame())
        });
    }

    let mut state = Replicated::new(Members::all(4));
    let agreed = [Some(Sample { theta: 900, rate: 10 }); 4];
    let mut frame = 0;
    c.bench_function("vote + sensor health + control law + state hash", |b| {
        b.iter(|| {
            frame += 1;
            black_box(state.step(frame, black_box(&agreed)))
        })
    });

    let msg = Message::Output(OutputMsg {
        mode: Mode::Active,
        cmd: -1234,
        hash: 0xdead_beef_cafe_f00d,
        members: Members::all(4),
        accuse: Members::EMPTY,
        admit: Members::EMPTY,
    });
    c.bench_function("encode + decode one Output message (CRC-32 included)", |b| {
        b.iter(|| {
            let datagram = encode(2, black_box(77), black_box(&msg));
            black_box(decode(datagram.bytes()))
        })
    });
}

criterion_group!(group, benches);
criterion_main!(group);
