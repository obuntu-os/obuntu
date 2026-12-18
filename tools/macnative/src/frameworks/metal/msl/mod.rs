//! Metal Shading Language (MSL) source-to-SPIR-V compiler with on-disk cache.
//!
//! Pipeline:
//! 1. Preprocess & lex (`lex::Pp`) with Metal predefined macros and user defines.
//! 2. Recursive-descent parse (`parse::Parser`) -> C++14/MSL AST (`ast::Item`).
//! 3. Semantic analysis, template instantiation, function constant folding,
//!    and SPIR-V 1.5 codegen (`codegen`).
//! 4. On-disk SPIR-V cache in `~/.cache/obuntu-mac/shaders/msl-<sha256>.spv`.

#![allow(dead_code)]

pub mod ast;
pub mod codegen;
pub mod lex;
pub mod parse;
pub mod types;

use super::abi::{CompiledFunc, ConstMap};
use super::gpu;
use std::path::PathBuf;

const CACHE_VER: &[u8] = b"obuntu-msl-spv-v27\0";

fn sha256(data: &[u8]) -> [u8; 32] {
    #[link(name = "crypto")]
    extern "C" {
        fn SHA256(d: *const u8, n: usize, md: *mut u8) -> *mut u8;
    }
    let mut o = [0u8; 32];
    unsafe { SHA256(data.as_ptr(), data.len(), o.as_mut_ptr()) };
    o
}

fn cache_file(key: &[u8]) -> PathBuf {
    let sum = sha256(key);
    let hex: String = sum.iter().map(|b| format!("{b:02x}")).collect();
    gpu::cache_dir().join(format!("msl-{hex}.spv"))
}

fn default_defines(user: &[(String, String)]) -> Vec<(String, String)> {
    let mut defs: Vec<(String, String)> = vec![
        ("__METAL_VERSION__".into(), "310".into()),
        ("__METAL_MACOS__".into(), "1".into()),
        ("METAL_STDLIB".into(), "1".into()),
        ("__HAVE_SIMDGROUP_MATRIX__".into(), "0".into()),
        ("__CLANG__".into(), "1".into()),
        ("__STDC__".into(), "1".into()),
        ("__CHAR_BIT__".into(), "8".into()),
        ("__SIZEOF_INT__".into(), "4".into()),
        ("__SIZEOF_FLOAT__".into(), "4".into()),
        ("__SIZEOF_SHORT__".into(), "2".into()),
        ("__SIZEOF_LONG__".into(), "8".into()),
        ("__SCHAR_MAX__".into(), "127".into()),
        ("__SHRT_MAX__".into(), "32767".into()),
        ("__INT_MAX__".into(), "2147483647".into()),
        ("__INT8_MAX__".into(), "127".into()),
        ("__INT16_MAX__".into(), "32767".into()),
        ("__INT32_MAX__".into(), "2147483647".into()),
        ("__INT64_MAX__".into(), "9223372036854775807ll".into()),
        ("__LONG_MAX__".into(), "9223372036854775807l".into()),
        ("__LONG_LONG_MAX__".into(), "9223372036854775807ll".into()),
        ("__UINT8_MAX__".into(), "255u".into()),
        ("__UINT16_MAX__".into(), "65535u".into()),
        ("__UINT32_MAX__".into(), "4294967295u".into()),
        ("__UINT_MAX__".into(), "4294967295u".into()),
        ("__UINT64_MAX__".into(), "18446744073709551615ull".into()),
        ("__FLT_MAX__".into(), "3.402823466e+38f".into()),
        ("__FLT_MIN__".into(), "1.175494351e-38f".into()),
        ("__FLT_EPSILON__".into(), "1.192092896e-07f".into()),
        ("__DBL_MAX__".into(), "1.7976931348623157e+308".into()),
        ("__DBL_MIN__".into(), "2.2250738585072014e-308".into()),
        ("__DBL_EPSILON__".into(), "2.2204460492503131e-16".into()),
        ("FLT_MAX".into(), "3.402823466e+38f".into()),
        ("FLT_MIN".into(), "1.175494351e-38f".into()),
        ("FLT_EPSILON".into(), "1.192092896e-07f".into()),
        ("HALF_MAX".into(), "65504.0h".into()),
        ("HALF_MIN".into(), "6.103515625e-5h".into()),
        ("SCHAR_MAX".into(), "127".into()),
        ("SCHAR_MIN".into(), "(-128)".into()),
        ("CHAR_MAX".into(), "127".into()),
        ("CHAR_MIN".into(), "(-128)".into()),
        ("UCHAR_MAX".into(), "255u".into()),
        ("SHRT_MAX".into(), "32767".into()),
        ("SHRT_MIN".into(), "(-32768)".into()),
        ("USHRT_MAX".into(), "65535u".into()),
        ("INT_MAX".into(), "2147483647".into()),
        ("INT_MIN".into(), "(-2147483647-1)".into()),
        ("UINT_MAX".into(), "4294967295u".into()),
        ("LONG_MAX".into(), "9223372036854775807l".into()),
        ("LONG_MIN".into(), "(-9223372036854775807l-1l)".into()),
        ("ULONG_MAX".into(), "18446744073709551615ul".into()),
        ("M_PI".into(), "3.14159265358979323846f".into()),
        ("M_PI_2".into(), "1.57079632679489661923f".into()),
        ("M_PI_4".into(), "0.78539816339744830962f".into()),
        ("M_1_PI".into(), "0.31830988618379067154f".into()),
        ("M_2_PI".into(), "0.63661977236758134308f".into()),
        ("M_SQRT2".into(), "1.41421356237309504880f".into()),
        ("M_SQRT1_2".into(), "0.70710678118654752440f".into()),
        ("M_E".into(), "2.71828182845904523536f".into()),
        ("M_LN2".into(), "0.69314718055994530942f".into()),
        ("M_LN10".into(), "2.30258509299404568402f".into()),
        ("M_PI_F".into(), "3.14159265358979323846f".into()),
        ("M_PI_2_F".into(), "1.57079632679489661923f".into()),
        ("M_PI_4_F".into(), "0.78539816339744830962f".into()),
        ("M_1_PI_F".into(), "0.31830988618379067154f".into()),
        ("M_2_PI_F".into(), "0.63661977236758134308f".into()),
        ("M_2_SQRTPI_F".into(), "1.12837916709551257390f".into()),
        ("M_SQRT2_F".into(), "1.41421356237309504880f".into()),
        ("M_SQRT1_2_F".into(), "0.70710678118654752440f".into()),
        ("M_E_F".into(), "2.71828182845904523536f".into()),
        ("M_LN2_F".into(), "0.69314718055994530942f".into()),
        ("M_LN10_F".into(), "2.30258509299404568402f".into()),
        ("M_LOG2E_F".into(), "1.44269504088896340736f".into()),
        ("M_LOG10E_F".into(), "0.43429448190325182765f".into()),
        ("INFINITY".into(), "(1.0f/0.0f)".into()),
        ("HUGE_VALF".into(), "(1.0f/0.0f)".into()),
        ("NAN".into(), "(0.0f/0.0f)".into()),
        ("NULL".into(), "0".into()),
    ];
    for (k, v) in user {
        defs.push((k.clone(), v.clone()));
    }
    defs
}

