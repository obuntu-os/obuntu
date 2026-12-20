//! AVFoundation constants (`AVFormatIDKey`, `AVSampleRateKey`, ...) and Objective-C classes
//! (`AVAsset`, `AVPlayer`, `AVAudioEngine`, `AVCaptureSession`, etc.).

use crate::coreaudio::AudioStreamBasicDescription;
use crate::coreaudio_ext::{CMTime, K_CM_TIME_ZERO};
use obuntu_abi_foundation::collections::nsarray_from_vec;
use obuntu_abi_foundation::init_foundation_classes;
use obuntu_abi_foundation::strings::nsstring_from_str;
use obuntu_abi_objc::runtime::{
    class_addMethod, class_createInstance, objc_allocateClassPair, objc_getClass,
    objc_registerClassPair, object_getClass, ObjcClass,
};
use obuntu_abi_objc::selector::intern_sel;
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CString};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

const AV_KEY_SPECS: &[(&str, &str)] = &[
    ("_AVFormatIDKey", "AVFormatIDKey"),
    ("_AVSampleRateKey", "AVSampleRateKey"),
    ("_AVNumberOfChannelsKey", "AVNumberOfChannelsKey"),
    ("_AVLinearPCMBitDepthKey", "AVLinearPCMBitDepthKey"),
    ("_AVLinearPCMIsFloatKey", "AVLinearPCMIsFloatKey"),
    ("_AVLinearPCMIsBigEndianKey", "AVLinearPCMIsBigEndianKey"),
    ("_AVLinearPCMIsNonInterleaved", "AVLinearPCMIsNonInterleaved"),
    ("_AVCaptureDeviceTypeBuiltInWideAngleCamera", "AVCaptureDeviceTypeBuiltInWideAngleCamera"),
    ("_AVCaptureDeviceTypeExternal", "AVCaptureDeviceTypeExternal"),
    ("_AVCaptureDeviceTypeExternalUnknown", "AVCaptureDeviceTypeExternalUnknown"),
    ("_AVCaptureDeviceTypeContinuityCamera", "AVCaptureDeviceTypeContinuityCamera"),
    ("_AVCaptureDeviceTypeDeskViewCamera", "AVCaptureDeviceTypeDeskViewCamera"),
];

static AV_KEY_SLOTS: [AtomicUsize; 12] = [const { AtomicUsize::new(0) }; 12];
static AV_INIT: OnceLock<()> = OnceLock::new();
static ROUTING_ARBITER: AtomicUsize = AtomicUsize::new(0);

#[derive(Default)]
struct AvState {
    asset_url: HashMap<usize, usize>,
    reader_asset: HashMap<usize, usize>,
    reader_outputs: HashMap<usize, Vec<usize>>,
    reader_status: HashMap<usize, isize>,
    player_item: HashMap<usize, usize>,
    player_rate: HashMap<usize, f32>,
    player_volume: HashMap<usize, f32>,
    player_muted: HashMap<usize, bool>,
    player_time: HashMap<usize, CMTime>,
    item_asset: HashMap<usize, usize>,
    layer_player: HashMap<usize, usize>,
    engine_running: HashMap<usize, bool>,
    engine_nodes: HashMap<usize, Vec<usize>>,
    node_playing: HashMap<usize, bool>,
    node_volume: HashMap<usize, f32>,
    format_asbd: HashMap<usize, AudioStreamBasicDescription>,
    pcm_format: HashMap<usize, usize>,
    pcm_capacity: HashMap<usize, u32>,
    pcm_length: HashMap<usize, u32>,
    pcm_samples: HashMap<usize, Vec<f32>>,
    pcm_ch_ptrs: HashMap<usize, Box<[usize; 2]>>,
    sync_renderers: HashMap<usize, Vec<usize>>,
    capture_running: HashMap<usize, bool>,
    capture_inputs: HashMap<usize, Vec<usize>>,
    capture_outputs: HashMap<usize, Vec<usize>>,
    video_delegate: HashMap<usize, usize>,
    audio_player_playing: HashMap<usize, bool>,
    audio_player_loops: HashMap<usize, isize>,
    audio_player_time: HashMap<usize, f64>,
    audio_recorder_recording: HashMap<usize, bool>,
    audio_recorder_metering: HashMap<usize, bool>,
    converter_formats: HashMap<usize, (usize, usize)>,
    audio_file_pos: HashMap<usize, i64>,
    audio_file_fmt: HashMap<usize, usize>,
    time_pitch_rate: HashMap<usize, f32>,
    time_pitch_pitch: HashMap<usize, f32>,
    time_pitch_overlap: HashMap<usize, f32>,
    time_pitch_bypass: HashMap<usize, bool>,
    img_gen_asset: HashMap<usize, usize>,
    img_gen_applies_transform: HashMap<usize, bool>,
    export_asset: HashMap<usize, usize>,
    export_preset: HashMap<usize, usize>,
    export_output_url: HashMap<usize, usize>,
    export_output_type: HashMap<usize, usize>,
    export_status: HashMap<usize, isize>,
    capture_input_device: HashMap<usize, usize>,
    obj_url: HashMap<usize, usize>,
    obj_delegate: HashMap<usize, usize>,
}

static AV_STATE: OnceLock<Mutex<AvState>> = OnceLock::new();
fn av_state() -> &'static Mutex<AvState> {
    AV_STATE.get_or_init(|| Mutex::new(AvState::default()))
}

fn add_method(cls: *mut ObjcClass, sel: &str, imp: *const c_void) {
    class_addMethod(cls, intern_sel(sel), imp, std::ptr::null());
}

fn add_class_method(cls: *mut ObjcClass, sel: &str, imp: *const c_void) {
    let meta = object_getClass(cls as *const c_void) as *mut ObjcClass;
    let target = if meta.is_null() { cls } else { meta };
    class_addMethod(target, intern_sel(sel), imp, std::ptr::null());
}

fn reg_class(name: &str, super_cls: *const ObjcClass) -> *mut ObjcClass {
    let cname = CString::new(name).unwrap();
    let cls = objc_allocateClassPair(super_cls, cname.as_ptr(), 0);
    objc_registerClassPair(cls);
    cls
}

// --- Shared IMPs ---

extern "C" fn av_noop(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    std::ptr::null_mut()
}
extern "C" fn av_yes(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    1usize as *mut c_void
}
extern "C" fn av_empty_array(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    nsarray_from_vec(Vec::new())
}
extern "C" fn av_zero_cmtime(_: *mut c_void, _: *const c_char) -> CMTime { K_CM_TIME_ZERO }

// --- AVAsset / AVURLAsset / AVAssetReader ---

extern "C" fn asset_with_url(cls: *mut c_void, _: *const c_char, url: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let inst = class_createInstance(cls as *const ObjcClass, 0);
    av_state().lock().unwrap().asset_url.insert(inst as usize, url);
    inst
}
extern "C" fn asset_init_url(obj: *mut c_void, _: *const c_char, url: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().asset_url.insert(obj as usize, url);
    obj
}
extern "C" fn asset_get_url(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().asset_url.get(&(obj as usize)).copied().unwrap_or(0) as *mut c_void
}

