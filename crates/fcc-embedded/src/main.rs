#![no_std]
#![no_main]

use core::panic::PanicInfo;
use fcc_core::codec::MAX_LEN;
use fcc_core::{Config, Members, Outbox, Replica, Sample, Timing, Voter, VoterEvent};

#[panic_handler]
fn panic(_: &PanicInfo) -> ! {
    loop {}
}

const MMIO: *mut u32 = 0x4000_0000 as *mut u32;

fn read(register: usize) -> u32 {
    unsafe { core::ptr::read_volatile(MMIO.add(register)) }
}

fn write(register: usize, value: u32) {
    unsafe { core::ptr::write_volatile(MMIO.add(register), value) }
}

#[no_mangle]
pub extern "C" fn _start() -> ! {
    let n = 3 + (read(0) & 1) as u8;
    let mut replica = Replica::new(Config { n, id: (read(1) % n as u32) as u8, timing: Timing::SIM });
    let mut voter = Voter::new(n, Timing::SIM, Members::EMPTY);
    let mut buf = [0u8; MAX_LEN];
    loop {
        let now = (read(2) as u64) << 32 | read(3) as u64;
        let len = (read(4) as usize).min(MAX_LEN);
        for byte in buf[..len].iter_mut() {
            *byte = read(5) as u8;
        }
        let link = read(6) as u8;
        replica.on_message(now, link, &buf[..len]);
        let mut events = [voter.on_message(now, link, &buf[..len]), voter.poll(now)];
        let mut out = Outbox::default();
        let wake = replica.poll(now, || Sample { theta: read(7) as i32, rate: read(8) as i32 }, &mut out);
        write(9, wake as u32);
        for (dest, datagram) in out.datagrams() {
            write(10, dest as u32);
            for &byte in datagram.bytes() {
                write(11, byte as u32);
            }
        }
        for event in events.iter_mut().filter_map(Option::take) {
            match event {
                VoterEvent::Applied(applied) => write(12, applied.cmd as u32),
                VoterEvent::Failsafe => write(13, 1),
            }
        }
    }
}
