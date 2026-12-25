//! What a HID device says of its reports: which bits of which report are which button.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Input = 0,
    Output = 1,
    Feature = 2,
}
#[derive(Clone, Debug)]
pub struct Element {
    /// `IOHIDElementType`.
    pub what: u32,
    /// None for a collection.
    pub kind: Option<Kind>,
    /// What sort of collection it is.
    pub collection: u32,
    pub page: u32,
    pub usage: u32,
    pub report: u8,
    /// Where in the report, without the byte that numbers it, and how many bits.
    pub at: usize,
    pub bits: u32,
    pub count: u32,
    /// Bits of the main item: array, relative, wraps and so on.
    pub flags: u32,
    pub logical: (i32, i32),
    pub physical: (i32, i32),
    pub unit: u32,
    pub exponent: u32,
    pub parent: Option<usize>,
}
const VARIABLE: u32 = 2;
impl Element {
    pub fn is_array(&self) -> bool {
        self.kind.is_some() && self.flags & VARIABLE == 0
    }
}
const COLLECTION: u32 = 513;

#[derive(Default, Debug)]
pub struct Descriptor {
    pub elements: Vec<Element>,
    /// Bits of each report, by kind and number.
    pub reports: Vec<(Kind, u8, usize)>,
    pub numbered: bool,
}
impl Descriptor {
    /// Bytes of the longest report of a kind, with the byte that numbers it.
    pub fn longest(&self, kind: Kind) -> usize {
        let bits = self.reports.iter().filter(|r| r.0 == kind).map(|r| r.2).max();
        bits.map_or(0, |b| b.div_ceil(8) + self.numbered as usize)
    }
    pub fn bits(&self, kind: Kind, report: u8) -> usize {
        self.reports.iter().find(|r| (r.0, r.1) == (kind, report)).map_or(0, |r| r.2)
    }
    /// The uses of the outermost collections.
    pub fn uses(&self) -> Vec<(u32, u32)> {
        self.elements.iter().filter(|e| e.what == COLLECTION && e.parent.is_none()).map(|e| (e.page, e.usage)).collect()
    }

