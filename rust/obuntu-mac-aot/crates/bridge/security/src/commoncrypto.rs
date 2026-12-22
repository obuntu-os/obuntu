//! CommonCrypto: digests, `CCHmac`, `CCCrypt`/`CCCryptor` and random bytes.
//!
//! Digest and HMAC contexts are the app's own memory and hold the whole state, so a context
//! may be copied or dropped at any point, as on macOS.

use crate::algorithm::Hash;
use crate::ossl::{self, Owned, P};
use crate::sha2::{self, Sha256, Sha512};
use std::ffi::c_void;

pub const SUCCESS: i32 = 0;
pub const PARAM_ERROR: i32 = -4300;
pub const BUFFER_TOO_SMALL: i32 = -4301;
pub const MEMORY_FAILURE: i32 = -4302;
pub const ALIGNMENT_ERROR: i32 = -4303;
pub const DECODE_ERROR: i32 = -4304;
pub const UNIMPLEMENTED: i32 = -4305;
pub const RNG_FAILURE: i32 = -4307;
pub const KEY_SIZE_ERROR: i32 = -4310;

fn bytes<'a>(data: *const u8, length: usize) -> &'a [u8] {
    if data.is_null() || length == 0 { &[] } else { unsafe { std::slice::from_raw_parts(data, length) } }
}

// --- One-shot digests ---

macro_rules! one_shot {
    ($($name:ident => $function:ident;)*) => {$(
        pub extern "C" fn $name(data: *const u8, length: u32, out: *mut u8) -> *mut u8 {
            if out.is_null() {
                return out;
            }
            let data = bytes(data, length as usize);
            unsafe { ossl::$function(data.as_ptr(), data.len(), out) };
            out
        }
    )*};
}
one_shot! {
    cc_md4 => MD4;
    cc_md5 => MD5;
    cc_sha1 => SHA1;
    cc_sha224 => SHA224;
    cc_sha256 => SHA256;
    cc_sha384 => SHA384;
    cc_sha512 => SHA512;
}

// --- Streaming digests whose OpenSSL state has Apple's layout ---

macro_rules! streaming {
    ($($init:ident $update:ident $last:ident => $openssl_init:ident $openssl_update:ident $openssl_final:ident;)*) => {$(
        pub extern "C" fn $init(context: *mut c_void) -> i32 {
            if context.is_null() { 0 } else { unsafe { ossl::$openssl_init(context) } }
        }
        pub extern "C" fn $update(context: *mut c_void, data: *const u8, length: u32) -> i32 {
            if context.is_null() {
                return 0;
            }
            let data = bytes(data, length as usize);
            unsafe { ossl::$openssl_update(context, data.as_ptr() as *const c_void, data.len()) }
        }
        pub extern "C" fn $last(out: *mut u8, context: *mut c_void) -> i32 {
            if context.is_null() || out.is_null() { 0 } else { unsafe { ossl::$openssl_final(out, context) } }
        }
    )*};
}
streaming! {
    cc_md4_init cc_md4_update cc_md4_final => MD4_Init MD4_Update MD4_Final;
    cc_md5_init cc_md5_update cc_md5_final => MD5_Init MD5_Update MD5_Final;
    cc_sha1_init cc_sha1_update cc_sha1_final => SHA1_Init SHA1_Update SHA1_Final;
}

// --- SHA-2 ---

/// Runs `work` on the state in the app's context, which need only be 4-byte aligned.
fn with_state<S: Copy>(context: *mut c_void, work: impl FnOnce(&mut S)) -> i32 {
    if context.is_null() {
        return 0;
    }
    unsafe {
        let mut state = (context as *const S).read_unaligned();
        work(&mut state);
        (context as *mut S).write_unaligned(state);
    }
    1
}

