//! The BOM store container: a block table, named variables and B-trees of block pairs.

pub fn u16le(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at.checked_add(2)?)?.try_into().ok()?))
}
pub fn u32le(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at.checked_add(4)?)?.try_into().ok()?))
}
fn u16be(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(b.get(at..at.checked_add(2)?)?.try_into().ok()?))
}
fn u32be(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

use crate::contents::Contents;

pub struct Bom {
    data: Contents,
    blocks: Vec<(usize, usize)>,
    variables: Vec<(String, usize)>,
}

impl Bom {
    pub fn parse(data: Contents) -> Option<Bom> {
        if data.get(..8)? != b"BOMStore" {
            return None;
        }
        let (index, vars) = (u32be(&data, 16)? as usize, u32be(&data, 24)? as usize);
        let count = u32be(&data, index)? as usize;
        if count > data.len() / 8 {
            return None;
        }
        let blocks = (0..count)
            .map(|i| Some((u32be(&data, index + 4 + i * 8)? as usize, u32be(&data, index + 8 + i * 8)? as usize)))
            .collect::<Option<Vec<_>>>()?;
        let mut variables = Vec::new();
        let mut at = vars + 4;
        for _ in 0..u32be(&data, vars)?.min(256) {
            let (block, len) = (u32be(&data, at)? as usize, *data.get(at + 4)? as usize);
            variables.push((String::from_utf8_lossy(data.get(at + 5..at + 5 + len)?).into_owned(), block));
            at += 5 + len;
        }
        Some(Bom { data, blocks, variables })
    }

    /// Distinguishes loaded stores (the address of their contents).
    pub fn identity(&self) -> usize {
        self.data.as_ptr() as usize
    }

    pub fn block(&self, i: usize) -> Option<&[u8]> {
        let &(at, len) = self.blocks.get(i)?;
        self.data.get(at..at.checked_add(len)?)
    }

    pub fn variable(&self, name: &str) -> Option<usize> {
        self.variables.iter().find(|(n, _)| n == name).map(|(_, b)| *b)
    }

    /// Key and value blocks of the tree stored in variable `name`, in order.
    pub fn tree(&self, name: &str) -> Vec<(usize, usize)> {
        self.walk(name).unwrap_or_default()
    }

    fn walk(&self, name: &str) -> Option<Vec<(usize, usize)>> {
        let root = self.block(self.variable(name)?)?;
        if root.get(..4)? != b"tree" {
            return None;
        }
        let mut page = self.block(u32be(root, 8)? as usize)?;
        // Down the leftmost edge to the first leaf, then along the leaves.
        let mut hops = 0;
        while u16be(page, 0)? == 0 {
            page = self.block(u32be(page, 12)? as usize)?;
            hops += 1;
            if hops > 32 {
                return None;
            }
        }
        let mut out = Vec::new();
        for _ in 0..self.blocks.len() + 1 {
            for i in 0..u16be(page, 2)? as usize {
                let (Some(v), Some(k)) = (u32be(page, 12 + i * 8), u32be(page, 16 + i * 8)) else { break };
                out.push((k as usize, v as usize));
            }
            match u32be(page, 4)? {
                0 => break,
                next => page = self.block(next as usize)?,
            }
        }
        Some(out)
    }
}
