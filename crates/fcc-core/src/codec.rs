use crate::crc::crc32;
use crate::types::{Frame, Members, Mode, ReplicaId, Sample, MAX_N};

pub const MAGIC: u8 = 0xFC;
pub const VERSION: u8 = 1;
pub const MAX_LEN: usize = 48;
pub const SNAPSHOT_LEN: usize = 30;

const HEADER_LEN: usize = 8;
const CRC_LEN: usize = 4;
const INPUT_LEN: usize = HEADER_LEN + 9 + CRC_LEN;
const RELAY_LEN: usize = HEADER_LEN + 1 + 8 * MAX_N + CRC_LEN;
const OUTPUT_LEN: usize = HEADER_LEN + 16 + CRC_LEN;
const STATE_LEN: usize = HEADER_LEN + SNAPSHOT_LEN + CRC_LEN;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InputMsg {
    pub sample: Sample,
    pub mode: Mode,
    pub need_state: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RelayMsg {
    pub vals: [Option<Sample>; MAX_N],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutputMsg {
    pub mode: Mode,
    pub cmd: i32,
    pub hash: u64,
    pub members: Members,
    pub accuse: Members,
    pub admit: Members,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StateMsg {
    pub snapshot: [u8; SNAPSHOT_LEN],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Message {
    Input(InputMsg),
    Relay(RelayMsg),
    Output(OutputMsg),
    State(StateMsg),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub src: ReplicaId,
    pub frame: Frame,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeError {
    Length,
    Magic,
    Version,
    Crc,
    Type,
    Field,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Datagram {
    len: u8,
    buf: [u8; MAX_LEN],
}

impl Datagram {
    pub fn bytes(&self) -> &[u8] {
        &self.buf[..self.len as usize]
    }
}

impl Default for Datagram {
    fn default() -> Self {
        Datagram { len: 0, buf: [0; MAX_LEN] }
    }
}

const TYPE_INPUT: u8 = 1;
const TYPE_RELAY: u8 = 2;
const TYPE_OUTPUT: u8 = 3;
const TYPE_STATE: u8 = 4;

pub fn encode(src: ReplicaId, frame: Frame, msg: &Message) -> Datagram {
    let mut buf = [0u8; MAX_LEN];
    buf[0] = MAGIC;
    buf[1] = VERSION;
    buf[3] = src;
    buf[4..8].copy_from_slice(&frame.to_le_bytes());
    let p = HEADER_LEN;
    let body = match msg {
        Message::Input(m) => {
            buf[2] = TYPE_INPUT;
            put_sample(&mut buf[p..p + 8], m.sample);
            buf[p + 8] = m.mode as u8 | (m.need_state as u8) << 2;
            INPUT_LEN
        }
        Message::Relay(m) => {
            buf[2] = TYPE_RELAY;
            for (i, v) in m.vals.iter().enumerate() {
                if let Some(s) = v {
                    buf[p] |= 1 << i;
                    put_sample(&mut buf[p + 1 + 8 * i..p + 9 + 8 * i], *s);
                }
            }
            RELAY_LEN
        }
        Message::Output(m) => {
            buf[2] = TYPE_OUTPUT;
            buf[p] = m.mode as u8;
            buf[p + 1..p + 5].copy_from_slice(&m.cmd.to_le_bytes());
            buf[p + 5..p + 13].copy_from_slice(&m.hash.to_le_bytes());
            buf[p + 13] = m.members.0;
            buf[p + 14] = m.accuse.0;
            buf[p + 15] = m.admit.0;
            OUTPUT_LEN
        }
        Message::State(m) => {
            buf[2] = TYPE_STATE;
            buf[p..p + SNAPSHOT_LEN].copy_from_slice(&m.snapshot);
            STATE_LEN
        }
    } - CRC_LEN;
    let crc = crc32(&buf[..body]);
    buf[body..body + CRC_LEN].copy_from_slice(&crc.to_le_bytes());
    Datagram { len: (body + CRC_LEN) as u8, buf }
}

pub fn decode(bytes: &[u8]) -> Result<(Header, Message), DecodeError> {
    if bytes.len() < HEADER_LEN + CRC_LEN || bytes.len() > MAX_LEN {
        return Err(DecodeError::Length);
    }
    if bytes[0] != MAGIC {
        return Err(DecodeError::Magic);
    }
    if bytes[1] != VERSION {
        return Err(DecodeError::Version);
    }
    let expected = match bytes[2] {
        TYPE_INPUT => INPUT_LEN,
        TYPE_RELAY => RELAY_LEN,
        TYPE_OUTPUT => OUTPUT_LEN,
        TYPE_STATE => STATE_LEN,
        _ => return Err(DecodeError::Type),
    };
    if bytes.len() != expected {
        return Err(DecodeError::Length);
    }
    let body = bytes.len() - CRC_LEN;
    #[cfg(not(feature = "mut_skip_crc"))]
    if crc32(&bytes[..body]) != u32::from_le_bytes(array(&bytes[body..])) {
        return Err(DecodeError::Crc);
    }
    let src = bytes[3];
    if src as usize >= MAX_N {
        return Err(DecodeError::Field);
    }
    let header = Header { src, frame: Frame::from_le_bytes(array(&bytes[4..8])) };
    let p = &bytes[HEADER_LEN..body];
    let msg = match bytes[2] {
        TYPE_INPUT => {
            let flags = p[8];
            if flags & !0x07 != 0 {
                return Err(DecodeError::Field);
            }
            Message::Input(InputMsg {
                sample: get_sample(&p[..8]),
                mode: Mode::from_u8(flags & 0x03).ok_or(DecodeError::Field)?,
                need_state: flags & 0x04 != 0,
            })
        }
        TYPE_RELAY => {
            let present = bits(p[0])?;
            let mut vals = [None; MAX_N];
            for (i, v) in vals.iter_mut().enumerate() {
                let raw = &p[1 + 8 * i..9 + 8 * i];
                if present.contains(i as u8) {
                    *v = Some(get_sample(raw));
                } else if raw.iter().any(|&b| b != 0) {
                    return Err(DecodeError::Field);
                }
            }
            Message::Relay(RelayMsg { vals })
        }
        TYPE_OUTPUT => Message::Output(OutputMsg {
            mode: Mode::from_u8(p[0]).ok_or(DecodeError::Field)?,
            cmd: i32::from_le_bytes(array(&p[1..5])),
            hash: u64::from_le_bytes(array(&p[5..13])),
            members: bits(p[13])?,
            accuse: bits(p[14])?,
            admit: bits(p[15])?,
        }),
        _ => Message::State(StateMsg { snapshot: array(p) }),
    };
    Ok((header, msg))
}

fn bits(b: u8) -> Result<Members, DecodeError> {
    if b >> MAX_N != 0 {
        return Err(DecodeError::Field);
    }
    Ok(Members(b))
}

fn put_sample(out: &mut [u8], s: Sample) {
    out[..4].copy_from_slice(&s.theta.to_le_bytes());
    out[4..8].copy_from_slice(&s.rate.to_le_bytes());
}

fn get_sample(raw: &[u8]) -> Sample {
    Sample { theta: i32::from_le_bytes(array(&raw[..4])), rate: i32::from_le_bytes(array(&raw[4..8])) }
}

fn array<const K: usize>(s: &[u8]) -> [u8; K] {
    let mut a = [0u8; K];
    a.copy_from_slice(s);
    a
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_sizes() {
        let sizes = [INPUT_LEN, RELAY_LEN, OUTPUT_LEN, STATE_LEN];
        assert_eq!(sizes, [21, 45, 28, 42]);
        assert!(sizes.iter().all(|&len| len <= MAX_LEN));
    }
}