macro_rules! sha2_streaming {
    ($($init:ident $update:ident $last:ident => $state:ident $initial:ident $length:literal;)*) => {$(
        pub extern "C" fn $init(context: *mut c_void) -> i32 {
            if context.is_null() {
                return 0;
            }
            unsafe { (context as *mut $state).write_unaligned($state::new(sha2::$initial)) };
            1
        }
        pub extern "C" fn $update(context: *mut c_void, data: *const u8, length: u32) -> i32 {
            with_state::<$state>(context, |s| s.update(bytes(data, length as usize)))
        }
        pub extern "C" fn $last(out: *mut u8, context: *mut c_void) -> i32 {
            if out.is_null() {
                return 0;
            }
            let out = unsafe { std::slice::from_raw_parts_mut(out, $length) };
            with_state::<$state>(context, |s| s.finish(out))
        }
    )*};
}
sha2_streaming! {
    cc_sha224_init cc_sha224_update cc_sha224_final => Sha256 SHA224_INITIAL 28;
    cc_sha256_init cc_sha256_update cc_sha256_final => Sha256 SHA256_INITIAL 32;
    cc_sha384_init cc_sha384_update cc_sha384_final => Sha512 SHA384_INITIAL 48;
    cc_sha512_init cc_sha512_update cc_sha512_final => Sha512 SHA512_INITIAL 64;
}

// --- HMAC ---

/// `CCHmacAlgorithm`.
#[derive(Clone, Copy)]
enum HmacHash {
    Md5,
    Sha(Hash),
}

fn hmac_hash(algorithm: u32) -> Option<HmacHash> {
    Some(match algorithm {
        0 => HmacHash::Sha(Hash::Sha1),
        1 => HmacHash::Md5,
        2 => HmacHash::Sha(Hash::Sha256),
        3 => HmacHash::Sha(Hash::Sha384),
        4 => HmacHash::Sha(Hash::Sha512),
        5 => HmacHash::Sha(Hash::Sha224),
        _ => return None,
    })
}

impl HmacHash {
    fn block(self) -> usize {
        match self {
            HmacHash::Sha(Hash::Sha384 | Hash::Sha512) => 128,
            _ => 64,
        }
    }

    fn length(self) -> usize {
        match self {
            HmacHash::Md5 => 16,
            HmacHash::Sha(h) => h.length(),
        }
    }

    fn init(self, state: *mut c_void) {
        match self {
            HmacHash::Md5 => cc_md5_init(state),
            HmacHash::Sha(Hash::Sha1) => cc_sha1_init(state),
            HmacHash::Sha(Hash::Sha224) => cc_sha224_init(state),
            HmacHash::Sha(Hash::Sha256) => cc_sha256_init(state),
            HmacHash::Sha(Hash::Sha384) => cc_sha384_init(state),
            HmacHash::Sha(Hash::Sha512) => cc_sha512_init(state),
        };
    }

    fn update(self, state: *mut c_void, mut data: &[u8]) {
        let update = match self {
            HmacHash::Md5 => cc_md5_update,
            HmacHash::Sha(Hash::Sha1) => cc_sha1_update,
            HmacHash::Sha(Hash::Sha224) => cc_sha224_update,
            HmacHash::Sha(Hash::Sha256) => cc_sha256_update,
            HmacHash::Sha(Hash::Sha384) => cc_sha384_update,
            HmacHash::Sha(Hash::Sha512) => cc_sha512_update,
        };
        while !data.is_empty() {
            let take = data.len().min(1 << 30);
            update(state, data.as_ptr(), take as u32);
            data = &data[take..];
        }
    }

    fn finish(self, state: *mut c_void) -> [u8; 64] {
        let mut out = [0; 64];
        let last = match self {
            HmacHash::Md5 => cc_md5_final,
            HmacHash::Sha(Hash::Sha1) => cc_sha1_final,
            HmacHash::Sha(Hash::Sha224) => cc_sha224_final,
            HmacHash::Sha(Hash::Sha256) => cc_sha256_final,
            HmacHash::Sha(Hash::Sha384) => cc_sha384_final,
            HmacHash::Sha(Hash::Sha512) => cc_sha512_final,
        };
        last(out.as_mut_ptr(), state);
        out
    }
}

/// What `CCHmacContext` (384 bytes, 4-byte aligned) holds.
#[repr(C, align(8))]
#[derive(Clone, Copy)]
struct Hmac {
    algorithm: u32,
    reserved: u32,
    /// The running inner hash.
    inner: [u64; 26],
    outer_pad: [u8; 128],
}
const _: () = assert!(std::mem::size_of::<Hmac>() <= 384);

