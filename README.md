# Fault-tolerant flight computer

![Four replica processes fly an unstable launch vehicle through a SIGKILL, a restart, a bit flip and a network cut](docs/demo.gif)

A redundant (triplex and quad) flight control computer in `no_std`, allocation-free, `unsafe`-free Rust,
flying an aerodynamically unstable launch vehicle. Replicas synchronize clocks (Welch-Lynch), agree on inputs
with Byzantine OM(1), vote on actuator commands, and detect, exclude and re-admit faulty members. The same core
runs as OS processes over UDP and inside a deterministic simulation testing harness with 25 fault models and
automatic counterexample shrinking.

## Results

| | 3 replicas | 4 replicas |
|---|---|---|
| Fault-injected flights inside the fault hypothesis | 1,000,000 | 1,000,000 |
| **Invariant violations** | **0** | **0** |
| One Byzantine replica (100,000 seeds): flights violating an invariant | 91,585 (91.6 %) | **0** |
| Mutation check: planted protocol bugs caught | 7 of 9 (1 n/a) | 8 of 10 |

Fits in 17,372 bytes of Cortex-M4F flash. Raw output in [`results/`](results/).

## Run it

Needs Rust (stable); `rust-toolchain.toml` pins the toolchain.

```sh
cargo run --release -p fcc-tui -- --n 4                              # live dashboard; break things with k r p c h
cargo run --release -p fcc-sim -- campaign --n 4 --seeds 0..20000    # 20,000 fault-injected flights, ~1 min
cargo test --workspace --release                                     # 49 tests, incl. multi-process SIGKILL
```

## More

- [Full write-up](docs/details.md): results, how it works, why three replicas are not enough
- [Design](docs/design.md), [deterministic simulation testing](docs/dst.md), [bugs found](docs/bugs-found.md)

## License

MIT, see [LICENSE](LICENSE).