pub fn parse_source(src: &str, defines: &[(String, String)]) -> Result<Vec<std::rc::Rc<ast::Item>>, String> {
    let defs = default_defines(defines);
    let mut pp = lex::Pp::new(&defs);
    let toks = pp.run(src)?;
    let mut parser = parse::Parser::new(toks);
    parser.parse_unit()
}

fn cache_key_for(src: &str, defines: &[(String, String)], entry: &str, consts: &ConstMap) -> Vec<u8> {
    let mut key = Vec::with_capacity(src.len() + 128);
    key.extend_from_slice(CACHE_VER);
    key.extend_from_slice(entry.as_bytes());
    key.push(0);
    for (k, v) in defines {
        key.extend_from_slice(k.as_bytes());
        key.push(b'=');
        key.extend_from_slice(v.as_bytes());
        key.push(0);
    }
    key.extend_from_slice(&consts.fingerprint());
    key.push(0xff);
    key.extend_from_slice(src.as_bytes());
    key
}

fn read_cached_spv(path: &PathBuf) -> Option<Vec<u32>> {
    let bytes = std::fs::read(path).ok()?;
    if bytes.len() < 20 || bytes.len() % 4 != 0 || bytes[0..4] != 0x0723_0203u32.to_le_bytes() {
        return None;
    }
    Some(bytes.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect())
}

fn write_cached_spv(path: &PathBuf, spirv: &[u32]) {
    let bytes: Vec<u8> = spirv.iter().flat_map(|w| w.to_le_bytes()).collect();
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, &bytes).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

/// Compile every entry point (`vertex`, `fragment`, `kernel`) in `src`.
pub fn compile_library(src: &str, defines: &[(String, String)], consts: &ConstMap) -> Result<Vec<CompiledFunc>, String> {
    let items = parse_source(src, defines)?;
    let mut unit = types::Unit::from_items(&items, consts)?;
    let entries = unit.entry_names();
    let mut out = Vec::with_capacity(entries.len());
    for name in entries {
        let key = cache_key_for(src, defines, &name, consts);
        let path = cache_file(&key);
        let mut cf = unit.compile_entry(&name)?;
        if let Some(cached) = read_cached_spv(&path) {
            cf.spirv = cached;
        } else {
            write_cached_spv(&path, &cf.spirv);
        }
        out.push(cf);
    }
    Ok(out)
}

/// Compile a single named entry point with specialized `consts`.
pub fn compile_entry(src: &str, defines: &[(String, String)], entry: &str, consts: &ConstMap) -> Result<CompiledFunc, String> {
    let items = parse_source(src, defines)?;
    let mut unit = types::Unit::from_items(&items, consts)?;
    let key = cache_key_for(src, defines, entry, consts);
    let path = cache_file(&key);
    let mut cf = unit.compile_entry(entry)?;
    if let Some(cached) = read_cached_spv(&path) {
        cf.spirv = cached;
    } else {
        write_cached_spv(&path, &cf.spirv);
    }
    Ok(cf)
}
