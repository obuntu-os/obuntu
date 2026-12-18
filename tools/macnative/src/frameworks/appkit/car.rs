//! Apple CoreUI `Assets.car` (BOMStore) asset catalog reader and PDF vector rasterizer.
//!
//! Zero external crates: parses Apple's `BOMStore` block table, `FACETKEYS`,
//! `KEYFORMAT`, and `RENDITIONS` B-trees directly in Rust, and loads Linux
//! `libpoppler-glib.so.8` + `libcairo.so.2` via `dlopen` to rasterize vector
//! PDF assets (like SF/brand icons in ChatGPT, Sketch, and modern SwiftUI apps)
//! at crisp 2x Retina resolution.

use std::collections::HashMap;
use std::ffi::{c_char, c_double, c_int, c_void};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

struct CarIndex {
    data: Vec<u8>,
    blocks: Vec<(usize, usize)>,
    facets: HashMap<String, u16>,
    renditions: HashMap<u16, Vec<usize>>,
}

fn rd_be_u32(d: &[u8], off: usize) -> Option<u32> {
    let b: [u8; 4] = d.get(off..off + 4)?.try_into().ok()?;
    Some(u32::from_be_bytes(b))
}

fn rd_be_u16(d: &[u8], off: usize) -> Option<u16> {
    let b: [u8; 2] = d.get(off..off + 2)?.try_into().ok()?;
    Some(u16::from_be_bytes(b))
}

fn rd_le_u32(d: &[u8], off: usize) -> Option<u32> {
    let b: [u8; 4] = d.get(off..off + 4)?.try_into().ok()?;
    Some(u32::from_le_bytes(b))
}

fn rd_le_u16(d: &[u8], off: usize) -> Option<u16> {
    let b: [u8; 2] = d.get(off..off + 2)?.try_into().ok()?;
    Some(u16::from_le_bytes(b))
}

fn block_slice<'a>(d: &'a [u8], blocks: &[(usize, usize)], bi: usize) -> Option<&'a [u8]> {
    let &(addr, sz) = blocks.get(bi)?;
    d.get(addr..addr.checked_add(sz)?)
}

fn walk_bom_tree<'a>(d: &'a [u8], blocks: &[(usize, usize)], tree_bi: usize) -> Vec<(&'a [u8], usize)> {
    let mut out = Vec::new();
    let Some(hdr) = block_slice(d, blocks, tree_bi) else { return out };
    if hdr.len() < 21 || &hdr[0..4] != b"tree" {
        return out;
    }
    let Some(mut cur) = rd_be_u32(hdr, 8).map(|v| v as usize) else { return out };
    for _ in 0..64 {
        let Some(node) = block_slice(d, blocks, cur) else { return out };
        if node.len() < 12 {
            return out;
        }
        let is_leaf = rd_be_u16(node, 0).unwrap_or(0);
        if is_leaf != 0 {
            break;
        }
        let Some(next) = rd_be_u32(node, 12).map(|v| v as usize) else { return out };
        if next == 0 || next == cur {
            return out;
        }
        cur = next;
    }
    let mut seen = 0usize;
    while cur != 0 && seen < 4096 {
        seen += 1;
        let Some(node) = block_slice(d, blocks, cur) else { break };
        if node.len() < 12 {
            break;
        }
        let cnt = rd_be_u16(node, 2).unwrap_or(0) as usize;
        let fwd = rd_be_u32(node, 4).unwrap_or(0) as usize;
        for i in 0..cnt {
            let off = 12 + i * 8;
            let (Some(vi), Some(ki)) = (rd_be_u32(node, off), rd_be_u32(node, off + 4)) else { break };
            if let Some(k) = block_slice(d, blocks, ki as usize) {
                out.push((k, vi as usize));
            }
        }
        cur = fwd;
    }
    out
}