impl Hmac {
    fn new(algorithm: u32, key: &[u8]) -> Option<Hmac> {
        let hash = hmac_hash(algorithm)?;
        let mut state = Hmac { algorithm, reserved: 0, inner: [0; 26], outer_pad: [0; 128] };
        let inner = state.inner.as_mut_ptr() as *mut c_void;
        let mut pad = [0u8; 128];
        if key.len() > hash.block() {
            hash.init(inner);
            hash.update(inner, key);
            pad[..hash.length()].copy_from_slice(&hash.finish(inner)[..hash.length()]);
        } else {
            pad[..key.len()].copy_from_slice(key);
        }
        for (o, k) in state.outer_pad.iter_mut().zip(pad) {
            *o = k ^ 0x5c;
        }
        pad.iter_mut().for_each(|k| *k ^= 0x36);
        hash.init(inner);
        hash.update(inner, &pad[..hash.block()]);
        Some(state)
    }

    fn update(&mut self, data: &[u8]) {
        if let Some(hash) = hmac_hash(self.algorithm) {
            hash.update(self.inner.as_mut_ptr() as *mut c_void, data);
        }
    }

    fn finish(mut self, out: *mut u8) {
        let Some(hash) = hmac_hash(self.algorithm) else { return };
        let inner = self.inner.as_mut_ptr() as *mut c_void;
        let digest = hash.finish(inner);
        hash.init(inner);
        hash.update(inner, &self.outer_pad[..hash.block()]);
        hash.update(inner, &digest[..hash.length()]);
        let mac = hash.finish(inner);
        unsafe { std::ptr::copy_nonoverlapping(mac.as_ptr(), out, hash.length()) };
    }
}

pub extern "C" fn cc_hmac(algorithm: u32, key: *const u8, key_length: usize, data: *const u8, data_length: usize, out: *mut u8) {
    if out.is_null() {
        return;
    }
    if let Some(mut hmac) = Hmac::new(algorithm, bytes(key, key_length)) {
        hmac.update(bytes(data, data_length));
        hmac.finish(out);
    }
}

pub extern "C" fn cc_hmac_init(context: *mut c_void, algorithm: u32, key: *const u8, key_length: usize) {
    if context.is_null() {
        return;
    }
    if let Some(hmac) = Hmac::new(algorithm, bytes(key, key_length)) {
        unsafe { (context as *mut Hmac).write_unaligned(hmac) };
    }
}

pub extern "C" fn cc_hmac_update(context: *mut c_void, data: *const u8, length: usize) {
    with_state::<Hmac>(context, |h| h.update(bytes(data, length)));
}

pub extern "C" fn cc_hmac_final(context: *mut c_void, out: *mut u8) {
    if context.is_null() || out.is_null() {
        return;
    }
    unsafe { (context as *const Hmac).read_unaligned() }.finish(out);
}

// --- Block ciphers ---

const ENCRYPT: u32 = 0;
const DECRYPT: u32 = 1;
const ALGORITHM_AES: u32 = 0;
const ALGORITHM_DES: u32 = 1;
const ALGORITHM_3DES: u32 = 2;
const OPTION_PKCS7_PADDING: u32 = 1;
const OPTION_ECB_MODE: u32 = 2;

struct Cryptor {
    context: Owned,
    cipher: P,
    key: Vec<u8>,
    encrypt: bool,
    padding: bool,
    block: usize,
    /// Input held back until a whole block (or, decrypting with padding, a following byte).
    held: usize,
    /// The last block, when the caller's buffer was too small for it.
    last: Option<Vec<u8>>,
}

