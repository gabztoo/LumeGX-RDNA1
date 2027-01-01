//! GFX10 (console, RDNA2) to gfx1201 (RDNA4) machine code: decode (larp-shader), lower, encode. No compiler runs.
//!
//! [`translate`] takes a console program and the [`Frame`] it will run in (the register environment of a carrier
//! pipeline the driver compiled) and returns gfx1201 code with the stage's prologue and epilogue around the body.

pub mod enc;
pub mod frame;
mod hazard;
mod low;
mod lower;
pub mod navi10;
mod ops12;
mod tsharp;
pub mod typed;
mod wait;

pub use frame::{Frame, FrameTemplate, PsInputs, Stage, SystemRegs, Translated, Uses};
pub use lower::supported;
pub use ops12::FORMAT_10_TO_12;

use larp_shader::native::NativeProgram;

/// The sources of this crate that decide what code comes out: who keeps some from run to run has them in its key.
pub const SOURCES: [&[u8]; 14] = [
    include_bytes!("lib.rs"), include_bytes!("enc.rs"), include_bytes!("frame.rs"), include_bytes!("hazard.rs"), include_bytes!("low.rs"), include_bytes!("lower.rs"),
    include_bytes!("navi10.rs"), include_bytes!("navi10/walks.rs"), include_bytes!("ops12.rs"), include_bytes!("tsharp.rs"), include_bytes!("typed.rs"), include_bytes!("wait.rs"),
    include_bytes!("node.bin"), include_bytes!("node_joined.bin"),
];

#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum XlateError {
    #[error("decode: {0}")]
    Decode(String),
    #[error("unsupported instruction {name} at {offset:#x}")]
    Unsupported { name: String, offset: usize },
    #[error("unsupported: {0}")]
    Feature(String),
    #[error("encode: {0}")]
    Encode(#[from] enc::EncError),
    #[error("registers: {0}")]
    Registers(String),
}

impl XlateError {
    /// The mnemonic (or feature) a census groups failures by.
    pub fn key(&self) -> String {
        match self {
            XlateError::Unsupported { name, .. } => name.clone(),
            XlateError::Feature(f) => format!("<{f}>"),
            XlateError::Decode(_) => "<decode>".into(),
            XlateError::Encode(e) => format!("<encode: {e}>"),
            XlateError::Registers(_) => "<registers>".into(),
        }
    }
}

/// Translates a console program into gfx1201 code for `frame`.
pub fn translate(program: &NativeProgram, frame: &Frame) -> Result<Translated, XlateError> {
    lower::translate(program, &program.code, frame, false)
}

/// As [`translate`], for a vertex program drawn as a console rectangle list (topology 17): the card draws a triangle
/// list of 6 vertices per rectangle (vertex count 2 x the console's, same first vertex), and the code completes each
/// rectangle's fourth corner as the console does.
pub fn translate_rect_list(program: &NativeProgram, frame: &Frame) -> Result<Translated, XlateError> {
    lower::translate(program, &program.code, frame, true)
}

/// As [`translate`], over code other than the program's stored code (e.g. `NativeProgram::patched_code`).
pub fn translate_code(program: &NativeProgram, code: &[u8], frame: &Frame) -> Result<Translated, XlateError> {
    lower::translate(program, code, frame, false)
}