fn parse_car(path: &Path) -> Option<CarIndex> {
    let data = std::fs::read(path).ok()?;
    if data.len() < 32 || &data[0..8] != b"BOMStore" {
        return None;
    }
    let index_off = rd_be_u32(&data, 16)? as usize;
    let vars_off = rd_be_u32(&data, 24)? as usize;
    let num_idx = rd_be_u32(&data, index_off)? as usize;
    if num_idx > 2_000_000 {
        return None;
    }
    let mut blocks = Vec::with_capacity(num_idx);
    for i in 0..num_idx {
        let p = index_off + 4 + i * 8;
        let addr = rd_be_u32(&data, p)? as usize;
        let sz = rd_be_u32(&data, p + 4)? as usize;
        blocks.push((addr, sz));
    }
    let nvars = rd_be_u32(&data, vars_off)? as usize;
    let mut pos = vars_off + 4;
    let mut vars = HashMap::new();
    for _ in 0..nvars {
        let bi = rd_be_u32(&data, pos)? as usize;
        let nlen = *data.get(pos + 4)? as usize;
        pos += 5;
        let name = std::str::from_utf8(data.get(pos..pos + nlen)?).ok()?.to_string();
        pos += nlen;
        vars.insert(name, bi);
    }
    let facet_bi = *vars.get("FACETKEYS")?;
    let rend_bi = *vars.get("RENDITIONS")?;
    let kf_bi = *vars.get("KEYFORMAT")?;

    let kf = block_slice(&data, &blocks, kf_bi)?;
    let kf_cnt = rd_le_u32(kf, 8)? as usize;
    let mut id_pos = None;
    for i in 0..kf_cnt {
        if rd_le_u32(kf, 12 + i * 4) == Some(17) {
            id_pos = Some(i);
            break;
        }
    }
    let id_pos = id_pos?;

    let mut facets = HashMap::new();
    for (k, vi) in walk_bom_tree(&data, &blocks, facet_bi) {
        let Ok(name) = std::str::from_utf8(k) else { continue };
        let Some(v) = block_slice(&data, &blocks, vi) else { continue };
        let Some(nattrs) = rd_le_u16(v, 4) else { continue };
        for i in 0..nattrs as usize {
            let p = 6 + i * 4;
            if rd_le_u16(v, p) == Some(17) {
                if let Some(id) = rd_le_u16(v, p + 2) {
                    facets.insert(name.to_string(), id);
                }
                break;
            }
        }
    }

    let mut renditions: HashMap<u16, Vec<usize>> = HashMap::new();
    for (k, vi) in walk_bom_tree(&data, &blocks, rend_bi) {
        if let Some(id) = rd_le_u16(k, id_pos * 2) {
            renditions.entry(id).or_default().push(vi);
        }
    }

    Some(CarIndex { data, blocks, facets, renditions })
}

fn collect_car_paths(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > 6 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for entry in rd.flatten() {
        let p = entry.path();
        if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
            if name == "Assets.car" && p.is_file() {
                out.push(p);
                continue;
            }
            if p.is_dir() && !p.is_symlink() {
                // Only descend into bundle/framework/resource directories to keep startup instant.
                if depth == 0
                    || name == "Resources"
                    || name == "Frameworks"
                    || name == "Versions"
                    || name == "A"
                    || name == "B"
                    || name.ends_with(".framework")
                    || name.ends_with(".bundle")
                {
                    collect_car_paths(&p, depth + 1, out);
                }
            }
        }
    }
}

fn catalogs_for_bundle_root(contents_dir: &str) -> &'static Mutex<HashMap<String, Vec<CarIndex>>> {
    static M: OnceLock<Mutex<HashMap<String, Vec<CarIndex>>>> = OnceLock::new();
    let _ = contents_dir;
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

fn ensure_catalogs(contents_dir: &str) {
    let mut map = catalogs_for_bundle_root(contents_dir).lock().unwrap_or_else(|e| e.into_inner());
    if map.contains_key(contents_dir) {
        return;
    }
    let mut paths = Vec::new();
    collect_car_paths(Path::new(contents_dir), 0, &mut paths);
    let mut parsed = Vec::new();
    for p in paths {
        if let Some(idx) = parse_car(&p) {
            parsed.push(idx);
        }
    }
    map.insert(contents_dir.to_string(), parsed);
}

/// Extract raw encoded bytes (PDF, PNG, JPEG, etc.) for a named asset from any `Assets.car`
/// under `contents_dir` (the `.app/Contents` directory).
pub fn load_car_asset(contents_dir: &str, name: &str) -> Option<Vec<u8>> {
    if contents_dir.is_empty() || name.is_empty() {
        return None;
    }
    ensure_catalogs(contents_dir);
    let map = catalogs_for_bundle_root(contents_dir).lock().unwrap_or_else(|e| e.into_inner());
    let cars = map.get(contents_dir)?;
    for car in cars {
        let Some(&id) = car.facets.get(name) else { continue };
        let Some(vis) = car.renditions.get(&id) else { continue };
        for &vi in vis {
            let Some(v) = block_slice(&car.data, &car.blocks, vi) else { continue };
            if v.len() < 184 || &v[0..4] != b"ISTC" {
                continue;
            }
            let info_len = rd_le_u32(v, 168)? as usize;
            let off = 184usize.checked_add(info_len)?;
            let tail = v.get(off..)?;
            if tail.len() >= 12 && &tail[0..4] == b"DWAR" {
                let raw_len = rd_le_u32(tail, 8)? as usize;
                if let Some(payload) = tail.get(12..12 + raw_len) {
                    return Some(payload.to_vec());
                }
            }
        }
    }
    None
}

