use fcc_node::{addr, Clock, Port};

fn main() -> std::io::Result<()> {
    fcc_node::request_low_latency_scheduling();
    let seconds: u64 = fcc_node::arg("--seconds", 20);
    let mut port =
        Port::bind(addr(fcc_node::arg("--base-port", 44000), 0), fcc_node::arg("--spin-us", 1500u64) * 1000)?;
    let clock = Clock::new(0);
    let mut late: Vec<u64> = Vec::new();
    let mut deadline = 5_000_000;
    let mut buf = [0u8; 16];
    while deadline < seconds * 1_000_000_000 {
        while port.recv_until(&clock, deadline, &mut buf).is_some() {}
        late.push(clock.now() - deadline);
        deadline += 5_000_000;
    }
    late.sort_unstable();
    let pct = |p: f64| late[((late.len() - 1) as f64 * p) as usize] as f64 / 1000.0;
    println!(
        "{} deadlines: median {:.0} us, p99 {:.0} us, p99.9 {:.0} us, max {:.0} us late; {} later than 2.5 ms",
        late.len(),
        pct(0.5),
        pct(0.99),
        pct(0.999),
        pct(1.0),
        late.iter().filter(|&&l| l > 2_500_000).count()
    );
    Ok(())
}