    pub fn read(d: &[u8]) -> Descriptor {
        #[derive(Clone, Default)]
        struct Global {
            page: u32,
            logical: (i32, i32),
            physical: (i32, i32),
            unit: u32,
            exponent: u32,
            bits: u32,
            count: u32,
            report: u8,
            /// The largest number again, for a field that has none below zero.
            most: u32,
        }
        let (mut out, mut g, mut kept) = (Descriptor::default(), Global::default(), Vec::new());
        let (mut usages, mut from, mut open): (Vec<(u32, u32)>, Option<(u32, u32)>, Vec<usize>) = (Vec::new(), None, Vec::new());
        let mut i = 0;
        while i < d.len() {
            const LONG: u8 = 0xfe;
            if d[i] == LONG {
                i += 3 + d.get(i + 1).copied().unwrap_or(0) as usize;
                continue;
            }
            let size = [0, 1, 2, 4][(d[i] & 3) as usize];
            let (tag, Some(data)) = (d[i] & 0xfc, d.get(i + 1..i + 1 + size)) else { break };
            i += 1 + size;
            let n = data.iter().rev().fold(0u32, |n, b| n << 8 | *b as u32);
            let signed = match size {
                1 => n as i8 as i32,
                2 => n as i16 as i32,
                _ => n as i32,
            };
            // A usage of four bytes has its page in it.
            let usage = |page: u32| if size == 4 { (n >> 16, n & 0xffff) } else { (page, n) };
            const MOST_USAGES: u32 = 1024;
            match tag {
                0x04 => g.page = n,
                0x14 => g.logical.0 = signed,
                0x24 => (g.logical.1, g.most) = (signed, n),
                0x34 => g.physical.0 = signed,
                0x44 => g.physical.1 = signed,
                0x54 => g.exponent = n,
                0x64 => g.unit = n,
                0x74 => g.bits = n,
                0x84 => (g.report, out.numbered) = (n as u8, true),
                0x94 => g.count = n,
                0xa4 => kept.push(g.clone()),
                0xb4 => g = kept.pop().unwrap_or_default(),
                0x08 => usages.push(usage(g.page)),
                0x18 => from = Some(usage(g.page)),
                0x28 => {
                    if let (Some((page, first)), (_, last)) = (from.take(), usage(g.page)) {
                        usages.extend((first..=last.min(first.saturating_add(MOST_USAGES))).map(|u| (page, u)));
                    }
                }
                0xa0 => {
                    let (page, usage) = usages.first().copied().unwrap_or((g.page, 0));
                    let parent = open.last().copied();
                    open.push(out.elements.len());
                    out.elements.push(Element { what: COLLECTION, kind: None, collection: n, page, usage, report: g.report, at: 0, bits: 0, count: 0, flags: 0, logical: (0, 0), physical: (0, 0), unit: 0, exponent: 0, parent });
                }
                0xc0 => {
                    open.pop();
                }
                0x80 | 0x90 | 0xb0 => {
                    let kind = [Kind::Input, Kind::Output, Kind::Feature][match tag {
                        0x80 => 0,
                        0x90 => 1,
                        _ => 2,
                    }];
                    let r = match out.reports.iter().position(|r| (r.0, r.1) == (kind, g.report)) {
                        Some(r) => r,
                        None => {
                            out.reports.push((kind, g.report, 0));
                            out.reports.len() - 1
                        }
                    };
                    let at = out.reports[r].2;
                    const LONGEST: u32 = 1 << 20;
                    if g.bits.saturating_mul(g.count) > LONGEST {
                        break;
                    }
                    out.reports[r].2 += (g.bits * g.count) as usize;
                    const CONSTANT: u32 = 1;
                    if n & CONSTANT == 0 {
                        let logical = if g.logical.0 >= 0 && g.logical.1 < g.logical.0 { (g.logical.0, g.most as i32) } else { g.logical };
                        let physical = if g.physical == (0, 0) { logical } else { g.physical };
                        let array = n & VARIABLE == 0;
                        let new = |(page, usage): (u32, u32), at: usize, count: u32| Element {
                            what: what(kind, page, usage, g.bits, array),
                            kind: Some(kind),
                            collection: 0,
                            page,
                            usage,
                            report: g.report,
                            at,
                            bits: g.bits,
                            count,
                            flags: n,
                            logical,
                            physical,
                            unit: g.unit,
                            exponent: g.exponent,
                            parent: open.last().copied(),
                        };
                        if array {
                            // Each field says which of them is pressed.
                            out.elements.extend(usages.iter().map(|&u| new(u, at, g.count)));
                        } else if usages.len() <= 1 && g.count > 1 && g.bits == 8 {
                            // One thing of many bytes.
                            let u = usages.first().copied().unwrap_or((g.page, 0));
                            out.elements.push(Element { bits: g.bits * g.count, count: 1, ..new(u, at, 1) });
                        } else {
                            for i in 0..g.count {
                                // The last goes for the rest.
                                let u = usages.get(i as usize).or(usages.last()).copied().unwrap_or((g.page, 0));
                                out.elements.push(new(u, at + (i * g.bits) as usize, 1));
                            }
                        }
                    }
                }
                _ => {}
            }
            // Main items use up what was said of them alone.
            if d[i - 1 - size] & 0x0c == 0 {
                usages.clear();
                from = None;
            }
        }
        out
    }