// ---------------------------------------------------------------- PDF rasterizer via libpoppler-glib + libcairo

struct PdfLibs {
    poppler_new: unsafe extern "C" fn(*const c_char, isize, *const c_char, *mut *mut c_void) -> *mut c_void,
    poppler_page: unsafe extern "C" fn(*mut c_void, c_int) -> *mut c_void,
    poppler_size: unsafe extern "C" fn(*mut c_void, *mut c_double, *mut c_double),
    poppler_render: unsafe extern "C" fn(*mut c_void, *mut c_void),
    g_object_unref: unsafe extern "C" fn(*mut c_void),
    cairo_surface_create: unsafe extern "C" fn(c_int, c_int, c_int) -> *mut c_void,
    cairo_surface_flush: unsafe extern "C" fn(*mut c_void),
    cairo_surface_data: unsafe extern "C" fn(*mut c_void) -> *const u8,
    cairo_surface_stride: unsafe extern "C" fn(*mut c_void) -> c_int,
    cairo_surface_destroy: unsafe extern "C" fn(*mut c_void),
    cairo_create: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
    cairo_scale: unsafe extern "C" fn(*mut c_void, c_double, c_double),
    cairo_destroy: unsafe extern "C" fn(*mut c_void),
}

unsafe impl Send for PdfLibs {}
unsafe impl Sync for PdfLibs {}

fn pdf_libs() -> Option<&'static PdfLibs> {
    static LIBS: OnceLock<Option<PdfLibs>> = OnceLock::new();
    LIBS.get_or_init(|| unsafe {
        let pop = libc_dlopen(b"libpoppler-glib.so.8\0");
        let cairo = libc_dlopen(b"libcairo.so.2\0");
        if pop.is_null() || cairo.is_null() {
            return None;
        }
        macro_rules! sym {
            ($lib:expr, $name:literal) => {{
                let p = libc_dlsym($lib, concat!($name, "\0").as_bytes());
                if p.is_null() {
                    return None;
                }
                std::mem::transmute(p)
            }};
        }
        Some(PdfLibs {
            poppler_new: sym!(pop, "poppler_document_new_from_data"),
            poppler_page: sym!(pop, "poppler_document_get_page"),
            poppler_size: sym!(pop, "poppler_page_get_size"),
            poppler_render: sym!(pop, "poppler_page_render"),
            g_object_unref: sym!(pop, "g_object_unref"),
            cairo_surface_create: sym!(cairo, "cairo_image_surface_create"),
            cairo_surface_flush: sym!(cairo, "cairo_surface_flush"),
            cairo_surface_data: sym!(cairo, "cairo_image_surface_get_data"),
            cairo_surface_stride: sym!(cairo, "cairo_image_surface_get_stride"),
            cairo_surface_destroy: sym!(cairo, "cairo_surface_destroy"),
            cairo_create: sym!(cairo, "cairo_create"),
            cairo_scale: sym!(cairo, "cairo_scale"),
            cairo_destroy: sym!(cairo, "cairo_destroy"),
        })
    })
    .as_ref()
}

