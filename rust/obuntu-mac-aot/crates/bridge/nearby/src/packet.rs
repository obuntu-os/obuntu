//! What multicast DNS sends: questions, and records that answer them.

pub const A: u16 = 1;
pub const PTR: u16 = 12;
pub const TXT: u16 = 16;
pub const AAAA: u16 = 28;
pub const SRV: u16 = 33;
pub const ANY: u16 = 255;

/// A name, one part after the other: a service's own may have dots in it.
pub type Name = Vec<String>;
pub fn same(a: &Name, b: &Name) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.eq_ignore_ascii_case(b))
}
pub fn name(s: &str) -> Name {
    s.split('.').filter(|p| !p.is_empty()).map(str::to_owned).collect()
}

#[derive(Clone, Debug, PartialEq)]
pub enum Data {
    Address(std::net::IpAddr),
    Points(Name),
    At { host: Name, port: u16 },
    Text(Vec<u8>),
    Other,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Record {
    pub name: Name,
    pub kind: u16,
    /// Seconds; 0 when it is gone.
    pub lasts: u32,
    /// Takes the place of all others of its name and kind.
    pub only: bool,
    pub data: Data,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Packet {
    pub is_answer: bool,
    pub asks: Vec<(Name, u16)>,
    pub records: Vec<Record>,
}

const IN: u16 = 1;
const TOP: u16 = 0x8000;
fn put_name(out: &mut Vec<u8>, n: &Name) {
    for p in n {
        // 63 bytes at most, and never half a letter.
        let mut end = p.len().min(63);
        while !p.is_char_boundary(end) {
            end -= 1;
        }
        out.push(end as u8);
        out.extend(&p.as_bytes()[..end]);
    }
    out.push(0);
}
impl Packet {
    pub fn bytes(&self) -> Vec<u8> {
        const ANSWER: u16 = 0x8400;
        let mut out = Vec::new();
        for n in [0, if self.is_answer { ANSWER } else { 0 }, self.asks.len() as u16, self.records.len() as u16, 0, 0] {
            out.extend(n.to_be_bytes());
        }
        for (n, kind) in &self.asks {
            put_name(&mut out, n);
            out.extend(kind.to_be_bytes());
            out.extend(IN.to_be_bytes());
        }
        for r in &self.records {
            put_name(&mut out, &r.name);
            out.extend(r.kind.to_be_bytes());
            out.extend((IN | if r.only { TOP } else { 0 }).to_be_bytes());
            out.extend(r.lasts.to_be_bytes());
            let mut d = Vec::new();
            match &r.data {
                Data::Address(std::net::IpAddr::V4(a)) => d.extend(a.octets()),
                Data::Address(std::net::IpAddr::V6(a)) => d.extend(a.octets()),
                Data::Points(n) => put_name(&mut d, n),
                Data::At { host, port } => {
                    d.extend([0; 4]);
                    d.extend(port.to_be_bytes());
                    put_name(&mut d, host);
                }
                Data::Text(t) => d.extend(t),
                Data::Other => {}
            }
            out.extend((d.len() as u16).to_be_bytes());
            out.extend(d);
        }
        out
    }
    /// What it says; none if it is not one, or is cut off.
    pub fn read(b: &[u8]) -> Option<Packet> {
        let mut at = 12;
        let word = |i: usize| Some(u16::from_be_bytes([*b.get(i)?, *b.get(i + 1)?]));
        let mut p = Packet { is_answer: word(2)? & TOP != 0, ..Default::default() };
        for _ in 0..word(4)? {
            let n = read_name(b, &mut at)?;
            p.asks.push((n, word(at)?));
            at += 4;
        }
        let count = word(6)? as usize + word(8)? as usize + word(10)? as usize;
        for _ in 0..count {
            let name = read_name(b, &mut at)?;
            let (kind, class, long) = (word(at)?, word(at + 2)?, word(at + 8)? as usize);
            let lasts = (word(at + 4)? as u32) << 16 | word(at + 6)? as u32;
            let from = at + 10;
            let d = b.get(from..from + long)?;
            let mut inside = from;
            let data = match kind {
                A => Data::Address(<[u8; 4]>::try_from(d).ok()?.into()),
                AAAA => Data::Address(<[u8; 16]>::try_from(d).ok()?.into()),
                PTR => Data::Points(read_name(b, &mut inside)?),
                SRV => {
                    inside += 6;
                    Data::At { port: word(from + 4)?, host: read_name(b, &mut inside)? }
                }
                TXT => Data::Text(d.to_vec()),
                _ => Data::Other,
            };
            at = from + long;
            p.records.push(Record { name, kind, lasts, only: class & TOP != 0, data });
        }
        Some(p)
    }
}
fn read_name(b: &[u8], at: &mut usize) -> Option<Name> {
    let (mut i, mut out, mut jumps, mut size) = (*at, Name::new(), 0, 0);
    loop {
        let n = *b.get(i)? as usize;
        match n & 0xc0 {
            0 if n == 0 => {
                if jumps == 0 {
                    *at = i + 1;
                }
                return Some(out);
            }
            0 => {
                size += n + 1;
                const LONGEST: usize = 255;
                if size > LONGEST {
                    return None;
                }
                out.push(String::from_utf8_lossy(b.get(i + 1..i + 1 + n)?).into_owned());
                i += 1 + n;
            }
            0xc0 => {
                if jumps == 0 {
                    *at = i + 2;
                }
                jumps += 1;
                // The rest is elsewhere, and never in a circle.
                const MOST: usize = 32;
                if jumps > MOST {
                    return None;
                }
                i = (n & 0x3f) << 8 | *b.get(i + 1)? as usize;
            }
            _ => return None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packets_are_written_and_read() {
        let service: Name = vec!["Küche 1.5".into(), "_x".into(), "_tcp".into(), "local".into()];
        let r = |kind, data| Record { name: service.clone(), kind, lasts: 120, only: true, data };
        let p = Packet {
            is_answer: true,
            asks: vec![(name("_x._tcp.local"), PTR)],
            records: vec![r(SRV, Data::At { host: name("box.local"), port: 8009 }), r(TXT, Data::Text(b"\x03a=1".to_vec())), Record { name: name("_x._tcp.local"), kind: PTR, lasts: 0, only: false, data: Data::Points(service.clone()) }, r(A, Data::Address([192, 0, 2, 7].into()))],
        };
        let b = p.bytes();
        assert_eq!(Packet::read(&b), Some(p));
        (0..b.len()).for_each(|n| assert!(Packet::read(&b[..n]).is_none()));
        // A name that goes on where another is, and one that goes round for ever.
        let mut b = vec![0, 0, 0x84, 0, 0, 1, 0, 1, 0, 0, 0, 0, 1, b'a', 5, b'l', b'o', b'c', b'a', b'l', 0, 0, 1, 0, 1];
        b.extend([1, b'b', 0xc0, 14, 0, 1, 0, 1, 0, 0, 0, 9, 0, 4, 10, 0, 0, 1]);
        assert_eq!(Packet::read(&b).unwrap().records[0].name, name("b.local"));
        b[27] = 0xc0;
        b[28] = 27;
        b[25] = 0xc0;
        b[26] = 25;
        assert!(Packet::read(&b).is_none());
    }
}