    /// The numbers in a report without the byte that numbers it, by element: those of `kind`
    /// in `report`.
    pub fn values(&self, kind: Kind, report: u8, data: &[u8]) -> Vec<(usize, i64)> {
        let mine = self.elements.iter().enumerate().filter(|(_, e)| e.kind == Some(kind) && e.report == report);
        mine.filter(|(_, e)| e.at + e.bits as usize <= data.len() * 8).map(|(i, e)| (i, self.value(i, e, data))).collect()
    }
    fn value(&self, index: usize, e: &Element, data: &[u8]) -> i64 {
        if !e.is_array() {
            let n = field(data, e.at, e.bits.min(64));
            return if e.logical.0 < 0 { signed(n, e.bits) } else { n as i64 };
        }
        // Which of the array's own this is; the first is at its least number.
        let first = self.elements[..index].iter().rposition(|x| x.at != e.at || x.report != e.report || x.kind != e.kind || !x.is_array()).map_or(0, |i| i + 1);
        let own = e.logical.0 as i64 + (index - first) as i64;
        let fields = (0..e.count as usize).map(|i| e.at + i * e.bits as usize).filter(|at| at + e.bits as usize <= data.len() * 8);
        fields.map(|at| field(data, at, e.bits)).any(|n| n as i64 == own) as i64
    }
    /// Puts a number in a report's place for an element.
    pub fn put(&self, index: usize, value: i64, data: &mut [u8]) {
        let e = &self.elements[index];
        for b in 0..e.bits.min(64) as usize {
            let at = e.at + b;
            if let Some(byte) = data.get_mut(at / 8) {
                *byte = *byte & !(1 << (at % 8)) | ((value >> b & 1) as u8) << (at % 8);
            }
        }
    }
}
fn field(data: &[u8], at: usize, bits: u32) -> u64 {
    (0..bits.min(64) as usize).fold(0, |n, b| n | ((data[(at + b) / 8] >> ((at + b) % 8) & 1) as u64) << b)
}
fn signed(n: u64, bits: u32) -> i64 {
    let unused = 64 - bits.clamp(1, 64);
    (n << unused) as i64 >> unused
}
fn what(kind: Kind, page: u32, usage: u32, bits: u32, array: bool) -> u32 {
    const GENERIC: u32 = 1;
    const KEYBOARD: u32 = 7;
    const BUTTON: u32 = 9;
    match kind {
        Kind::Output => 129,
        Kind::Feature => 257,
        Kind::Input if array && page == KEYBOARD => 4,
        Kind::Input if page == BUTTON || bits == 1 => 2,
        Kind::Input if page == GENERIC && (0x30..=0x38).contains(&usage) => 3,
        Kind::Input => 1,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A headset: off the hook and muted as buttons, its lamps, and volume keys as an array.
    pub const HEADSET: &[u8] = &[
        0x05, 0x0b, 0x09, 0x05, 0xa1, 0x01, 0x85, 0x02, 0x05, 0x0b, 0x15, 0x00, 0x25, 0x01, 0x09, 0x20, 0x09, 0x2f, 0x75, 0x01, 0x95, 0x02, 0x81, 0x02, 0x95, 0x06, 0x81, 0x03, //
        0x05, 0x08, 0x09, 0x17, 0x09, 0x09, 0x95, 0x02, 0x91, 0x02, 0x95, 0x06, 0x91, 0x03, 0xc0, //
        0x05, 0x0c, 0x09, 0x01, 0xa1, 0x01, 0x85, 0x01, 0x15, 0x01, 0x25, 0x02, 0x19, 0xe9, 0x29, 0xea, 0x75, 0x08, 0x95, 0x01, 0x81, 0x00, 0xc0,
    ];

    #[test]
    fn a_headset_is_read() {
        let d = Descriptor::read(HEADSET);
        assert_eq!((d.uses(), d.numbered), (vec![(0x0b, 5), (0x0c, 1)], true));
        let named: Vec<_> = d.elements.iter().filter(|e| e.kind.is_some()).map(|e| (e.page, e.usage, e.what, e.at, e.report)).collect();
        assert_eq!(named, [(0x0b, 0x20, 2, 0, 2), (0x0b, 0x2f, 2, 1, 2), (8, 0x17, 129, 0, 2), (8, 9, 129, 1, 2), (0x0c, 0xe9, 1, 0, 1), (0x0c, 0xea, 1, 0, 1)]);
        assert_eq!((d.longest(Kind::Input), d.longest(Kind::Output), d.longest(Kind::Feature)), (2, 2, 0));
        let of = |r, b: &[u8]| d.values(Kind::Input, r, b).into_iter().map(|v| v.1).collect::<Vec<_>>();
        assert_eq!((of(2, &[0b10]), of(1, &[2]), of(1, &[0])), (vec![0, 1], vec![0, 1], vec![0, 0]));
        let lamp = d.elements.iter().position(|e| (e.page, e.usage) == (8, 9)).unwrap();
        let mut b = [0u8];
        d.put(lamp, 1, &mut b);
        assert_eq!(b, [0b10]);
    }

    #[test]
    fn numbers_have_signs_and_odd_places() {
        // Twelve bits each, from -2048; and what is cut short is not read.
        let d = Descriptor::read(&[0x05, 1, 0x09, 2, 0xa1, 1, 0x16, 0x00, 0xf8, 0x26, 0xff, 0x07, 0x09, 0x30, 0x09, 0x31, 0x75, 12, 0x95, 2, 0x81, 6, 0xc0]);
        assert_eq!(d.values(Kind::Input, 0, &[0xff, 0x1f, 0x00]), [(1, -1), (2, 1)]);
        assert_eq!(d.values(Kind::Input, 0, &[0xff, 0x1f]).len(), 1);
        assert_eq!((d.elements[1].what, d.elements[1].logical), (3, (-2048, 2047)));
        Descriptor::read(&[0x05]);
        Descriptor::read(&[0xfe, 200]);
        assert!(Descriptor::read(&[0x75, 0xff, 0x97, 0xff, 0xff, 0xff, 0x7f, 0x81, 2]).elements.is_empty());
    }
}
