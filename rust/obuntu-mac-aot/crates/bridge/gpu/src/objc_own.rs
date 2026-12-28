//! What Metal's objects keep alive, and what is left of them when they go.
//!
//! An object's state is in the store by its address. What it refers to is retained there as
//! well, and let go of with it. As the store is locked where that happens, and the last
//! release of an object needs it too, releases wait until it is free.

use crate::objc_state::{metal_store, ObjcMetalStore};
use obuntu_abi_objc::dispatch::{objc_autorelease, objc_release, objc_retain};
use obuntu_abi_objc::runtime::{class_getMethodImplementation, objc_getClass};
use obuntu_abi_objc::selector::intern_sel;
use std::ffi::{c_char, c_void};
use std::sync::{Arc, Mutex};

/// A reference to an object that is given up when it is dropped.
pub struct Kept(usize);
static WAITING: Mutex<Vec<usize>> = Mutex::new(Vec::new());
impl Drop for Kept {
    fn drop(&mut self) {
        WAITING.lock().unwrap_or_else(|e| e.into_inner()).push(self.0);
    }
}
/// Releases what was dropped. The store must not be locked.
pub fn let_go() {
    loop {
        let all = std::mem::take(&mut *WAITING.lock().unwrap_or_else(|e| e.into_inner()));
        if all.is_empty() {
            return;
        }
        all.into_iter().for_each(|o| objc_release(o as *mut c_void));
    }
}

/// What a command uses until it has run.
const USE: &str = "use";
impl ObjcMetalStore {
    /// `owner` keeps `obj` as its `what`, in place of the one before.
    pub fn keep(&mut self, owner: usize, what: &'static str, obj: usize) {
        if obj >= 0x1000 {
            objc_retain(obj as *mut c_void);
        }
        self.own(owner, what, 0, obj);
    }
    /// The same for an object that was just made for it, or has a number among others.
    pub fn own(&mut self, owner: usize, what: &'static str, n: usize, obj: usize) {
        let all = self.kept.entry(owner).or_default();
        match obj {
            0..0x1000 => drop(all.remove(&(what, n))),
            _ => drop(all.insert((what, n), Kept(obj))),
        }
    }
    /// A command or an encoder uses `obj`.
    pub fn uses(&mut self, by: usize, obj: usize) {
        if obj < 0x1000 || self.kept.get(&by).is_some_and(|k| k.contains_key(&(USE, obj))) {
            return;
        }
        objc_retain(obj as *mut c_void);
        self.own(by, USE, obj, obj);
    }
    /// What an encoder used, the command it is part of does now.
    pub fn pass_on_uses(&mut self, from: usize, to: usize) {
        let Some(all) = self.kept.get_mut(&from) else { return };
        let used: Vec<_> = all.keys().filter(|k| k.0 == USE).copied().collect();
        let used: Vec<_> = used.into_iter().filter_map(|k| all.remove(&k).map(|v| (k, v))).collect();
        self.kept.entry(to).or_default().extend(used);
    }
    pub fn end_uses(&mut self, of: usize) {
        if let Some(all) = self.kept.get_mut(&of) {
            all.retain(|k, _| k.0 != USE);
        }
    }

    /// Takes everything there is of an object out of the store.
    fn forget(&mut self, o: usize) -> impl Sized {
        let texture = self.textures.remove(&o);
        // Another image may be given the same handle later.
        if let Some(image) = texture.as_ref().and_then(|t| t.vk_image.as_ref()).filter(|i| Arc::strong_count(i) == 1) {
            self.vk_image_to_iosurface.remove(&image.image);
            self.vk_image_synced_gen.remove(&image.image);
        }
        macro_rules! take {
            ($($map:ident)*) => { ($(self.$map.remove(&o)),*) };
        }
        let objects = take!(buffers samplers depth_stencils libraries functions render_pipelines compute_pipelines drawables command_buffers);
        let working = take!(render_encoders blit_encoders compute_encoders shared_events event_listener_queues array_parents kept labels);
        let described = take!(compile_options texture_descs vertex_descs vertex_attrs vertex_layouts render_pipe_descs render_pipe_color_atts compute_pipe_descs);
        let passes = take!(render_pass_descs render_pass_color_atts render_pass_depth_atts render_pass_stencil_atts);
        let others = take!(depth_stencil_descs stencil_descs sampler_descs func_const_values func_const_named);
        (texture, objects, working, described, passes, others)
    }
}

