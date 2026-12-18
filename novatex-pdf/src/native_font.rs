// SPDX-License-Identifier: GPL-2.0-or-later
//! An OpenType font as XDV's define_native_font describes it.

use std::sync::Arc;

#[derive(Clone, Debug, Default)]
pub(crate) struct NativeFont {
    pub file_name: Vec<u8>,
    pub face_index: u32,
    pub point_size: f32,
    pub extend: f32,
    pub slant: f32,
    pub embolden: f32,
    pub rgb: u32,
    pub vertical: bool,
    pub colored: bool,
    pub program: SharedProgram,
}

/// The font program's bytes.
#[derive(Clone, Debug, Default)]
pub(crate) struct SharedProgram(pub(crate) Arc<[u8]>);

impl SharedProgram {
    pub(crate) fn loaded(&self) -> Arc<[u8]> {
        self.0.clone()
    }
}

/// NATIVE's f32 back to the XDV's 16.16 value it was made from (the
/// engine sends that value / 65536): the nearest integer, exact for any
/// |value| < 2⁸. Adding 0.5 and truncating, as XeTeX does from the
/// option's decimal, would move a negative value up by one (−16383 → −16382).
pub(crate) fn d2fix(value: f64) -> i32 {
    (value * 65536.0).round() as i32
}

#[cfg(test)]
mod tests {
    /// The values `xetex -no-pdf` (TeX Live 2026) wrote for slant, extend
    /// and embolden −0.25, 0.25, −0.5, 0.7, −0.1, −0.3, −2 (a tenth:
    /// −0.2), −1.2, 1.5 (0.15), 0.1: each comes back bit for bit.
    #[test]
    fn xdv_values_come_back() {
        for xdv in [-16383, 16384, -32767, 45875, -6553, -19660, -13106, -78642, -32767, 9830, 6554, 0, 655_360] {
            let sent = xdv as f32 / 65536.0;
            assert_eq!(super::d2fix(f64::from(sent)), xdv, "{xdv}");
        }
    }
}
