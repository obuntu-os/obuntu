//! `OSStatus` results of Security, and what they say.

pub const SUCCESS: i32 = 0;
pub const UNIMPLEMENTED: i32 = -4;
pub const IO: i32 = -36;
pub const PARAM: i32 = -50;
pub const ALLOCATE: i32 = -108;
pub const USER_CANCELED: i32 = -128;
pub const NOT_AVAILABLE: i32 = -25291;
pub const AUTH_FAILED: i32 = -25293;
pub const NO_SUCH_KEYCHAIN: i32 = -25294;
pub const DUPLICATE_ITEM: i32 = -25299;
pub const ITEM_NOT_FOUND: i32 = -25300;
pub const NO_TRUST_SETTINGS: i32 = -25263;
pub const INTERACTION_NOT_ALLOWED: i32 = -25308;
pub const DECODE: i32 = -26275;
pub const HOSTNAME_MISMATCH: i32 = -67602;
pub const CERTIFICATE_EXPIRED: i32 = -67818;
pub const CERTIFICATE_NOT_VALID_YET: i32 = -67819;
pub const NOT_TRUSTED: i32 = -67843;
pub const VERIFY_FAILED: i32 = -67808;
pub const CS_UNIMPLEMENTED: i32 = -67072;
pub const CS_UNSIGNED: i32 = -67062;
pub const CS_SIGNATURE_FAILED: i32 = -67061;
pub const CS_NOT_A_HOST: i32 = -67058;
pub const CS_BAD_RESOURCE: i32 = -67054;
pub const CS_REQ_INVALID: i32 = -67053;
pub const CS_REQ_UNSUPPORTED: i32 = -67052;
pub const CS_REQ_FAILED: i32 = -67050;
pub const CS_BAD_OBJECT: i32 = -67049;
pub const CS_STATIC_CODE_NOT_FOUND: i32 = -67068;
pub const CS_NO_SUCH_CODE: i32 = -67063;

pub fn message(status: i32) -> String {
    let text = match status {
        SUCCESS => "No error.",
        UNIMPLEMENTED => "Function or operation not implemented.",
        IO => "I/O error.",
        PARAM => "One or more parameters passed to a function were not valid.",
        ALLOCATE => "Failed to allocate memory.",
        USER_CANCELED => "User canceled the operation.",
        NOT_AVAILABLE => "No keychain is available. You may need to restart your computer.",
        AUTH_FAILED => "The user name or passphrase you entered is not correct.",
        NO_SUCH_KEYCHAIN => "The specified keychain could not be found.",
        DUPLICATE_ITEM => "The specified item already exists in the keychain.",
        ITEM_NOT_FOUND => "The specified item could not be found in the keychain.",
        NO_TRUST_SETTINGS => "No Trust Settings were found.",
        INTERACTION_NOT_ALLOWED => "User interaction is not allowed.",
        DECODE => "Unable to decode the provided data.",
        HOSTNAME_MISMATCH => "The host name does not match the certificate.",
        CERTIFICATE_EXPIRED => "The certificate has expired.",
        CERTIFICATE_NOT_VALID_YET => "The certificate is not yet valid.",
        NOT_TRUSTED => "The certificate was not trusted.",
        VERIFY_FAILED => "A cryptographic verification failure has occurred.",
        CS_UNIMPLEMENTED => "The requested code signing operation is not supported.",
        CS_UNSIGNED => "Code object is not signed at all.",
        CS_SIGNATURE_FAILED => "Invalid signature (code or signature have been modified).",
        CS_BAD_RESOURCE => "A sealed resource is missing or invalid.",
        CS_REQ_INVALID => "Invalid requirement.",
        CS_REQ_UNSUPPORTED => "Unsupported requirement.",
        CS_REQ_FAILED => "Code failed to satisfy specified code requirement(s).",
        CS_BAD_OBJECT => "Invalid code object.",
        CS_STATIC_CODE_NOT_FOUND => "Cannot find code object on disk.",
        CS_NO_SUCH_CODE => "Host has no guest with the requested attributes.",
        other => return format!("OSStatus {other}"),
    };
    text.to_owned()
}