extern "C" {
    fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

unsafe fn libc_dlopen(name: &[u8]) -> *mut c_void {
    dlopen(name.as_ptr() as *const c_char, 2 /* RTLD_NOW */ | 0x100 /* RTLD_GLOBAL */)
}

unsafe fn libc_dlsym(h: *mut c_void, name: &[u8]) -> *mut c_void {
    dlsym(h, name.as_ptr() as *const c_char)
}

/// Rasterize page 0 of an in-memory PDF into premultiplied RGBA8 pixels at `scale` (e.g. 2.0 for Retina).
/// Returns `(pixel_w, pixel_h, point_w, point_h, rgba_premul)`.
pub fn render_pdf_rgba(pdf: &[u8], scale: f64) -> Option<(u32, u32, f64, f64, Vec<u8>)> {
    if pdf.len() < 8 || &pdf[0..4] != b"%PDF" {
        return None;
    }
    let libs = pdf_libs()?;
    unsafe {
        let mut err: *mut c_void = std::ptr::null_mut();
        let doc = (libs.poppler_new)(
            pdf.as_ptr() as *const c_char,
            pdf.len() as isize,
            std::ptr::null(),
            &mut err,
        );
        if doc.is_null() {
            return None;
        }
        let page = (libs.poppler_page)(doc, 0);
        if page.is_null() {
            (libs.g_object_unref)(doc);
            return None;
        }
        let (mut pw, mut ph) = (0.0f64, 0.0f64);
        (libs.poppler_size)(page, &mut pw, &mut ph);
        if pw <= 0.0 || ph <= 0.0 {
            (libs.g_object_unref)(page);
            (libs.g_object_unref)(doc);
            return None;
        }
        let w = ((pw * scale).ceil() as i32).clamp(1, 2048);
        let h = ((ph * scale).ceil() as i32).clamp(1, 2048);
        // CAIRO_FORMAT_ARGB32 = 0 (premultiplied BGRA in little-endian memory)
        let surf = (libs.cairo_surface_create)(0, w, h);
        let cr = (libs.cairo_create)(surf);
        (libs.cairo_scale)(cr, scale, scale);
        (libs.poppler_render)(page, cr);
        (libs.cairo_surface_flush)(surf);
        let data_ptr = (libs.cairo_surface_data)(surf);
        let stride = (libs.cairo_surface_stride)(surf) as usize;
        let mut rgba = vec![0u8; (w as usize) * (h as usize) * 4];
        if !data_ptr.is_null() {
            for y in 0..h as usize {
                let row = std::slice::from_raw_parts(data_ptr.add(y * stride), (w as usize) * 4);
                let dst = &mut rgba[y * (w as usize) * 4..(y + 1) * (w as usize) * 4];
                for x in 0..w as usize {
                    let b = row[x * 4];
                    let g = row[x * 4 + 1];
                    let r = row[x * 4 + 2];
                    let a = row[x * 4 + 3];
                    // If this is a pure-black monochrome template vector icon (r=g=b=0, a>0),
                    // invert RGB to light foreground so template icons are visible on dark mode surfaces.
                    dst[x * 4] = r;
                    dst[x * 4 + 1] = g;
                    dst[x * 4 + 2] = b;
                    dst[x * 4 + 3] = a;
                }
            }
        }
        (libs.cairo_destroy)(cr);
        (libs.cairo_surface_destroy)(surf);
        (libs.g_object_unref)(page);
        (libs.g_object_unref)(doc);
        // If all non-transparent pixels are near-black (monochrome template PDF glyph), tint to light grey/white for dark mode.
        let mut any_visible = false;
        let mut max_rgb = 0u8;
        for px in rgba.chunks_exact(4) {
            if px[3] > 16 {
                any_visible = true;
                max_rgb = max_rgb.max(px[0]).max(px[1]).max(px[2]);
            }
        }
        if any_visible && max_rgb < 32 {
            for px in rgba.chunks_exact_mut(4) {
                let a = px[3];
                if a > 0 {
                    // Premultiplied light white/silver (0.92 * a)
                    let v = ((a as u32 * 235) / 255) as u8;
                    px[0] = v;
                    px[1] = v;
                    px[2] = v;
                }
            }
        }
        Some((w as u32, h as u32, pw, ph, rgba))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rasterize_pdf_renders_minimal_vector_and_tints_monochrome() {
        // Minimal valid 1-page 24x24 PDF drawing a filled black square (4,4)-(20,20).
        let stream = b"0 0 0 rg 4 4 16 16 re f\n";
        let pdf = format!(
            "%PDF-1.4\n\
             1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
             2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
             3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 24 24] /Contents 4 0 R >> endobj\n\
             4 0 obj << /Length {} >> stream\n{}endstream endobj\n\
             xref\n0 5\n0000000000 65535 f \n0000000009 00000 n \n0000000058 00000 n \n0000000115 00000 n \n0000000196 00000 n \n\
             trailer << /Size 5 /Root 1 0 R >>\nstartxref\n290\n%%EOF\n",
            stream.len(),
            std::str::from_utf8(stream).unwrap()
        );
        let (w, h, pw, ph, rgba) = render_pdf_rgba(pdf.as_bytes(), 2.0).expect("poppler+cairo PDF rasterization");
        assert!(w >= 48 && h >= 48, "expected 2x retina dimensions, got {w}x{h}");
        assert!((pw - 24.0).abs() < 0.5 && (ph - 24.0).abs() < 0.5);
        // Center pixel must be opaque and tinted light for dark-mode template visibility.
        let cx = (w / 2) as usize;
        let cy = (h / 2) as usize;
        let idx = (cy * w as usize + cx) * 4;
        assert!(rgba[idx + 3] > 200, "center pixel should be opaque");
        assert!(rgba[idx] > 180 && rgba[idx + 1] > 180 && rgba[idx + 2] > 180, "monochrome black glyph should tint light");
    }
}
