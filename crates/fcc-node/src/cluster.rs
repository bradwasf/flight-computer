use crate::telemetry::{parse, Telemetry};
use crate::{addr, MONITOR_PORT, PLANT_PORT};
use std::io;
use std::net::UdpSocket;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct Programs {
    pub replica: Vec<String>,
    pub plant: Vec<String>,
}

impl Programs {
    pub fn in_dir(dir: &Path) -> Programs {
        let path = |name: &str| vec![dir.join(name).to_string_lossy().into_owned()];
        Programs { replica: path("fcc-replica"), plant: path("fcc-plant") }
    }

    pub fn multicall(exe: &Path) -> Programs {
        let argv = |role: &str| vec![exe.to_string_lossy().into_owned(), "--role".into(), role.into()];
        Programs { replica: argv("replica"), plant: argv("plant") }
    }
}

pub struct Cluster {
    pub n: u8,
    base: u16,
    programs: Programs,
    plant: Child,
    replicas: Vec<Option<Child>>,
    monitor: UdpSocket,
}

impl Cluster {
    pub fn launch(n: u8, base: u16, programs: Programs) -> io::Result<Cluster> {
        let monitor = UdpSocket::bind(addr(base, MONITOR_PORT))?;
        monitor.set_read_timeout(Some(Duration::from_millis(5)))?;
        let plant = Command::new(&programs.plant[0])
            .args(&programs.plant[1..])
            .args(["--n", &n.to_string(), "--base-port", &base.to_string()])
            .stdout(Stdio::null())
            .spawn()?;
        let mut cluster = Cluster { n, base, programs, plant, replicas: Vec::new(), monitor };
        for id in 0..n {
            let child = cluster.spawn(id)?;
            cluster.replicas.push(Some(child));
        }
        Ok(cluster)
    }

    fn spawn(&self, id: u8) -> io::Result<Child> {
        let drift_ppm = [-60, 35, 80, -20][id as usize % 4];
        Command::new(&self.programs.replica[0])
            .args(&self.programs.replica[1..])
            .args(["--id", &id.to_string(), "--n", &self.n.to_string(), "--base-port", &self.base.to_string()])
            .args(["--drift-ppm", &drift_ppm.to_string()])
            .stdout(Stdio::null())
            .spawn()
    }

    pub fn alive(&self, id: u8) -> bool {
        self.replicas[id as usize].is_some()
    }

    pub fn kill(&mut self, id: u8) -> io::Result<()> {
        if let Some(mut child) = self.replicas[id as usize].take() {
            child.kill()?;
            child.wait()?;
        }
        Ok(())
    }

    pub fn restart(&mut self, id: u8) -> io::Result<()> {
        if self.replicas[id as usize].is_none() {
            self.replicas[id as usize] = Some(self.spawn(id)?);
        }
        Ok(())
    }

    pub fn chaos(&self, id: u8, command: &str) -> io::Result<()> {
        self.monitor.send_to(command.as_bytes(), addr(self.base, id as u16)).map(|_| ())
    }

    pub fn next_telemetry(&self) -> Option<Telemetry> {
        let mut buf = [0u8; 512];
        let (len, _) = self.monitor.recv_from(&mut buf).ok()?;
        parse(std::str::from_utf8(&buf[..len]).ok()?)
    }

    pub fn plant_addr(&self) -> std::net::SocketAddr {
        addr(self.base, PLANT_PORT)
    }
}

impl Drop for Cluster {
    fn drop(&mut self) {
        for child in self.replicas.iter_mut().flatten().chain(std::iter::once(&mut self.plant)) {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}
