//! The YAML scanner and parser of libyaml, in safe Rust.
//!
//! Vendored from `libyaml-safer` 0.3.0 (<https://github.com/simonask/libyaml-safer>), a port
//! of `unsafe-libyaml`, itself a translation of libyaml 0.2.5. Only the parse side is kept:
//! the reader is reduced to a check of an in-memory UTF-8 string (`serde_yaml` sets libyaml up
//! for UTF-8 input, so there is no encoding detection and a BOM is not stripped by the reader),
//! events carry only what the frontmatter loader reads, and the emitter and document APIs are
//! gone. End-of-input handling follows libyaml's NUL sentinel instead of panicking.
//!
//! Copyright (c) 2006-2016 Kirill Simonov, (c) 2017-2020 Ingy döt Net (libyaml); David Tolnay
//! (`unsafe-libyaml`); Simon Ask Ulsnes (`libyaml-safer`). Licensed under the MIT license; see
//! `LICENSE-MIT` next to this file.

#[macro_use]
mod macros;

mod error;
mod event;
mod parser;
mod scanner;
mod token;

pub use error::{Error, Mark, Result};
pub use event::Event;
pub use parser::Parser;

/// How a scalar was written.
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum ScalarStyle {
    /// Plain (unquoted).
    Plain,
    /// `'single-quoted'`.
    SingleQuoted,
    /// `"double-quoted"`.
    DoubleQuoted,
    /// `|` literal block.
    Literal,
    /// `>` folded block.
    Folded,
}
