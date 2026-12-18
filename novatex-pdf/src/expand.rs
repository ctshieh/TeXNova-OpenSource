// SPDX-License-Identifier: GPL-2.0-or-later
//! Document state from the job description (see `pdf`).

pub(crate) mod pdf;

use self::pdf::{ColorStackInit, PdfObject};

#[derive(Clone, Debug, Default)]
pub(crate) struct PdfSettings {
    /// \pdfglyphtounicode pairs, by glyph name.
    pub(crate) glyph_unicode: std::collections::BTreeMap<Vec<u8>, Vec<u8>>,
    /// Every color stack, stack 0 first.
    pub(crate) stacks: Vec<ColorStackInit>,
    /// The object table; object n is objects[n - 1].
    pub(crate) objects: Vec<PdfObject>,
    pub(crate) first_outline: i32,
    pub(crate) catalog: Vec<u8>,
    pub(crate) open_action: Option<i32>,
    pub(crate) info: Vec<u8>,
    pub(crate) names: Vec<u8>,
    pub(crate) trailer: Vec<u8>,
    pub(crate) clock: crate::clock::JobClock,
}

impl PdfSettings {
    pub(crate) fn color_stacks(&self) -> Vec<ColorStackInit> {
        if self.stacks.is_empty() {
            return vec![pdf::default_color_stack()];
        }
        self.stacks.clone()
    }

    pub(crate) fn object(&self, number: i32) -> Option<&PdfObject> {
        usize::try_from(number).ok().and_then(|n| n.checked_sub(1)).and_then(|n| self.objects.get(n))
    }
}