impl Cryptor {
    fn new(operation: u32, algorithm: u32, options: u32, key: &[u8], iv: *const u8) -> Result<Cryptor, i32> {
        if operation != ENCRYPT && operation != DECRYPT {
            return Err(PARAM_ERROR);
        }
        let ecb = options & OPTION_ECB_MODE != 0;
        let mut key = key.to_vec();
        let (cipher, block) = unsafe {
            match (algorithm, key.len()) {
                (ALGORITHM_AES, 16) => (if ecb { ossl::EVP_aes_128_ecb() } else { ossl::EVP_aes_128_cbc() }, 16),
                (ALGORITHM_AES, 24) => (if ecb { ossl::EVP_aes_192_ecb() } else { ossl::EVP_aes_192_cbc() }, 16),
                (ALGORITHM_AES, 32) => (if ecb { ossl::EVP_aes_256_ecb() } else { ossl::EVP_aes_256_cbc() }, 16),
                // Triple DES with one key repeated is single DES, which OpenSSL 3 keeps apart.
                (ALGORITHM_DES, 8) => {
                    key = key.repeat(3);
                    (if ecb { ossl::EVP_des_ede3_ecb() } else { ossl::EVP_des_ede3_cbc() }, 8)
                }
                (ALGORITHM_3DES, 24) => (if ecb { ossl::EVP_des_ede3_ecb() } else { ossl::EVP_des_ede3_cbc() }, 8),
                (ALGORITHM_AES | ALGORITHM_DES | ALGORITHM_3DES, _) => return Err(KEY_SIZE_ERROR),
                _ => return Err(UNIMPLEMENTED),
            }
        };
        let context = Owned::new(unsafe { ossl::EVP_CIPHER_CTX_new() }, ossl::EVP_CIPHER_CTX_free).ok_or(MEMORY_FAILURE)?;
        let mut cryptor = Cryptor {
            context,
            cipher,
            key,
            encrypt: operation == ENCRYPT,
            padding: options & OPTION_PKCS7_PADDING != 0,
            block,
            held: 0,
            last: None,
        };
        cryptor.reset(iv)?;
        Ok(cryptor)
    }

    /// Starts again with `iv` (null means zeros).
    fn reset(&mut self, iv: *const u8) -> Result<(), i32> {
        let zero = [0u8; 16];
        let iv = if iv.is_null() { zero.as_ptr() } else { iv };
        let ctx = self.context.ptr;
        unsafe {
            if ossl::EVP_CipherInit_ex(ctx, self.cipher, std::ptr::null_mut(), self.key.as_ptr(), iv, self.encrypt as i32) != 1 {
                return Err(PARAM_ERROR);
            }
            ossl::EVP_CIPHER_CTX_set_padding(ctx, self.padding as i32);
        }
        self.held = 0;
        self.last = None;
        Ok(())
    }

    fn update_length(&self, input: usize) -> usize {
        let total = self.held + input;
        // A padded message's final block is only known to be final at the end.
        let usable = if !self.encrypt && self.padding { total.saturating_sub(1) } else { total };
        usable / self.block * self.block
    }

    fn output_length(&self, input: usize, last: bool) -> usize {
        if !last {
            self.update_length(input)
        } else if self.encrypt && self.padding {
            ((self.held + input) / self.block + 1) * self.block
        } else {
            self.held + input
        }
    }

    fn update(&mut self, input: &[u8]) -> Result<Vec<u8>, i32> {
        let expected = self.update_length(input.len());
        let length = i32::try_from(input.len()).map_err(|_| PARAM_ERROR)?;
        let mut out = vec![0; input.len() + 2 * self.block];
        let mut n = 0;
        if unsafe { ossl::EVP_CipherUpdate(self.context.ptr, out.as_mut_ptr(), &mut n, input.as_ptr(), length) } != 1 {
            return Err(DECODE_ERROR);
        }
        out.truncate(n as usize);
        self.held = self.held + input.len() - expected;
        Ok(out)
    }

    fn finish(&mut self) -> Result<Vec<u8>, i32> {
        if !self.padding && self.held != 0 {
            return Err(ALIGNMENT_ERROR);
        }
        if !self.encrypt && self.padding && self.held != self.block {
            return Err(ALIGNMENT_ERROR);
        }
        let mut out = vec![0; 2 * self.block];
        let mut n = 0;
        if unsafe { ossl::EVP_CipherFinal_ex(self.context.ptr, out.as_mut_ptr(), &mut n) } != 1 {
            unsafe { ossl::ERR_clear_error() };
            return Err(DECODE_ERROR);
        }
        out.truncate(n as usize);
        self.held = 0;
        Ok(out)
    }
}

/// Copies `data` out if it fits, reporting its length either way.
fn deliver(data: &[u8], out: *mut u8, available: usize, moved: *mut usize) -> i32 {
    if !moved.is_null() {
        unsafe { *moved = data.len() };
    }
    if data.len() > available || (out.is_null() && !data.is_empty()) {
        return BUFFER_TOO_SMALL;
    }
    if !data.is_empty() {
        unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), out, data.len()) };
    }
    SUCCESS
}