extern "C" fn reader_init_asset(obj: *mut c_void, _: *const c_char, asset: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = av_state().lock().unwrap();
    st.reader_asset.insert(obj as usize, asset);
    st.reader_status.insert(obj as usize, 0);
    obj
}
extern "C" fn reader_with_asset(cls: *mut c_void, _: *const c_char, asset: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let inst = class_createInstance(cls as *const ObjcClass, 0);
    reader_init_asset(inst, std::ptr::null(), asset, 0, 0, 0)
}
extern "C" fn reader_add_output(obj: *mut c_void, _: *const c_char, out: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().reader_outputs.entry(obj as usize).or_default().push(out);
    std::ptr::null_mut()
}
extern "C" fn reader_start(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().reader_status.insert(obj as usize, 1);
    1usize as *mut c_void
}
extern "C" fn reader_cancel(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().reader_status.insert(obj as usize, 4);
    std::ptr::null_mut()
}
extern "C" fn reader_status(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().reader_status.get(&(obj as usize)).copied().unwrap_or(0) as usize as *mut c_void
}

extern "C" fn track_out_new(cls: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    class_createInstance(cls as *const ObjcClass, 0)
}
extern "C" fn track_out_init(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void { obj }

// --- AVPlayer / AVPlayerItem / AVPlayerLayer ---

extern "C" fn item_with_asset(cls: *mut c_void, _: *const c_char, asset: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let inst = class_createInstance(cls as *const ObjcClass, 0);
    av_state().lock().unwrap().item_asset.insert(inst as usize, asset);
    inst
}
extern "C" fn item_init_asset(obj: *mut c_void, _: *const c_char, asset: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().item_asset.insert(obj as usize, asset);
    obj
}
extern "C" fn item_asset(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().item_asset.get(&(obj as usize)).copied().unwrap_or(0) as *mut c_void
}

extern "C" fn player_init_item(obj: *mut c_void, _: *const c_char, item: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = av_state().lock().unwrap();
    st.player_item.insert(obj as usize, item);
    st.player_volume.insert(obj as usize, 1.0);
    st.player_rate.insert(obj as usize, 0.0);
    obj
}
extern "C" fn player_with_item(cls: *mut c_void, _: *const c_char, item: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let inst = class_createInstance(cls as *const ObjcClass, 0);
    player_init_item(inst, std::ptr::null(), item, 0, 0, 0)
}
extern "C" fn player_play(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().player_rate.insert(obj as usize, 1.0);
    std::ptr::null_mut()
}
extern "C" fn player_pause(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().player_rate.insert(obj as usize, 0.0);
    std::ptr::null_mut()
}
extern "C" fn player_rate(obj: *mut c_void, _: *const c_char) -> f32 {
    av_state().lock().unwrap().player_rate.get(&(obj as usize)).copied().unwrap_or(0.0)
}
extern "C" fn player_set_rate(obj: *mut c_void, _: *const c_char, bits: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let fp0 = obuntu_abi_objc::dispatch::msg_fp_args()[0] as f32;
    let r = if fp0 != 0.0 { fp0 } else { f32::from_bits(bits as u32) };
    av_state().lock().unwrap().player_rate.insert(obj as usize, r);
    std::ptr::null_mut()
}
extern "C" fn player_volume(obj: *mut c_void, _: *const c_char) -> f32 {
    av_state().lock().unwrap().player_volume.get(&(obj as usize)).copied().unwrap_or(1.0)
}
extern "C" fn player_set_volume(obj: *mut c_void, _: *const c_char, bits: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let fp0 = obuntu_abi_objc::dispatch::msg_fp_args()[0] as f32;
    let v = if fp0 != 0.0 { fp0 } else { f32::from_bits(bits as u32) };
    av_state().lock().unwrap().player_volume.insert(obj as usize, v);
    std::ptr::null_mut()
}
extern "C" fn player_set_muted(obj: *mut c_void, _: *const c_char, m: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().player_muted.insert(obj as usize, m != 0);
    std::ptr::null_mut()
}
extern "C" fn player_is_muted(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().player_muted.get(&(obj as usize)).copied().unwrap_or(false) as usize as *mut c_void
}
extern "C" fn player_current_item(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().player_item.get(&(obj as usize)).copied().unwrap_or(0) as *mut c_void
}
extern "C" fn player_replace_item(obj: *mut c_void, _: *const c_char, item: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().player_item.insert(obj as usize, item);
    std::ptr::null_mut()
}
extern "C" fn player_current_time(obj: *mut c_void, _: *const c_char) -> CMTime {
    av_state().lock().unwrap().player_time.get(&(obj as usize)).copied().unwrap_or(K_CM_TIME_ZERO)
}

extern "C" fn layer_with_player(cls: *mut c_void, _: *const c_char, player: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let inst = class_createInstance(cls as *const ObjcClass, 0);
    av_state().lock().unwrap().layer_player.insert(inst as usize, player);
    inst
}
extern "C" fn layer_player(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().layer_player.get(&(obj as usize)).copied().unwrap_or(0) as *mut c_void
}
extern "C" fn layer_set_player(obj: *mut c_void, _: *const c_char, player: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().layer_player.insert(obj as usize, player);
    std::ptr::null_mut()
}

// --- AVAudioEngine / AVAudioPlayerNode / AVAudioFormat / AVAudioPCMBuffer ---

extern "C" fn engine_attach(obj: *mut c_void, _: *const c_char, node: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().engine_nodes.entry(obj as usize).or_default().push(node);
    std::ptr::null_mut()
}
extern "C" fn engine_start(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().engine_running.insert(obj as usize, true);
    1usize as *mut c_void
}
extern "C" fn engine_stop(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().engine_running.insert(obj as usize, false);
    std::ptr::null_mut()
}
extern "C" fn engine_is_running(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().engine_running.get(&(obj as usize)).copied().unwrap_or(false) as usize as *mut c_void
}

extern "C" fn node_play(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().node_playing.insert(obj as usize, true);
    std::ptr::null_mut()
}
extern "C" fn node_stop(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().node_playing.insert(obj as usize, false);
    std::ptr::null_mut()
}
extern "C" fn node_is_playing(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().node_playing.get(&(obj as usize)).copied().unwrap_or(false) as usize as *mut c_void
}
extern "C" fn node_volume(obj: *mut c_void, _: *const c_char) -> f32 {
    av_state().lock().unwrap().node_volume.get(&(obj as usize)).copied().unwrap_or(1.0)
}
extern "C" fn node_set_volume(obj: *mut c_void, _: *const c_char, bits: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let fp0 = obuntu_abi_objc::dispatch::msg_fp_args()[0] as f32;
    let v = if fp0 != 0.0 { fp0 } else { f32::from_bits(bits as u32) };
    av_state().lock().unwrap().node_volume.insert(obj as usize, v);
    std::ptr::null_mut()
}

extern "C" fn format_init_std(obj: *mut c_void, _: *const c_char, rate_or_ch: usize, ch_arg: usize, _: usize, _: usize) -> *mut c_void {
    let fp0 = obuntu_abi_objc::dispatch::msg_fp_args()[0];
    let (rate, ch) = if fp0 > 0.0 {
        (fp0, (rate_or_ch as u32).max(1))
    } else {
        let r = f64::from_bits(rate_or_ch as u64);
        (if r > 0.0 { r } else { 48_000.0 }, (ch_arg as u32).max(1))
    };
    let mut asbd = AudioStreamBasicDescription::default();
    asbd.sample_rate = rate;
    asbd.channels_per_frame = ch;
    av_state().lock().unwrap().format_asbd.insert(obj as usize, asbd);
    obj
}
extern "C" fn format_sample_rate(obj: *mut c_void, _: *const c_char) -> f64 {
    av_state().lock().unwrap().format_asbd.get(&(obj as usize)).map(|f| f.sample_rate).unwrap_or(48_000.0)
}
extern "C" fn format_channels(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().format_asbd.get(&(obj as usize)).map(|f| f.channels_per_frame as usize).unwrap_or(2) as *mut c_void
}

extern "C" fn pcm_init(obj: *mut c_void, _: *const c_char, fmt: usize, cap: usize, _: usize, _: usize) -> *mut c_void {
    let cap_u32 = (cap as u32).max(1);
    let mut samples = vec![0.0f32; (cap_u32 as usize) * 2];
    let p0 = samples.as_mut_ptr() as usize;
    let p1 = unsafe { samples.as_mut_ptr().add(cap_u32 as usize) } as usize;
    let ptrs = Box::new([p0, p1]);
    let mut st = av_state().lock().unwrap();
    st.pcm_format.insert(obj as usize, fmt);
    st.pcm_capacity.insert(obj as usize, cap_u32);
    st.pcm_length.insert(obj as usize, 0);
    st.pcm_samples.insert(obj as usize, samples);
    st.pcm_ch_ptrs.insert(obj as usize, ptrs);
    obj
}
extern "C" fn pcm_capacity(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().pcm_capacity.get(&(obj as usize)).copied().unwrap_or(0) as usize as *mut c_void
}
extern "C" fn pcm_length(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().pcm_length.get(&(obj as usize)).copied().unwrap_or(0) as usize as *mut c_void
}
extern "C" fn pcm_set_length(obj: *mut c_void, _: *const c_char, len: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().pcm_length.insert(obj as usize, len as u32);
    std::ptr::null_mut()
}
extern "C" fn pcm_float_data(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().pcm_ch_ptrs.get(&(obj as usize)).map(|b| b.as_ptr() as *mut c_void).unwrap_or(std::ptr::null_mut())
}

// --- Synchronizer / RoutingArbiter / Capture ---

extern "C" fn sync_add_renderer(obj: *mut c_void, _: *const c_char, r: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().sync_renderers.entry(obj as usize).or_default().push(r);
    std::ptr::null_mut()
}
extern "C" fn sync_renderers(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let items: Vec<*mut c_void> = av_state().lock().unwrap().sync_renderers
        .get(&(obj as usize))
        .map(|v| v.iter().map(|&p| p as *mut c_void).collect())
        .unwrap_or_default();
    nsarray_from_vec(items)
}

extern "C" fn arbiter_shared(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let existing = ROUTING_ARBITER.load(Ordering::Acquire);
    if existing != 0 { return existing as *mut c_void; }
    let cls = objc_getClass(b"AVAudioRoutingArbiter\0".as_ptr() as *const c_char);
    let inst = class_createInstance(cls, 0);
    match ROUTING_ARBITER.compare_exchange(0, inst as usize, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => inst,
        Err(prev) => prev as *mut c_void,
    }
}

extern "C" fn cap_start(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().capture_running.insert(obj as usize, true);
    std::ptr::null_mut()
}
extern "C" fn cap_stop(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().capture_running.insert(obj as usize, false);
    std::ptr::null_mut()
}
extern "C" fn cap_is_running(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().capture_running.get(&(obj as usize)).copied().unwrap_or(false) as usize as *mut c_void
}
extern "C" fn cap_add_input(obj: *mut c_void, _: *const c_char, i: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().capture_inputs.entry(obj as usize).or_default().push(i);
    std::ptr::null_mut()
}
extern "C" fn cap_add_output(obj: *mut c_void, _: *const c_char, o: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().capture_outputs.entry(obj as usize).or_default().push(o);
    std::ptr::null_mut()
}
extern "C" fn dev_localized_name(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    nsstring_from_str("Obuntu PipeWire Device")
}
extern "C" fn dev_unique_id(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    nsstring_from_str("obuntu-pipewire-default")
}
extern "C" fn dev_auth_status(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    3usize as *mut c_void // AVAuthorizationStatusAuthorized
}
extern "C" fn vout_set_delegate(obj: *mut c_void, _: *const c_char, d: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().video_delegate.insert(obj as usize, d);
    std::ptr::null_mut()
}
extern "C" fn vout_delegate(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().video_delegate.get(&(obj as usize)).copied().unwrap_or(0) as *mut c_void
}

// --- Extended AVFoundation classes ---

extern "C" fn obj_set_delegate(obj: *mut c_void, _: *const c_char, d: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().obj_delegate.insert(obj as usize, d);
    std::ptr::null_mut()
}
extern "C" fn obj_delegate(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().obj_delegate.get(&(obj as usize)).copied().unwrap_or(0) as *mut c_void
}
extern "C" fn obj_url(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().obj_url.get(&(obj as usize)).copied().unwrap_or(0) as *mut c_void
}

extern "C" fn audio_player_init(obj: *mut c_void, _: *const c_char, url_or_data: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = av_state().lock().unwrap();
    st.obj_url.insert(obj as usize, url_or_data);
    st.player_volume.insert(obj as usize, 1.0);
    st.audio_player_playing.insert(obj as usize, false);
    obj
}
extern "C" fn audio_player_play(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().audio_player_playing.insert(obj as usize, true);
    1usize as *mut c_void
}
extern "C" fn audio_player_stop(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().audio_player_playing.insert(obj as usize, false);
    std::ptr::null_mut()
}
extern "C" fn audio_player_is_playing(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().audio_player_playing.get(&(obj as usize)).copied().unwrap_or(false) as usize as *mut c_void
}
extern "C" fn audio_player_loops(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().audio_player_loops.get(&(obj as usize)).copied().unwrap_or(0) as usize as *mut c_void
}
extern "C" fn audio_player_set_loops(obj: *mut c_void, _: *const c_char, loops: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().audio_player_loops.insert(obj as usize, loops as isize);
    std::ptr::null_mut()
}
extern "C" fn audio_player_time(obj: *mut c_void, _: *const c_char) -> f64 {
    av_state().lock().unwrap().audio_player_time.get(&(obj as usize)).copied().unwrap_or(0.0)
}
extern "C" fn audio_player_set_time(obj: *mut c_void, _: *const c_char, bits: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let fp0 = obuntu_abi_objc::dispatch::msg_fp_args()[0];
    let t = if fp0 != 0.0 { fp0 } else { f64::from_bits(bits as u64) };
    av_state().lock().unwrap().audio_player_time.insert(obj as usize, t);
    std::ptr::null_mut()
}
extern "C" fn audio_player_duration(_: *mut c_void, _: *const c_char) -> f64 { 0.0 }

extern "C" fn audio_recorder_init(obj: *mut c_void, _: *const c_char, url: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = av_state().lock().unwrap();
    st.obj_url.insert(obj as usize, url);
    st.audio_recorder_recording.insert(obj as usize, false);
    obj
}
extern "C" fn audio_recorder_record(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().audio_recorder_recording.insert(obj as usize, true);
    1usize as *mut c_void
}
extern "C" fn audio_recorder_stop(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().audio_recorder_recording.insert(obj as usize, false);
    std::ptr::null_mut()
}
extern "C" fn audio_recorder_is_recording(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().audio_recorder_recording.get(&(obj as usize)).copied().unwrap_or(false) as usize as *mut c_void
}
extern "C" fn audio_recorder_set_metering(obj: *mut c_void, _: *const c_char, flag: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().audio_recorder_metering.insert(obj as usize, flag != 0);
    std::ptr::null_mut()
}
extern "C" fn audio_recorder_is_metering(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().audio_recorder_metering.get(&(obj as usize)).copied().unwrap_or(false) as usize as *mut c_void
}

extern "C" fn av_conv_init(obj: *mut c_void, _: *const c_char, from_fmt: usize, to_fmt: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().converter_formats.insert(obj as usize, (from_fmt, to_fmt));
    obj
}
extern "C" fn av_conv_in_fmt(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().converter_formats.get(&(obj as usize)).map(|p| p.0).unwrap_or(0) as *mut c_void
}
extern "C" fn av_conv_out_fmt(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().converter_formats.get(&(obj as usize)).map(|p| p.1).unwrap_or(0) as *mut c_void
}

extern "C" fn av_file_init(obj: *mut c_void, _: *const c_char, url: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let fmt_cls = objc_getClass(b"AVAudioFormat\0".as_ptr() as *const c_char);
    let fmt = class_createInstance(fmt_cls, 0);
    let mut st = av_state().lock().unwrap();
    st.obj_url.insert(obj as usize, url);
    st.audio_file_fmt.insert(obj as usize, fmt as usize);
    st.audio_file_pos.insert(obj as usize, 0);
    obj
}
extern "C" fn av_file_format(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().audio_file_fmt.get(&(obj as usize)).copied().unwrap_or(0) as *mut c_void
}
extern "C" fn av_file_pos(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().audio_file_pos.get(&(obj as usize)).copied().unwrap_or(0) as usize as *mut c_void
}
extern "C" fn av_file_set_pos(obj: *mut c_void, _: *const c_char, pos: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().audio_file_pos.insert(obj as usize, pos as i64);
    std::ptr::null_mut()
}

extern "C" fn tp_rate(obj: *mut c_void, _: *const c_char) -> f32 {
    av_state().lock().unwrap().time_pitch_rate.get(&(obj as usize)).copied().unwrap_or(1.0)
}
extern "C" fn tp_set_rate(obj: *mut c_void, _: *const c_char, bits: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let fp0 = obuntu_abi_objc::dispatch::msg_fp_args()[0] as f32;
    let v = if fp0 != 0.0 { fp0 } else { f32::from_bits(bits as u32) };
    av_state().lock().unwrap().time_pitch_rate.insert(obj as usize, v);
    std::ptr::null_mut()
}
extern "C" fn tp_pitch(obj: *mut c_void, _: *const c_char) -> f32 {
    av_state().lock().unwrap().time_pitch_pitch.get(&(obj as usize)).copied().unwrap_or(0.0)
}
extern "C" fn tp_set_pitch(obj: *mut c_void, _: *const c_char, bits: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let fp0 = obuntu_abi_objc::dispatch::msg_fp_args()[0] as f32;
    let v = if fp0 != 0.0 { fp0 } else { f32::from_bits(bits as u32) };
    av_state().lock().unwrap().time_pitch_pitch.insert(obj as usize, v);
    std::ptr::null_mut()
}
extern "C" fn tp_overlap(obj: *mut c_void, _: *const c_char) -> f32 {
    av_state().lock().unwrap().time_pitch_overlap.get(&(obj as usize)).copied().unwrap_or(8.0)
}
extern "C" fn tp_set_overlap(obj: *mut c_void, _: *const c_char, bits: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let fp0 = obuntu_abi_objc::dispatch::msg_fp_args()[0] as f32;
    let v = if fp0 != 0.0 { fp0 } else { f32::from_bits(bits as u32) };
    av_state().lock().unwrap().time_pitch_overlap.insert(obj as usize, v);
    std::ptr::null_mut()
}
extern "C" fn tp_bypass(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().time_pitch_bypass.get(&(obj as usize)).copied().unwrap_or(false) as usize as *mut c_void
}
extern "C" fn tp_set_bypass(obj: *mut c_void, _: *const c_char, b: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().time_pitch_bypass.insert(obj as usize, b != 0);
    std::ptr::null_mut()
}

extern "C" fn img_gen_init(obj: *mut c_void, _: *const c_char, asset: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().img_gen_asset.insert(obj as usize, asset);
    obj
}
extern "C" fn img_gen_with_asset(cls: *mut c_void, _: *const c_char, asset: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let inst = class_createInstance(cls as *const ObjcClass, 0);
    img_gen_init(inst, std::ptr::null(), asset, 0, 0, 0)
}
extern "C" fn img_gen_asset(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().img_gen_asset.get(&(obj as usize)).copied().unwrap_or(0) as *mut c_void
}
extern "C" fn img_gen_set_transform(obj: *mut c_void, _: *const c_char, b: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().img_gen_applies_transform.insert(obj as usize, b != 0);
    std::ptr::null_mut()
}
extern "C" fn img_gen_transform(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().img_gen_applies_transform.get(&(obj as usize)).copied().unwrap_or(false) as usize as *mut c_void
}

extern "C" fn export_init(obj: *mut c_void, _: *const c_char, asset: usize, preset: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = av_state().lock().unwrap();
    st.export_asset.insert(obj as usize, asset);
    st.export_preset.insert(obj as usize, preset);
    st.export_status.insert(obj as usize, 0);
    obj
}
extern "C" fn export_with_asset(cls: *mut c_void, _: *const c_char, asset: usize, preset: usize, _: usize, _: usize) -> *mut c_void {
    let inst = class_createInstance(cls as *const ObjcClass, 0);
    export_init(inst, std::ptr::null(), asset, preset, 0, 0)
}
extern "C" fn export_asset(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().export_asset.get(&(obj as usize)).copied().unwrap_or(0) as *mut c_void
}
extern "C" fn export_preset(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().export_preset.get(&(obj as usize)).copied().unwrap_or(0) as *mut c_void
}
extern "C" fn export_set_url(obj: *mut c_void, _: *const c_char, url: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().export_output_url.insert(obj as usize, url);
    std::ptr::null_mut()
}
extern "C" fn export_url(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().export_output_url.get(&(obj as usize)).copied().unwrap_or(0) as *mut c_void
}
extern "C" fn export_set_type(obj: *mut c_void, _: *const c_char, ty: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().export_output_type.insert(obj as usize, ty);
    std::ptr::null_mut()
}
extern "C" fn export_type(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().export_output_type.get(&(obj as usize)).copied().unwrap_or(0) as *mut c_void
}
extern "C" fn export_status(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().export_status.get(&(obj as usize)).copied().unwrap_or(0) as usize as *mut c_void
}
extern "C" fn export_cancel(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().export_status.insert(obj as usize, 5); // AVAssetExportSessionStatusCancelled
    std::ptr::null_mut()
}
extern "C" fn export_progress(_: *mut c_void, _: *const c_char) -> f32 { 0.0 }

extern "C" fn discovery_session_create(cls: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    class_createInstance(cls as *const ObjcClass, 0)
}

extern "C" fn cap_input_init(obj: *mut c_void, _: *const c_char, dev: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().capture_input_device.insert(obj as usize, dev);
    obj
}
extern "C" fn cap_input_with_dev(cls: *mut c_void, _: *const c_char, dev: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let inst = class_createInstance(cls as *const ObjcClass, 0);
    cap_input_init(inst, std::ptr::null(), dev, 0, 0, 0)
}
extern "C" fn cap_input_device(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    av_state().lock().unwrap().capture_input_device.get(&(obj as usize)).copied().unwrap_or(0) as *mut c_void
}
extern "C" fn dev_fmt_media_type(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    nsstring_from_str("vide")
}
extern "C" fn engine_main_mixer(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let cls = objc_getClass(b"AVAudioMixerNode\0".as_ptr() as *const c_char);
    class_createInstance(cls, 0)
}

const AV_CLASS_SYMBOLS: &[(&str, &str, &str)] = &[
    ("AVAsset", "_OBJC_CLASS_$_AVAsset", "_OBJC_METACLASS_$_AVAsset"),
    ("AVURLAsset", "_OBJC_CLASS_$_AVURLAsset", "_OBJC_METACLASS_$_AVURLAsset"),
    ("AVAssetTrack", "_OBJC_CLASS_$_AVAssetTrack", "_OBJC_METACLASS_$_AVAssetTrack"),
    ("AVAssetReader", "_OBJC_CLASS_$_AVAssetReader", "_OBJC_METACLASS_$_AVAssetReader"),
    ("AVAssetReaderTrackOutput", "_OBJC_CLASS_$_AVAssetReaderTrackOutput", "_OBJC_METACLASS_$_AVAssetReaderTrackOutput"),
    ("AVAssetImageGenerator", "_OBJC_CLASS_$_AVAssetImageGenerator", "_OBJC_METACLASS_$_AVAssetImageGenerator"),
    ("AVAssetExportSession", "_OBJC_CLASS_$_AVAssetExportSession", "_OBJC_METACLASS_$_AVAssetExportSession"),
    ("AVPlayer", "_OBJC_CLASS_$_AVPlayer", "_OBJC_METACLASS_$_AVPlayer"),
    ("AVPlayerItem", "_OBJC_CLASS_$_AVPlayerItem", "_OBJC_METACLASS_$_AVPlayerItem"),
    ("AVPlayerLayer", "_OBJC_CLASS_$_AVPlayerLayer", "_OBJC_METACLASS_$_AVPlayerLayer"),
    ("AVAudioEngine", "_OBJC_CLASS_$_AVAudioEngine", "_OBJC_METACLASS_$_AVAudioEngine"),
    ("AVAudioPlayerNode", "_OBJC_CLASS_$_AVAudioPlayerNode", "_OBJC_METACLASS_$_AVAudioPlayerNode"),
    ("AVAudioMixerNode", "_OBJC_CLASS_$_AVAudioMixerNode", "_OBJC_METACLASS_$_AVAudioMixerNode"),
    ("AVAudioSinkNode", "_OBJC_CLASS_$_AVAudioSinkNode", "_OBJC_METACLASS_$_AVAudioSinkNode"),
    ("AVAudioSourceNode", "_OBJC_CLASS_$_AVAudioSourceNode", "_OBJC_METACLASS_$_AVAudioSourceNode"),
    ("AVAudioUnitTimePitch", "_OBJC_CLASS_$_AVAudioUnitTimePitch", "_OBJC_METACLASS_$_AVAudioUnitTimePitch"),
    ("AVAudioPlayer", "_OBJC_CLASS_$_AVAudioPlayer", "_OBJC_METACLASS_$_AVAudioPlayer"),
    ("AVAudioRecorder", "_OBJC_CLASS_$_AVAudioRecorder", "_OBJC_METACLASS_$_AVAudioRecorder"),
    ("AVAudioConverter", "_OBJC_CLASS_$_AVAudioConverter", "_OBJC_METACLASS_$_AVAudioConverter"),
    ("AVAudioFile", "_OBJC_CLASS_$_AVAudioFile", "_OBJC_METACLASS_$_AVAudioFile"),
    ("AVAudioFormat", "_OBJC_CLASS_$_AVAudioFormat", "_OBJC_METACLASS_$_AVAudioFormat"),
    ("AVAudioPCMBuffer", "_OBJC_CLASS_$_AVAudioPCMBuffer", "_OBJC_METACLASS_$_AVAudioPCMBuffer"),
    ("AVSampleBufferAudioRenderer", "_OBJC_CLASS_$_AVSampleBufferAudioRenderer", "_OBJC_METACLASS_$_AVSampleBufferAudioRenderer"),
    ("AVSampleBufferRenderSynchronizer", "_OBJC_CLASS_$_AVSampleBufferRenderSynchronizer", "_OBJC_METACLASS_$_AVSampleBufferRenderSynchronizer"),
    ("AVAudioRoutingArbiter", "_OBJC_CLASS_$_AVAudioRoutingArbiter", "_OBJC_METACLASS_$_AVAudioRoutingArbiter"),
    ("AVCaptureSession", "_OBJC_CLASS_$_AVCaptureSession", "_OBJC_METACLASS_$_AVCaptureSession"),
    ("AVCaptureDevice", "_OBJC_CLASS_$_AVCaptureDevice", "_OBJC_METACLASS_$_AVCaptureDevice"),
    ("AVCaptureDeviceDiscoverySession", "_OBJC_CLASS_$_AVCaptureDeviceDiscoverySession", "_OBJC_METACLASS_$_AVCaptureDeviceDiscoverySession"),
    ("AVCaptureDeviceFormat", "_OBJC_CLASS_$_AVCaptureDeviceFormat", "_OBJC_METACLASS_$_AVCaptureDeviceFormat"),
    ("AVCaptureDeviceInput", "_OBJC_CLASS_$_AVCaptureDeviceInput", "_OBJC_METACLASS_$_AVCaptureDeviceInput"),
    ("AVCaptureVideoDataOutput", "_OBJC_CLASS_$_AVCaptureVideoDataOutput", "_OBJC_METACLASS_$_AVCaptureVideoDataOutput"),
];

pub fn init_avfoundation() {
    AV_INIT.get_or_init(|| {
        init_foundation_classes();
        for (idx, &(_, val)) in AV_KEY_SPECS.iter().enumerate() {
            AV_KEY_SLOTS[idx].store(nsstring_from_str(val) as usize, Ordering::Release);
        }
        let ns_obj = objc_getClass(b"NSObject\0".as_ptr() as *const c_char);

        let av_asset = reg_class("AVAsset", ns_obj);
        add_class_method(av_asset, "assetWithURL:", asset_with_url as *const c_void);
        add_method(av_asset, "duration", av_zero_cmtime as *const c_void);
        add_method(av_asset, "tracks", av_empty_array as *const c_void);
        add_method(av_asset, "tracksWithMediaType:", av_empty_array as *const c_void);
        add_method(av_asset, "isPlayable", av_yes as *const c_void);
        add_method(av_asset, "isReadable", av_yes as *const c_void);

        let av_url_asset = reg_class("AVURLAsset", av_asset);
        add_class_method(av_url_asset, "URLAssetWithURL:options:", asset_with_url as *const c_void);
        add_method(av_url_asset, "initWithURL:options:", asset_init_url as *const c_void);
        add_method(av_url_asset, "URL", asset_get_url as *const c_void);

        let av_track = reg_class("AVAssetTrack", ns_obj);
        add_method(av_track, "isEnabled", av_yes as *const c_void);

        let av_reader = reg_class("AVAssetReader", ns_obj);
        add_class_method(av_reader, "assetReaderWithAsset:error:", reader_with_asset as *const c_void);
        add_method(av_reader, "initWithAsset:error:", reader_init_asset as *const c_void);
        add_method(av_reader, "canAddOutput:", av_yes as *const c_void);
        add_method(av_reader, "addOutput:", reader_add_output as *const c_void);
        add_method(av_reader, "startReading", reader_start as *const c_void);
        add_method(av_reader, "cancelReading", reader_cancel as *const c_void);
        add_method(av_reader, "status", reader_status as *const c_void);

        let av_reader_out = reg_class("AVAssetReaderTrackOutput", ns_obj);
        add_class_method(av_reader_out, "assetReaderTrackOutputWithTrack:outputSettings:", track_out_new as *const c_void);
        add_method(av_reader_out, "initWithTrack:outputSettings:", track_out_init as *const c_void);
        add_method(av_reader_out, "copyNextSampleBuffer", av_noop as *const c_void);

        let av_player_item = reg_class("AVPlayerItem", ns_obj);
        add_class_method(av_player_item, "playerItemWithURL:", item_with_asset as *const c_void);
        add_class_method(av_player_item, "playerItemWithAsset:", item_with_asset as *const c_void);
        add_method(av_player_item, "initWithURL:", item_init_asset as *const c_void);
        add_method(av_player_item, "initWithAsset:", item_init_asset as *const c_void);
        add_method(av_player_item, "asset", item_asset as *const c_void);
        add_method(av_player_item, "status", av_yes as *const c_void);
        add_method(av_player_item, "duration", av_zero_cmtime as *const c_void);
        add_method(av_player_item, "currentTime", av_zero_cmtime as *const c_void);

        let av_player = reg_class("AVPlayer", ns_obj);
        add_class_method(av_player, "playerWithURL:", player_with_item as *const c_void);
        add_class_method(av_player, "playerWithPlayerItem:", player_with_item as *const c_void);
        add_method(av_player, "initWithURL:", player_init_item as *const c_void);
        add_method(av_player, "initWithPlayerItem:", player_init_item as *const c_void);
        add_method(av_player, "play", player_play as *const c_void);
        add_method(av_player, "pause", player_pause as *const c_void);
        add_method(av_player, "rate", player_rate as *const c_void);
        add_method(av_player, "setRate:", player_set_rate as *const c_void);
        add_method(av_player, "volume", player_volume as *const c_void);
        add_method(av_player, "setVolume:", player_set_volume as *const c_void);
        add_method(av_player, "isMuted", player_is_muted as *const c_void);
        add_method(av_player, "setMuted:", player_set_muted as *const c_void);
        add_method(av_player, "currentItem", player_current_item as *const c_void);
        add_method(av_player, "replaceCurrentItemWithPlayerItem:", player_replace_item as *const c_void);
        add_method(av_player, "currentTime", player_current_time as *const c_void);
        add_method(av_player, "status", av_yes as *const c_void);

        let av_player_layer = reg_class("AVPlayerLayer", ns_obj);
        add_class_method(av_player_layer, "playerLayerWithPlayer:", layer_with_player as *const c_void);
        add_method(av_player_layer, "player", layer_player as *const c_void);
        add_method(av_player_layer, "setPlayer:", layer_set_player as *const c_void);

        let av_engine = reg_class("AVAudioEngine", ns_obj);
        add_method(av_engine, "attachNode:", engine_attach as *const c_void);
        add_method(av_engine, "detachNode:", av_noop as *const c_void);
        add_method(av_engine, "connect:to:format:", av_noop as *const c_void);
        add_method(av_engine, "startAndReturnError:", engine_start as *const c_void);
        add_method(av_engine, "stop", engine_stop as *const c_void);
        add_method(av_engine, "pause", engine_stop as *const c_void);
        add_method(av_engine, "isRunning", engine_is_running as *const c_void);
        add_method(av_engine, "mainMixerNode", engine_main_mixer as *const c_void);

        let av_pnode = reg_class("AVAudioPlayerNode", ns_obj);
        add_method(av_pnode, "play", node_play as *const c_void);
        add_method(av_pnode, "pause", node_stop as *const c_void);
        add_method(av_pnode, "stop", node_stop as *const c_void);
        add_method(av_pnode, "isPlaying", node_is_playing as *const c_void);
        add_method(av_pnode, "volume", node_volume as *const c_void);
        add_method(av_pnode, "setVolume:", node_set_volume as *const c_void);
        add_method(av_pnode, "scheduleBuffer:completionHandler:", av_noop as *const c_void);

        let av_fmt = reg_class("AVAudioFormat", ns_obj);
        add_method(av_fmt, "initStandardFormatWithSampleRate:channels:", format_init_std as *const c_void);
        add_method(av_fmt, "sampleRate", format_sample_rate as *const c_void);
        add_method(av_fmt, "channelCount", format_channels as *const c_void);

        let av_pcm = reg_class("AVAudioPCMBuffer", ns_obj);
        add_method(av_pcm, "initWithPCMFormat:frameCapacity:", pcm_init as *const c_void);
        add_method(av_pcm, "frameCapacity", pcm_capacity as *const c_void);
        add_method(av_pcm, "frameLength", pcm_length as *const c_void);
        add_method(av_pcm, "setFrameLength:", pcm_set_length as *const c_void);
        add_method(av_pcm, "floatChannelData", pcm_float_data as *const c_void);

        let av_sb_renderer = reg_class("AVSampleBufferAudioRenderer", ns_obj);
        add_method(av_sb_renderer, "enqueueSampleBuffer:", av_noop as *const c_void);
        add_method(av_sb_renderer, "flush", av_noop as *const c_void);
        add_method(av_sb_renderer, "volume", player_volume as *const c_void);
        add_method(av_sb_renderer, "setVolume:", player_set_volume as *const c_void);
        add_method(av_sb_renderer, "isMuted", player_is_muted as *const c_void);
        add_method(av_sb_renderer, "setMuted:", player_set_muted as *const c_void);
        add_method(av_sb_renderer, "isReadyForMoreMediaData", av_yes as *const c_void);
        add_method(av_sb_renderer, "status", av_yes as *const c_void);

        let av_sb_sync = reg_class("AVSampleBufferRenderSynchronizer", ns_obj);
        add_method(av_sb_sync, "addRenderer:", sync_add_renderer as *const c_void);
        add_method(av_sb_sync, "renderers", sync_renderers as *const c_void);
        add_method(av_sb_sync, "rate", player_rate as *const c_void);
        add_method(av_sb_sync, "setRate:", player_set_rate as *const c_void);
        add_method(av_sb_sync, "currentTime", player_current_time as *const c_void);

        let av_arbiter = reg_class("AVAudioRoutingArbiter", ns_obj);
        add_class_method(av_arbiter, "sharedRoutingArbiter", arbiter_shared as *const c_void);
        add_method(av_arbiter, "beginArbitrationWithAudioSessionCategory:completionHandler:", av_noop as *const c_void);
        add_method(av_arbiter, "leaveArbitration", av_noop as *const c_void);

        let av_cap_session = reg_class("AVCaptureSession", ns_obj);
        add_method(av_cap_session, "startRunning", cap_start as *const c_void);
        add_method(av_cap_session, "stopRunning", cap_stop as *const c_void);
        add_method(av_cap_session, "isRunning", cap_is_running as *const c_void);
        add_method(av_cap_session, "canAddInput:", av_yes as *const c_void);
        add_method(av_cap_session, "addInput:", cap_add_input as *const c_void);
        add_method(av_cap_session, "canAddOutput:", av_yes as *const c_void);
        add_method(av_cap_session, "addOutput:", cap_add_output as *const c_void);
        add_method(av_cap_session, "beginConfiguration", av_noop as *const c_void);
        add_method(av_cap_session, "commitConfiguration", av_noop as *const c_void);

        let av_cap_dev = reg_class("AVCaptureDevice", ns_obj);
        add_class_method(av_cap_dev, "defaultDeviceWithMediaType:", av_noop as *const c_void);
        add_class_method(av_cap_dev, "devices", av_empty_array as *const c_void);
        add_class_method(av_cap_dev, "devicesWithMediaType:", av_empty_array as *const c_void);
        add_class_method(av_cap_dev, "authorizationStatusForMediaType:", dev_auth_status as *const c_void);
        add_method(av_cap_dev, "localizedName", dev_localized_name as *const c_void);
        add_method(av_cap_dev, "uniqueID", dev_unique_id as *const c_void);

        let av_cap_vout = reg_class("AVCaptureVideoDataOutput", ns_obj);
        add_method(av_cap_vout, "setSampleBufferDelegate:queue:", vout_set_delegate as *const c_void);
        add_method(av_cap_vout, "sampleBufferDelegate", vout_delegate as *const c_void);
        add_method(av_cap_vout, "setVideoSettings:", av_noop as *const c_void);
        add_method(av_cap_vout, "setAlwaysDiscardsLateVideoFrames:", av_noop as *const c_void);

        let av_audio_player = reg_class("AVAudioPlayer", ns_obj);
        add_method(av_audio_player, "initWithContentsOfURL:error:", audio_player_init as *const c_void);
        add_method(av_audio_player, "initWithData:error:", audio_player_init as *const c_void);
        add_method(av_audio_player, "prepareToPlay", av_yes as *const c_void);
        add_method(av_audio_player, "play", audio_player_play as *const c_void);
        add_method(av_audio_player, "pause", audio_player_stop as *const c_void);
        add_method(av_audio_player, "stop", audio_player_stop as *const c_void);
        add_method(av_audio_player, "isPlaying", audio_player_is_playing as *const c_void);
        add_method(av_audio_player, "volume", player_volume as *const c_void);
        add_method(av_audio_player, "setVolume:", player_set_volume as *const c_void);
        add_method(av_audio_player, "duration", audio_player_duration as *const c_void);
        add_method(av_audio_player, "currentTime", audio_player_time as *const c_void);
        add_method(av_audio_player, "setCurrentTime:", audio_player_set_time as *const c_void);
        add_method(av_audio_player, "numberOfLoops", audio_player_loops as *const c_void);
        add_method(av_audio_player, "setNumberOfLoops:", audio_player_set_loops as *const c_void);
        add_method(av_audio_player, "delegate", obj_delegate as *const c_void);
        add_method(av_audio_player, "setDelegate:", obj_set_delegate as *const c_void);
        add_method(av_audio_player, "url", obj_url as *const c_void);

        let av_audio_recorder = reg_class("AVAudioRecorder", ns_obj);
        add_method(av_audio_recorder, "initWithURL:settings:error:", audio_recorder_init as *const c_void);
        add_method(av_audio_recorder, "prepareToRecord", av_yes as *const c_void);
        add_method(av_audio_recorder, "record", audio_recorder_record as *const c_void);
        add_method(av_audio_recorder, "pause", audio_recorder_stop as *const c_void);
        add_method(av_audio_recorder, "stop", audio_recorder_stop as *const c_void);
        add_method(av_audio_recorder, "isRecording", audio_recorder_is_recording as *const c_void);
        add_method(av_audio_recorder, "url", obj_url as *const c_void);
        add_method(av_audio_recorder, "delegate", obj_delegate as *const c_void);
        add_method(av_audio_recorder, "setDelegate:", obj_set_delegate as *const c_void);
        add_method(av_audio_recorder, "isMeteringEnabled", audio_recorder_is_metering as *const c_void);
        add_method(av_audio_recorder, "setMeteringEnabled:", audio_recorder_set_metering as *const c_void);
        add_method(av_audio_recorder, "updateMeters", av_noop as *const c_void);

        let av_audio_converter = reg_class("AVAudioConverter", ns_obj);
        add_method(av_audio_converter, "initFromFormat:toFormat:", av_conv_init as *const c_void);
        add_method(av_audio_converter, "inputFormat", av_conv_in_fmt as *const c_void);
        add_method(av_audio_converter, "outputFormat", av_conv_out_fmt as *const c_void);
        add_method(av_audio_converter, "reset", av_noop as *const c_void);
        add_method(av_audio_converter, "convertToBuffer:fromBuffer:error:", av_yes as *const c_void);
        add_method(av_audio_converter, "convertToBuffer:error:withInputFromBlock:", av_noop as *const c_void);

        let av_audio_file = reg_class("AVAudioFile", ns_obj);
        add_method(av_audio_file, "initForReading:error:", av_file_init as *const c_void);
        add_method(av_audio_file, "initForWriting:settings:error:", av_file_init as *const c_void);
        add_method(av_audio_file, "url", obj_url as *const c_void);
        add_method(av_audio_file, "fileFormat", av_file_format as *const c_void);
        add_method(av_audio_file, "processingFormat", av_file_format as *const c_void);
        add_method(av_audio_file, "length", av_noop as *const c_void);
        add_method(av_audio_file, "framePosition", av_file_pos as *const c_void);
        add_method(av_audio_file, "setFramePosition:", av_file_set_pos as *const c_void);
        add_method(av_audio_file, "readIntoBuffer:error:", av_yes as *const c_void);
        add_method(av_audio_file, "writeFromBuffer:error:", av_yes as *const c_void);

        let av_mixer = reg_class("AVAudioMixerNode", ns_obj);
        add_method(av_mixer, "outputVolume", node_volume as *const c_void);
        add_method(av_mixer, "setOutputVolume:", node_set_volume as *const c_void);
        add_method(av_mixer, "volume", node_volume as *const c_void);
        add_method(av_mixer, "setVolume:", node_set_volume as *const c_void);
        add_method(av_mixer, "nextAvailableInputBus", av_noop as *const c_void);
        add_method(av_mixer, "inputFormatForBus:", av_noop as *const c_void);
        add_method(av_mixer, "outputFormatForBus:", av_noop as *const c_void);

        let av_sink = reg_class("AVAudioSinkNode", ns_obj);
        add_method(av_sink, "initWithReceiverBlock:", track_out_init as *const c_void);

        let av_source = reg_class("AVAudioSourceNode", ns_obj);
        add_method(av_source, "initWithRenderBlock:", track_out_init as *const c_void);
        add_method(av_source, "initWithFormat:renderBlock:", track_out_init as *const c_void);

        let av_tp = reg_class("AVAudioUnitTimePitch", ns_obj);
        add_method(av_tp, "rate", tp_rate as *const c_void);
        add_method(av_tp, "setRate:", tp_set_rate as *const c_void);
        add_method(av_tp, "pitch", tp_pitch as *const c_void);
        add_method(av_tp, "setPitch:", tp_set_pitch as *const c_void);
        add_method(av_tp, "overlap", tp_overlap as *const c_void);
        add_method(av_tp, "setOverlap:", tp_set_overlap as *const c_void);
        add_method(av_tp, "bypass", tp_bypass as *const c_void);
        add_method(av_tp, "setBypass:", tp_set_bypass as *const c_void);

        let av_img_gen = reg_class("AVAssetImageGenerator", ns_obj);
        add_class_method(av_img_gen, "assetImageGeneratorWithAsset:", img_gen_with_asset as *const c_void);
        add_method(av_img_gen, "initWithAsset:", img_gen_init as *const c_void);
        add_method(av_img_gen, "asset", img_gen_asset as *const c_void);
        add_method(av_img_gen, "appliesPreferredTrackTransform", img_gen_transform as *const c_void);
        add_method(av_img_gen, "setAppliesPreferredTrackTransform:", img_gen_set_transform as *const c_void);
        add_method(av_img_gen, "copyCGImageAtTime:actualTime:error:", av_noop as *const c_void);
        add_method(av_img_gen, "generateCGImagesAsynchronouslyForTimes:completionHandler:", av_noop as *const c_void);
        add_method(av_img_gen, "cancelAllCGImageGeneration", av_noop as *const c_void);

        let av_export = reg_class("AVAssetExportSession", ns_obj);
        add_class_method(av_export, "exportSessionWithAsset:presetName:", export_with_asset as *const c_void);
        add_method(av_export, "initWithAsset:presetName:", export_init as *const c_void);
        add_method(av_export, "asset", export_asset as *const c_void);
        add_method(av_export, "presetName", export_preset as *const c_void);
        add_method(av_export, "outputURL", export_url as *const c_void);
        add_method(av_export, "setOutputURL:", export_set_url as *const c_void);
        add_method(av_export, "outputFileType", export_type as *const c_void);
        add_method(av_export, "setOutputFileType:", export_set_type as *const c_void);
        add_method(av_export, "status", export_status as *const c_void);
        add_method(av_export, "progress", export_progress as *const c_void);
        add_method(av_export, "exportAsynchronouslyWithCompletionHandler:", av_noop as *const c_void);
        add_method(av_export, "cancelExport", export_cancel as *const c_void);

        let av_disc = reg_class("AVCaptureDeviceDiscoverySession", ns_obj);
        add_class_method(av_disc, "discoverySessionWithDeviceTypes:mediaType:position:", discovery_session_create as *const c_void);
        add_method(av_disc, "devices", av_empty_array as *const c_void);

        let av_dev_fmt = reg_class("AVCaptureDeviceFormat", ns_obj);
        add_method(av_dev_fmt, "mediaType", dev_fmt_media_type as *const c_void);
        add_method(av_dev_fmt, "formatDescription", av_noop as *const c_void);
        add_method(av_dev_fmt, "videoSupportedFrameRateRanges", av_empty_array as *const c_void);

        let av_cap_input = reg_class("AVCaptureDeviceInput", ns_obj);
        add_class_method(av_cap_input, "deviceInputWithDevice:error:", cap_input_with_dev as *const c_void);
        add_method(av_cap_input, "initWithDevice:error:", cap_input_init as *const c_void);
        add_method(av_cap_input, "device", cap_input_device as *const c_void);
    });
}

pub fn register_avfoundation_symbols(syms: &mut HashMap<&'static str, usize>) {
    init_avfoundation();
    for (idx, &(sym, _)) in AV_KEY_SPECS.iter().enumerate() {
        syms.insert(sym, (&AV_KEY_SLOTS[idx] as *const AtomicUsize) as usize);
    }
    for &(name, cls_sym, meta_sym) in AV_CLASS_SYMBOLS {
        let cname = CString::new(name).unwrap();
        let cls = objc_getClass(cname.as_ptr() as *const c_char);
        if !cls.is_null() {
            syms.insert(cls_sym, cls as usize);
            let meta = object_getClass(cls as *const c_void);
            if !meta.is_null() {
                syms.insert(meta_sym, meta as usize);
            }
        }
    }
}
