//! Compiled Metal shaders kept on disk, so an app compiles each one once ever, not once per launch.
//!
//! An entry holds everything the compiler produced (SPIR-V and reflection), found by a hash of
//! the source, so a hit skips parsing and code generation. Entries live in a folder named after
//! the shader compiler's own source: a new compiler never reads an old one's output.

use super::abi::{CompiledFunc, FuncConstDecl, Stage, VertexAttr};
use super::gpu;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

/// Hash of the shader compiler's source files (build.rs).
const COMPILER: &str = env!("OBUNTU_MAC_SHADER_COMPILER");
const MAGIC: &[u8; 8] = b"OBSHDR01";

fn dir() -> &'static Path {
    static D: OnceLock<PathBuf> = OnceLock::new();
    D.get_or_init(|| {
        let root = gpu::cache_dir();
        let mine = root.join(format!("c-{COMPILER}"));
        let _ = std::fs::create_dir_all(&mine);
        // Entries of other compiler versions can never be used again.
        std::thread::spawn({
            let mine = mine.clone();
            move || {
                for e in std::fs::read_dir(root).into_iter().flatten().flatten() {
                    let (path, name) = (e.path(), e.file_name().to_string_lossy().into_owned());
                    if path.is_dir() && name.starts_with("c-") && path != mine {
                        let _ = std::fs::remove_dir_all(path);
                    } else if name.ends_with(".spv") {
                        let _ = std::fs::remove_file(path);
                    }
                }
            }
        });
        mine
    })
}

pub fn path_for(sum: &[u8; 32]) -> PathBuf {
    let hex: String = sum.iter().map(|b| format!("{b:02x}")).collect();
    dir().join(hex)
}

/// Write by rename, under a name no other thread or process uses.
fn write_file(path: &Path, data: &[u8]) {
    static N: AtomicU64 = AtomicU64::new(0);
    let tmp = path.with_extension(format!("{}-{}.tmp", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    if std::fs::write(&tmp, data).is_err() || std::fs::rename(&tmp, path).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

struct Out(Vec<u8>);
impl Out {
    fn u32(&mut self, v: u32) { self.0.extend_from_slice(&v.to_le_bytes()) }
    fn u64(&mut self, v: u64) { self.0.extend_from_slice(&v.to_le_bytes()) }
    fn words(&mut self, v: &[u32]) {
        self.u32(v.len() as u32);
        v.iter().for_each(|w| self.u32(*w));
    }
    fn str(&mut self, s: &str) {
        self.u32(s.len() as u32);
        self.0.extend_from_slice(s.as_bytes());
    }
}

struct In<'a>(&'a [u8]);
impl<'a> In<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (a, b) = self.0.split_at_checked(n)?;
        self.0 = b;
        Some(a)
    }
    fn u32(&mut self) -> Option<u32> { Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?)) }
    fn u64(&mut self) -> Option<u64> { Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?)) }
    fn words(&mut self) -> Option<Vec<u32>> {
        let n = self.u32()? as usize;
        Some(self.take(n.checked_mul(4)?)?.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect())
    }
    fn str(&mut self) -> Option<String> {
        let n = self.u32()? as usize;
        String::from_utf8(self.take(n)?.to_vec()).ok()
    }
}

fn encode(funcs: &[CompiledFunc]) -> Vec<u8> {
    let mut o = Out(MAGIC.to_vec());
    o.u32(funcs.len() as u32);
    for f in funcs {
        o.str(&f.name);
        o.u32(match f.stage { Stage::Vertex => 0, Stage::Fragment => 1, Stage::Compute => 2 });
        o.words(&f.spirv);
        f.local_size.iter().for_each(|v| o.u32(*v));
        o.u32(f.bindless as u32);
        o.u32(f.vertex_attrs.len() as u32);
        for a in &f.vertex_attrs {
            o.str(&a.name);
            o.u32(a.index);
            o.u64(a.data_type);
        }
        o.u32(f.func_consts.len() as u32);
        for c in &f.func_consts {
            o.str(&c.name);
            o.u32(c.index);
            o.u64(c.data_type);
            o.u32(c.required as u32);
        }
        o.words(&f.buffers_used);
        o.words(&f.textures_used);
        o.words(&f.samplers_used);
    }
    let sum = super::msl::sha256(&o.0);
    o.0.extend_from_slice(&sum);
    o.0
}

fn decode(data: &[u8]) -> Option<Vec<CompiledFunc>> {
    let (body, sum) = data.split_at_checked(data.len().checked_sub(32)?)?;
    if super::msl::sha256(body) != sum {
        return None;
    }
    let mut i = In(body);
    if i.take(8)? != MAGIC {
        return None;
    }
    (0..i.u32()?)
        .map(|_| {
            Some(CompiledFunc {
                name: i.str()?,
                stage: match i.u32()? { 0 => Stage::Vertex, 1 => Stage::Fragment, _ => Stage::Compute },
                spirv: i.words()?,
                local_size: [i.u32()?, i.u32()?, i.u32()?],
                bindless: i.u32()? != 0,
                vertex_attrs: (0..i.u32()?).map(|_| Some(VertexAttr { name: i.str()?, index: i.u32()?, data_type: i.u64()? })).collect::<Option<_>>()?,
                func_consts: (0..i.u32()?)
                    .map(|_| Some(FuncConstDecl { name: i.str()?, index: i.u32()?, data_type: i.u64()?, required: i.u32()? != 0 }))
                    .collect::<Option<_>>()?,
                buffers_used: i.words()?,
                textures_used: i.words()?,
                samplers_used: i.words()?,
            })
        })
        .collect()
}

/// The stored result for `key`, or `compile`'s, which is then stored.
pub fn get_or_compile(key: &[u8], compile: impl FnOnce() -> Result<Vec<CompiledFunc>, String>) -> Result<Vec<CompiledFunc>, String> {
    let path = path_for(&super::msl::sha256(key));
    if let Some(hit) = std::fs::read(&path).ok().and_then(|d| decode(&d)) {
        return Ok(hit);
    }
    let funcs = compile()?;
    write_file(&path, &encode(&funcs));
    Ok(funcs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stored_shader_is_not_compiled_again() {
        let f = CompiledFunc {
            name: "frag".into(),
            stage: Stage::Fragment,
            spirv: vec![0x0723_0203, 7, 9],
            local_size: [1, 2, 3],
            bindless: true,
            vertex_attrs: vec![VertexAttr { name: "pos".into(), index: 4, data_type: 31 }],
            func_consts: vec![FuncConstDecl { name: "k".into(), index: 2, data_type: 53, required: true }],
            buffers_used: vec![0, 5],
            textures_used: vec![1],
            samplers_used: vec![],
        };
        let key = format!("shader-cache-test-{}-{:?}", std::process::id(), std::time::SystemTime::now());
        let want = format!("{f:?}");
        let first = get_or_compile(key.as_bytes(), || Ok(vec![f])).unwrap();
        let second = get_or_compile(key.as_bytes(), || panic!("compiled again")).unwrap();
        assert_eq!(format!("{:?}", first[0]), want);
        assert_eq!(format!("{:?}", second[0]), want);

        // A damaged entry is compiled again, not used
        let path = path_for(&crate::frameworks::metal::msl::sha256(key.as_bytes()));
        let mut data = std::fs::read(&path).unwrap();
        data[20] ^= 1;
        std::fs::write(&path, &data).unwrap();
        assert!(get_or_compile(key.as_bytes(), || Err("recompiled".into())).is_err());
        let _ = std::fs::remove_file(path);
    }
}