#[allow(clippy::too_many_arguments)]
pub extern "C" fn cc_cryptor_create(
    operation: u32,
    algorithm: u32,
    options: u32,
    key: *const u8,
    key_length: usize,
    iv: *const u8,
    out: *mut *mut c_void,
) -> i32 {
    if key.is_null() || out.is_null() {
        return PARAM_ERROR;
    }
    match Cryptor::new(operation, algorithm, options, bytes(key, key_length), iv) {
        Ok(cryptor) => {
            unsafe { *out = Box::into_raw(Box::new(cryptor)) as *mut c_void };
            SUCCESS
        }
        Err(e) => e,
    }
}

pub extern "C" fn cc_cryptor_update(
    reference: *mut c_void,
    input: *const u8,
    length: usize,
    out: *mut u8,
    available: usize,
    moved: *mut usize,
) -> i32 {
    let Some(cryptor) = (unsafe { (reference as *mut Cryptor).as_mut() }) else { return PARAM_ERROR };
    if !moved.is_null() {
        unsafe { *moved = 0 };
    }
    // Refused before any input is taken, so the call can be repeated with more room.
    let expected = cryptor.update_length(length);
    if expected > available {
        if !moved.is_null() {
            unsafe { *moved = expected };
        }
        return BUFFER_TOO_SMALL;
    }
    match cryptor.update(bytes(input, length)) {
        Ok(data) => deliver(&data, out, available, moved),
        Err(e) => e,
    }
}

pub extern "C" fn cc_cryptor_final(reference: *mut c_void, out: *mut u8, available: usize, moved: *mut usize) -> i32 {
    let Some(cryptor) = (unsafe { (reference as *mut Cryptor).as_mut() }) else { return PARAM_ERROR };
    if !moved.is_null() {
        unsafe { *moved = 0 };
    }
    let data = match cryptor.last.take().map_or_else(|| cryptor.finish(), Ok) {
        Ok(data) => data,
        Err(e) => return e,
    };
    let status = deliver(&data, out, available, moved);
    if status == BUFFER_TOO_SMALL {
        cryptor.last = Some(data);
    }
    status
}

pub extern "C" fn cc_cryptor_reset(reference: *mut c_void, iv: *const u8) -> i32 {
    let Some(cryptor) = (unsafe { (reference as *mut Cryptor).as_mut() }) else { return PARAM_ERROR };
    cryptor.reset(iv).err().unwrap_or(SUCCESS)
}

pub extern "C" fn cc_cryptor_get_output_length(reference: *const c_void, length: usize, last: bool) -> usize {
    unsafe { (reference as *const Cryptor).as_ref() }.map_or(0, |c| c.output_length(length, last))
}

pub extern "C" fn cc_cryptor_release(reference: *mut c_void) -> i32 {
    if !reference.is_null() {
        drop(unsafe { Box::from_raw(reference as *mut Cryptor) });
    }
    SUCCESS
}

#[allow(clippy::too_many_arguments)]
pub extern "C" fn cc_crypt(
    operation: u32,
    algorithm: u32,
    options: u32,
    key: *const u8,
    key_length: usize,
    iv: *const u8,
    input: *const u8,
    length: usize,
    out: *mut u8,
    available: usize,
    moved: *mut usize,
) -> i32 {
    if key.is_null() {
        return PARAM_ERROR;
    }
    let run = || -> Result<Vec<u8>, i32> {
        let mut cryptor = Cryptor::new(operation, algorithm, options, bytes(key, key_length), iv)?;
        let mut data = cryptor.update(bytes(input, length))?;
        data.extend(cryptor.finish()?);
        Ok(data)
    };
    match run() {
        Ok(data) => deliver(&data, out, available, moved),
        Err(e) => e,
    }
}

pub extern "C" fn cc_random_generate_bytes(out: *mut u8, length: usize) -> i32 {
    if length == 0 {
        return SUCCESS;
    }
    if out.is_null() {
        return PARAM_ERROR;
    }
    if ossl::random(unsafe { std::slice::from_raw_parts_mut(out, length) }) { SUCCESS } else { RNG_FAILURE }
}
