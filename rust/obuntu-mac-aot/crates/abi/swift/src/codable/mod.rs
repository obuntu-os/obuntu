//! Swift's `Codable`: the coding protocols and containers, `DecodingError` and
//! `EncodingError`, and Foundation's JSON and property list coders.

mod coder;
mod dates;
mod decode;
mod encode;
pub mod enums;
mod errors;
mod path;
pub mod protocols;
pub mod user_info;
mod value;

#[cfg(test)]
mod tests;

pub fn register_symbols(syms: &mut std::collections::HashMap<&'static str, usize>) {
    protocols::register_symbols(syms);
    crate::foundation_overlay::foundation_types();
    decode::define_conformances();
    encode::define_conformances();
    errors::register_symbols(syms);
    decode::register_symbols(syms);
    encode::register_symbols(syms);
    coder::register_symbols(syms);
}
