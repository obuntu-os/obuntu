//! Obuntu's macOS frameworks, one module each. `resolve` asks every module in turn.
pub mod abi;
pub mod archinfo;
pub mod blocks;
pub mod ipc;
pub mod xpc;
pub mod cfnetwork;
pub mod cg_ext;
pub mod compression;
pub mod lzfse;
pub mod corefoundation;
pub mod coregraphics;
pub mod coretext;
pub mod crypto;
pub mod darwin_stdio;
pub mod dispatch;
pub mod foundation;
pub mod imported;
pub mod iokit;
pub mod kqueue;
pub mod libc_shim;
pub mod libcxx;
pub mod libsystem_ext;
pub mod mach;
pub mod macos_version;
pub mod objc;
pub mod objc_classes;
pub mod oslock;
pub mod security;
mod session_bus;
pub mod services;
pub mod sysctl;
pub mod tsd;
pub mod ui_consts;
pub mod metal;
pub mod quartzcore;
pub mod corevideo;
pub mod sys;
pub mod vdsp;
pub mod javascriptcore;
pub mod webkit;
pub mod appkit;
pub mod audio;
pub mod coremedia;
pub mod videotoolbox;
pub mod avfoundation;
pub mod mediaplayer;
pub mod screencapture;
pub mod sqlite3;
pub mod opendirectory;
pub mod swift;

pub fn resolve(name: &str) -> Option<u64> {
    foundation::ensure();
    appkit::ensure();
    quartzcore::ensure();
    metal::ensure();
    webkit::ensure();
    avfoundation::ensure();
    mediaplayer::ensure();
    screencapture::ensure();
    sys::ensure();
    opendirectory::ensure();
    security::ensure();
    services::ensure();
    objc_classes::ensure();
    swift::ensure();
    tsd::resolve(name)
        .or_else(|| darwin_stdio::resolve(name))
        .or_else(|| archinfo::resolve(name))
        .or_else(|| foundation::resolve(name))
        .or_else(|| appkit::resolve(name))
        .or_else(|| libsystem_ext::resolve(name))
        .or_else(|| libcxx::resolve(name))
        .or_else(|| corefoundation::resolve(name))
        .or_else(|| cfnetwork::resolve(name))
        .or_else(|| screencapture::resolve(name))
        .or_else(|| coregraphics::resolve(name))
        .or_else(|| cg_ext::resolve(name))
        .or_else(|| ui_consts::resolve(name))
        .or_else(|| coretext::resolve(name))
        .or_else(|| objc::resolve(name))
        .or_else(|| security::resolve(name))
        .or_else(|| iokit::resolve(name))
        .or_else(|| services::resolve(name))
        .or_else(|| audio::resolve(name))
        .or_else(|| coremedia::resolve(name))
        .or_else(|| videotoolbox::resolve(name))
        .or_else(|| avfoundation::resolve(name))
        .or_else(|| mediaplayer::resolve(name))
        .or_else(|| sqlite3::resolve(name))
        .or_else(|| sys::resolve(name))
        .or_else(|| vdsp::resolve(name))
        .or_else(|| compression::resolve(name))
        .or_else(|| quartzcore::resolve(name))
        .or_else(|| metal::resolve(name))
        .or_else(|| corevideo::resolve(name))
        .or_else(|| javascriptcore::resolve(name))
        .or_else(|| webkit::resolve(name))
        .or_else(|| swift::resolve(name))
}
