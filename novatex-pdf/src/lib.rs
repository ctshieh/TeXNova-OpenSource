// SPDX-License-Identifier: GPL-2.0-or-later
//! NovaTeX's PDF backend: a separate program that turns page descriptions
//! (NTPF, see `wire`) into PDF. It does not link the typesetting engine;
//! the engine starts it and talks to it over a pipe.
#![forbid(unsafe_code)]

mod clock;
mod expand;
mod font;
mod layout;
mod native_font;
mod scaled;
mod undrawn;

#[allow(dead_code, unused_imports)]
pub mod pdf;
pub mod server;
pub mod vf;
pub mod wire;
pub mod xdv_cli;

#[cfg(test)]
mod ntpf_tests;
#[cfg(test)]
mod ntpf16_tests;
#[cfg(test)]
mod ntpf17_tests;
#[cfg(test)]
mod ntpf18_tests;
#[cfg(test)]
mod image_tests;
#[cfg(test)]
mod type1_tests;
