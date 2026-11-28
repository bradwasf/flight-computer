pub mod cluster;
pub mod plant;
pub mod replica;
pub mod telemetry;

use std::net::{SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

pub const PLANT_PORT: u16 = 10;
pub const MONITOR_PORT: u16 = 20;
pub const SENSOR_MAGIC: u8 = 0xA5;

pub fn addr(base: u16, offset: u16) -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], base + offset))
}

pub fn arg<T: std::str::FromStr>(name: &str, default: T) -> T {
    let args: Vec<String> = std::env::args().collect();
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).and_then(|v| v.parse().ok()).unwrap_or(default)
}

pub struct Clock {
    start: Instant,
    drift_ppb: i64,
}

impl Clock {
    pub fn new(drift_ppm: i64) -> Clock {
        Clock { start: Instant::now(), drift_ppb: drift_ppm * 1000 }
    }
    pub fn now(&self) -> u64 {
        let t = self.start.elapsed().as_nanos() as i128;
        (t + t * self.drift_ppb as i128 / 1_000_000_000) as u64
    }
}

pub fn request_low_latency_scheduling() {
    #[cfg(target_os = "macos")]
    unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE, 0);
    }
}

pub struct Port {
    pub sock: UdpSocket,
    spin_ns: u64,
    nonblocking: bool,
}

impl Port {
    pub fn bind(address: SocketAddr, spin_ns: u64) -> std::io::Result<Port> {
        Ok(Port { sock: UdpSocket::bind(address)?, spin_ns, nonblocking: false })
    }

    fn set_nonblocking(&mut self, on: bool) -> std::io::Result<()> {
        if self.nonblocking != on {
            self.sock.set_nonblocking(on)?;
            self.nonblocking = on;
        }
        Ok(())
    }

    pub fn recv_until(&mut self, clock: &Clock, deadline: u64, buf: &mut [u8]) -> Option<(usize, SocketAddr)> {
        loop {
            let now = clock.now();
            if now >= deadline {
                return None;
            }
            let remaining = deadline - now;
            if remaining > self.spin_ns {
                self.set_nonblocking(false).ok()?;
                self.sock.set_read_timeout(Some(Duration::from_nanos(remaining - self.spin_ns))).ok()?;
            } else {
                self.set_nonblocking(true).ok()?;
                std::hint::spin_loop();
            }
            if let Ok(received) = self.sock.recv_from(buf) {
                return Some(received);
            }
        }
    }
}
