//! Emulation core: printer data -> dots (no GUI, no GPU).
pub mod tables;
pub mod model;
pub mod charsets;
pub mod glyphs;
pub mod engine;
pub mod escp;
pub mod imagewriter;
pub mod commodore;
pub mod okimate;
pub mod detect;
pub mod settings;
pub mod analyze;
pub mod pageset;
pub mod emulate;
pub mod samples;
#[cfg(test)]
pub mod parity_tests;