/// `-dealloc` of every Metal object.
pub extern "C-unwind" fn dealloc(o: *mut c_void, sel: *const c_char) {
    let gone = metal_store().lock().unwrap_or_else(|e| e.into_inner()).forget(o as usize);
    drop(gone);
    let root = class_getMethodImplementation(objc_getClass(c"NSObject".as_ptr()), intern_sel("dealloc"));
    let root: extern "C-unwind" fn(*mut c_void, *const c_char) = unsafe { std::mem::transmute(root) };
    root(o, sel);
    let_go();
}

/// For methods that do not hand their result over to the caller.
pub fn lent(o: *mut c_void) -> *mut c_void {
    objc_autorelease(o)
}

/// Messages with structures in them, for tests.
#[cfg(test)]
pub(crate) mod sent {
    use super::*;
    use obuntu_abi_objc::runtime::object_getClass;
    type O = *mut c_void;
    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct Words<const N: usize>(pub [usize; N]);
    fn method(o: O, name: &str) -> (usize, *const c_char) {
        let sel = intern_sel(name);
        (class_getMethodImplementation(object_getClass(o), sel) as usize, sel)
    }
    macro_rules! tell {
        ($o:expr, $name:expr, $($a:expr => $t:ty),*) => {{
            let (f, sel) = method($o, $name);
            let f: extern "C" fn(O, *const c_char, $($t),*) -> O = unsafe { std::mem::transmute(f) };
            f($o, sel, $($a),*)
        }};
    }
    pub fn replace_region(t: O, r: [usize; 6], bytes: usize, bpr: usize) {
        tell!(t, "replaceRegion:mipmapLevel:withBytes:bytesPerRow:", Words(r) => Words<6>, 0 => usize, bytes => usize, bpr => usize);
    }
    pub fn get_bytes(t: O, r: [usize; 6], to: usize, bpr: usize) {
        tell!(t, "getBytes:bytesPerRow:fromRegion:mipmapLevel:", to => usize, bpr => usize, Words(r) => Words<6>, 0 => usize);
    }
    pub fn dispatch(e: O, name: &str, groups: [usize; 3], per: [usize; 3]) {
        tell!(e, name, Words(groups) => Words<3>, Words(per) => Words<3>);
    }
    pub fn dispatch_indirect(e: O, buffer: O, offset: usize, per: [usize; 3]) {
        tell!(e, "dispatchThreadgroupsWithIndirectBuffer:indirectBufferOffset:threadsPerThreadgroup:", buffer => O, offset => usize, Words(per) => Words<3>);
    }
    pub fn set_scissor(e: O, r: [usize; 4]) {
        tell!(e, "setScissorRect:", Words(r) => Words<4>);
    }
    pub fn copy_texture(e: O, from: O, to: O, size: [usize; 3]) {
        let name = "copyFromTexture:sourceSlice:sourceLevel:sourceOrigin:sourceSize:toTexture:destinationSlice:destinationLevel:destinationOrigin:";
        let none = Words([0; 3]);
        tell!(e, name, from => O, 0 => usize, 0 => usize, none => Words<3>, Words(size) => Words<3>, to => O, 0 => usize, 0 => usize, none => Words<3>);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::objc_metal::objc_system_default_metal_device;
    use obuntu_abi_foundation::support::Weak;
    use obuntu_abi_objc::dispatch::{objc_autoreleasePoolPop, objc_autoreleasePoolPush};
    use obuntu_abi_objc::runtime::{class_createInstance, objc_msgSend};

    fn tell(o: *mut c_void, m: &str, a: [usize; 4]) -> *mut c_void {
        objc_msgSend(o, intern_sel(m), a[0], a[1], a[2], a[3])
    }
    fn is_held(o: *mut c_void) -> bool {
        let st = metal_store().lock().unwrap();
        let o = o as usize;
        st.textures.contains_key(&o) || st.drawables.contains_key(&o) || st.command_buffers.contains_key(&o) || st.render_encoders.contains_key(&o) || st.blit_encoders.contains_key(&o) || st.buffers.contains_key(&o)
    }

    /// Whether they go soon: another test's thread may be the one that is releasing them. Their
    /// addresses may be other objects' by then, so they are followed themselves.
    fn gone(all: &[Weak]) -> bool {
        (0..200).any(|_| all.iter().all(|o| o.get().is_null()) || {
            std::thread::sleep(std::time::Duration::from_millis(5));
            false
        })
    }

    /// A frame leaves nothing behind once it is shown and the pool is gone.
    #[test]
    fn a_frame_is_gone_when_it_is_over() {
        let dev = objc_system_default_metal_device();
        let queue = tell(dev, "newCommandQueue", [0; 4]);
        let layer = class_createInstance(objc_getClass(c"CAMetalLayer".as_ptr()), 0);
        for _ in 0..3 {
            let pool = objc_autoreleasePoolPush();
            let drawable = tell(layer, "nextDrawable", [0; 4]);
            let texture = tell(drawable, "texture", [0; 4]);
            let pass = tell(objc_getClass(c"MTLRenderPassDescriptor".as_ptr()) as *mut c_void, "renderPassDescriptor", [0; 4]);
            let colour = tell(tell(pass, "colorAttachments", [0; 4]), "objectAtIndexedSubscript:", [0; 4]);
            tell(colour, "setTexture:", [texture as usize, 0, 0, 0]);
            let command = tell(queue, "commandBuffer", [0; 4]);
            let encoder = tell(command, "renderCommandEncoderWithDescriptor:", [pass as usize, 0, 0, 0]);
            tell(encoder, "endEncoding", [0; 4]);
            tell(command, "presentDrawable:", [drawable as usize, 0, 0, 0]);
            tell(command, "commit", [0; 4]);
            let all = [drawable, texture, command, encoder].map(Weak::new);
            assert!([drawable, texture, command, encoder].into_iter().all(is_held));
            objc_autoreleasePoolPop(pool);
            assert!(gone(&all), "what was drawn stays in memory");
        }
    }

    /// What a command uses is there until it has run, though the app let go of it.
    #[test]
    fn a_command_keeps_what_it_uses() {
        let dev = objc_system_default_metal_device();
        let queue = tell(dev, "newCommandQueue", [0; 4]);
        let pool = objc_autoreleasePoolPush();
        let bytes: Vec<u8> = (0..64).collect();
        let from = tell(dev, "newBufferWithBytes:length:options:", [bytes.as_ptr() as usize, 64, 0, 0]);
        let to = tell(dev, "newBufferWithLength:options:", [64, 0, 0, 0]);
        let command = tell(queue, "commandBuffer", [0; 4]);
        let encoder = tell(command, "blitCommandEncoder", [0; 4]);
        let copy_buf: unsafe extern "C-unwind" fn(*mut c_void, *const std::ffi::c_char, usize, usize, usize, usize, usize) =
            unsafe { std::mem::transmute(obuntu_abi_objc::dispatch::objc_msgSend_x64_trampoline as *const ()) };
        unsafe {
            copy_buf(
                encoder,
                obuntu_abi_objc::selector::intern_sel("copyFromBuffer:sourceOffset:toBuffer:destinationOffset:size:"),
                from as usize,
                0,
                to as usize,
                0,
                64,
            );
        }
        let gone_with = Weak::new(from);
        objc_release(from);
        assert!(is_held(from));
        tell(encoder, "endEncoding", [0; 4]);
        assert!(is_held(from));
        tell(command, "commit", [0; 4]);
        assert!(gone(&[gone_with]) && is_held(to));
        let copied = unsafe { std::slice::from_raw_parts(tell(to, "contents", [0; 4]) as *const u8, 64) };
        assert_eq!(copied, bytes);
        let all = [to, command].map(Weak::new);
        objc_release(to);
        objc_autoreleasePoolPop(pool);
        assert!(gone(&all));
    }

    /// Surfaces are counted by both frameworks, and a texture keeps its own.
    #[test]
    fn a_surface_is_freed_with_the_last_that_keeps_it() {
        use obuntu_abi_darwin::sysctl::{cf_release, cf_retain};
        let surface = obuntu_bridge_surface::surface::new(obuntu_bridge_surface::surface::Wanted { width: 1231, height: 7, format: 0, element: 4, ..Default::default() });
        let own = format!("{:08x}", 4096 + 1231 * 4 * 7);
        let size = |l: &str| l.split_whitespace().next().and_then(|r| r.split_once('-')).map(|(a, b)| usize::from_str_radix(b, 16).unwrap() - usize::from_str_radix(a, 16).unwrap());
        // Its memory is in the list of what is mapped, a page more at most.
        let open = || std::fs::read_to_string("/proc/self/maps").unwrap().lines().any(|l| l.contains("obuntu-iosurf") && size(l) == Some(usize::from_str_radix(&own, 16).unwrap().next_multiple_of(4096)));
        assert!(open());
        let dev = objc_system_default_metal_device();
        let texture = tell(dev, "newTextureWithDescriptor:iosurface:plane:", [0, surface as usize, 0, 0]);
        cf_retain(surface);
        cf_release(surface);
        cf_release(surface);
        assert!(crate::video::iosurface_info(surface as usize, 0).is_some(), "the texture keeps it");
        objc_release(texture);
        assert!((0..200).any(|_| !open() || { std::thread::sleep(std::time::Duration::from_millis(5)); false }));
    }
}
