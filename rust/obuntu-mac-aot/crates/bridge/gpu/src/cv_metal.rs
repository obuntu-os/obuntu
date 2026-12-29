//! CoreVideo's Metal textures: a plane of a pixel buffer as a texture, without a copy where the
//! buffer is in a surface.

use obuntu_abi_foundation::support::*;
use obuntu_abi_foundation::toll_free::add_type;
use obuntu_bridge_surface::pixels;
use std::collections::HashMap;
use std::sync::Mutex;

const CACHE: &str = "_ObuntuMetalTextureCache";
const TEXTURE: &str = "_ObuntuMetalTexture";
const CACHE_TYPE: usize = 303;
const TEXTURE_TYPE: usize = 304;
const DONE: i32 = 0;
const BAD_ARGUMENT: i32 = -6661;
const NOT_COMPATIBLE: i32 = -6684;

#[derive(Default)]
struct Cache(Held);
/// The texture, and the buffer that is to stay as long.
#[derive(Default)]
struct Texture {
    texture: Held,
    _of: Held,
}

fn classes() {
    static MADE: std::sync::Once = std::sync::Once::new();
    MADE.call_once(|| {
        obuntu_abi_foundation::init_foundation_classes();
        define::<Cache>(CACHE, "NSObject");
        define::<Texture>(TEXTURE, "NSObject");
        add_type(CACHE, CACHE_TYPE);
        add_type(TEXTURE, TEXTURE_TYPE);
    });
}
fn new<T: 'static>(name: &str, state: T) -> Id {
    obuntu_abi_foundation::payload::alloc_with_payload(class(name) as *const _, Mutex::new(state))
}

extern "C" fn cache_create(_: P, _own: Id, device: Id, _textures: Id, out: *mut Id) -> i32 {
    if out.is_null() || device.is_null() {
        return BAD_ARGUMENT;
    }
    classes();
    unsafe { *out = new(CACHE, Cache(Held::new(device))) };
    DONE
}
#[allow(clippy::too_many_arguments)]
extern "C" fn texture_create(_: P, cache: Id, image: Id, attributes: Id, format: usize, width: usize, height: usize, plane: usize, out: *mut Id) -> i32 {
    if out.is_null() || !is_a(cache, CACHE) || !pixels::is_buffer(image) {
        return BAD_ARGUMENT;
    }
    let device = with::<Cache, _>(cache, |c| c.0.get());
    let d = send(class("MTLTextureDescriptor"), "texture2DDescriptorWithPixelFormat:width:height:mipmapped:", &[format, width, height, 0]);
    if let Some(u) = pixels::attribute(attributes, "MTLTextureUsage") {
        send(d, "setUsage:", &[u as usize]);
    }
    let surface = pixels::surface_of(image);
    let t = if surface.is_null() {
        // The app's own memory is taken over as it is now.
        let t = send(device, "newTextureWithDescriptor:", &[d as usize]);
        let (at, row) = (pixels::base_of_plane(image, plane), pixels::row_of_plane(image, plane));
        if at != 0 && !t.is_null() {
            crate::objc_encoders::fill_texture(t, width as u32, height as u32, at, row);
        }
        t
    } else {
        send(device, "newTextureWithDescriptor:iosurface:plane:", &[d as usize, surface as usize, plane])
    };
    if t.is_null() {
        return NOT_COMPATIBLE;
    }
    unsafe { *out = new(TEXTURE, Texture { texture: Held::new(t), _of: Held::new(image) }) };
    obuntu_abi_objc::dispatch::objc_release(t);
    DONE
}
extern "C" fn texture(t: Id) -> Id {
    if is_a(t, TEXTURE) { with::<Texture, _>(t, |t| t.texture.get()) } else { NIL }
}
/// Nothing is kept that is not used.
extern "C" fn flush(_cache: Id, _options: u64) {}
extern "C" fn is_flipped(_: Id) -> bool {
    true
}
extern "C" fn corners(_: Id, lower_left: *mut [f32; 2], lower_right: *mut [f32; 2], upper_right: *mut [f32; 2], upper_left: *mut [f32; 2]) {
    for (p, v) in [(lower_left, [0.0, 1.0]), (lower_right, [1.0, 1.0]), (upper_right, [1.0, 0.0]), (upper_left, [0.0, 0.0])] {
        if !p.is_null() {
            unsafe { *p = v };
        }
    }
}
extern "C" fn cache_type() -> usize {
    CACHE_TYPE
}
extern "C" fn texture_type() -> usize {
    TEXTURE_TYPE
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    classes();
    let all: &[(&'static str, P)] = &[
        ("_CVMetalTextureCacheCreate", cache_create as P),
        ("_CVMetalTextureCacheCreateTextureFromImage", texture_create as P),
        ("_CVMetalTextureCacheFlush", flush as P),
        ("_CVMetalTextureCacheGetTypeID", cache_type as P),
        ("_CVMetalTextureGetTexture", texture as P),
        ("_CVMetalTextureIsFlipped", is_flipped as P),
        ("_CVMetalTextureGetCleanTexCoords", corners as P),
        ("_CVMetalTextureGetTypeID", texture_type as P),
    ];
    syms.extend(all.iter().map(|&(n, f)| (n, f as usize)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::objc_metal::objc_system_default_metal_device;

    /// Both planes of a picture for video are textures, and what is written is seen in them.
    #[test]
    fn planes_are_textures() {
        let dev = objc_system_default_metal_device();
        let mut syms = HashMap::new();
        obuntu_bridge_surface::register_symbols(&mut syms);
        register(&mut syms);
        const NV12: u32 = u32::from_be_bytes(*b"420v");
        let create: extern "C" fn(P, usize, usize, u32, Id, *mut Id) -> i32 = unsafe { std::mem::transmute(syms["_CVPixelBufferCreate"]) };
        let unlock: extern "C" fn(Id, u64) -> i32 = unsafe { std::mem::transmute(syms["_CVPixelBufferUnlockBaseAddress"]) };
        let (mut b, mut cache) = (NIL, NIL);
        assert_eq!(create(std::ptr::null(), 16, 8, NV12, NIL, &mut b), 0);
        assert_eq!(cache_create(std::ptr::null(), NIL, dev, NIL, &mut cache), 0);
        const R8: usize = 10;
        const RG8: usize = 30;
        for (plane, format, w, h, bytes) in [(0, R8, 16, 8, 1), (1, RG8, 8, 4, 2)] {
            let mut t = NIL;
            assert_eq!(texture_create(std::ptr::null(), cache, b, NIL, format, w, h, plane, &mut t), 0);
            let row = pixels::row_of_plane(b, plane);
            let at = unsafe { std::slice::from_raw_parts_mut(pixels::base_of_plane(b, plane) as *mut u8, row * h) };
            (0..h).for_each(|y| (0..w * bytes).for_each(|x| at[y * row + x] = (plane * 100 + y * 10 + x) as u8));
            unlock(b, 0);
            let mut out = vec![0u8; w * h * bytes];
            crate::objc_own::sent::get_bytes(texture(t), [0, 0, 0, w, h, 1], out.as_mut_ptr() as usize, w * bytes);
            let wanted: Vec<u8> = (0..h).flat_map(|y| (0..w * bytes).map(move |x| (plane * 100 + y * 10 + x) as u8)).collect();
            assert_eq!(out, wanted, "plane {plane}");
        }
    }
}
