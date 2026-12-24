// SPDX-License-Identifier: GPL-2.0-or-later
//! NTPF 1.7, part 8: the characters a RENDER was asked for and could not
//! draw. Deep in the writers it is found what the fonts lack; the pages are
//! then read again for where it is asked for, so nothing is done for a job
//! whose fonts lack nothing. Kept for the thread, for the writers give only
//! the PDF back.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::font::Font;
use crate::layout::Mark;

/// At most this many are named in a reply.
pub(crate) const MOST: usize = 256;

/// The most bytes of a file's name in a reply.
const MOST_NAME: usize = 1024;

/// The most bytes that the characters take in a reply.
pub(crate) const MOST_BYTES: u64 = 4 + 4 + MOST as u64 * (1 + 4 + MOST_NAME as u64 + 4 + 4 + 1);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum FontRef {
    /// A FONT's id.
    Tfm(u32),
    /// A native font's file and face.
    Native(String, u32),
}

/// Why nothing is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Reason {
    /// The encoding has no name for the character, or .notdef.
    NoName = 1,
    /// The font's program or bitmaps have no such glyph.
    NoGlyph = 2,
    /// The virtual font has no packet for it.
    NoPacket = 3,
    /// A virtual font asks a font for it whose TFM does not have it.
    NoMetrics = 4,
}

#[derive(Debug)]
pub(crate) struct Entry {
    pub font: FontRef,
    pub code: u32,
    pub reason: Reason,
}

#[derive(Default)]
struct State {
    /// The job's FONTs by their addresses (pdf::font_address), which the
    /// writers know them by.
    ids: HashMap<usize, u32>,
    /// What the fonts lack of the characters shown, by address.
    tfm: HashMap<usize, HashMap<u8, Reason>>,
    /// The same of native fonts, by file and face.
    native: HashMap<(String, u32), HashSet<u16>>,
    /// A page has a Mark::Missing.
    missing: bool,
    /// The first `MOST`, and how many there are.
    list: Vec<Entry>,
    total: u32,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
}

/// Forgets what an earlier job left.
pub(crate) fn start(ids: HashMap<usize, u32>) {
    STATE.set(State { ids, ..State::default() });
}

/// The font at `address` does not draw `code`, when it is asked for.
pub(crate) fn lacks(address: usize, code: u8, reason: Reason) {
    STATE.with_borrow_mut(|state| state.tfm.entry(address).or_default().insert(code, reason));
}

pub(crate) fn native_lacks(file: &str, face: u32, glyphs: impl Iterator<Item = u16>) {
    STATE.with_borrow_mut(|state| state.native.entry((file.to_owned(), face)).or_default().extend(glyphs));
}

/// Made with a Mark::Missing.
pub(crate) fn missing() {
    STATE.with_borrow_mut(|state| state.missing = true);
}

/// Lists what the pages written ask for and the fonts lack, in the order of
/// the pages and their marks; then the same of the forms written that no
/// page shows. `own_forms` are the marks of the forms that do not come with
/// the marks that show them. All virtual fonts are expanded.
pub(crate) fn find<'m, 'a: 'm>(pages: impl Iterator<Item = &'m [Mark<'a>]>, own_forms: &HashMap<i32, &'m [Mark<'a>]>, unshown: impl Iterator<Item = &'m Mark<'a>>) {
    STATE.with_borrow_mut(|state| {
        if state.tfm.is_empty() && state.native.is_empty() && !state.missing {
            return;
        }
        let mut finder = Finder { state, own_forms, forms: HashSet::new(), fonts: HashMap::new(), natives: HashMap::new(), found: HashSet::new() };
        pages.for_each(|marks| finder.marks(marks));
        unshown.for_each(|mark| finder.mark(mark));
    });
}

struct Finder<'s, 'm, 'a> {
    state: &'s mut State,
    own_forms: &'s HashMap<i32, &'m [Mark<'a>]>,
    /// A form is read where it is shown first.
    forms: HashSet<*const Mark<'a>>,
    /// The fonts named, each with a number of its own.
    fonts: HashMap<FontRef, usize>,
    /// The native fonts asked for: what each lacks.
    natives: HashMap<*const crate::native_font::NativeFont, Option<(FontRef, HashSet<u16>)>>,
    found: HashSet<(usize, u32, Reason)>,
}

impl<'a> Finder<'_, '_, 'a> {
    fn marks(&mut self, marks: &[Mark<'a>]) {
        marks.iter().for_each(|mark| self.mark(mark));
    }

    fn mark(&mut self, mark: &Mark<'a>) {
        match mark {
            Mark::Glyph { glyph, .. } if !self.state.tfm.is_empty() => {
                let address = crate::pdf::font_address(glyph.font);
                if let Some(&reason) = self.state.tfm.get(&address).and_then(|codes| codes.get(&glyph.code)) {
                    self.add_tfm(glyph.font, glyph.code.into(), reason);
                }
            }
            Mark::Missing(missing) => self.add_tfm(missing.font, missing.code, missing.reason),
            Mark::NativeGlyphs { word, .. } if !self.state.native.is_empty() => {
                let state = &mut *self.state;
                let lacks = self.natives.entry(Arc::as_ptr(&word.engine)).or_insert_with(|| {
                    let key = (String::from_utf8_lossy(&word.engine.file_name).into_owned(), word.engine.face_index);
                    let lacks = state.native.get(&key)?.clone();
                    Some((native(&key.0, key.1), lacks))
                });
                let Some((font, lacks)) = lacks else { return };
                let missing: Vec<u16> = word.glyphs.iter().map(|glyph| glyph.id).filter(|id| lacks.contains(id)).collect();
                let font = font.clone();
                for id in missing {
                    self.add(&font, id.into(), Reason::NoGlyph);
                }
            }
            Mark::Form { object, marks, .. } => {
                let marks = self.own_forms.get(object).copied().unwrap_or(marks);
                if !marks.is_empty() && self.forms.insert(marks.as_ptr()) {
                    self.marks(marks);
                }
            }
            _ => {}
        }
    }

    fn add_tfm(&mut self, font: &Font, code: u32, reason: Reason) {
        // Not known: no job's (`write_document`'s own callers).
        let id = self.state.ids.get(&crate::pdf::font_address(font)).copied().unwrap_or(0);
        self.add(&FontRef::Tfm(id), code, reason);
    }

    fn add(&mut self, font: &FontRef, code: u32, reason: Reason) {
        let number = match self.fonts.get(font) {
            Some(&number) => number,
            None => {
                self.fonts.insert(font.clone(), self.fonts.len());
                self.fonts.len() - 1
            }
        };
        if self.found.insert((number, code, reason)) {
            self.state.total = self.state.total.saturating_add(1);
            if self.state.list.len() < MOST {
                self.state.list.push(Entry { font: font.clone(), code, reason });
            }
        }
    }
}

/// A native font as it is named: a name too long for a reply is cut.
fn native(file: &str, face: u32) -> FontRef {
    let mut end = file.len().min(MOST_NAME);
    while !file.is_char_boundary(end) {
        end -= 1;
    }
    FontRef::Native(file[..end].to_owned(), face)
}

/// The first of what `find` found, and how many there are.
pub(crate) fn take() -> (Vec<Entry>, u32) {
    let state = STATE.take();
    (state.list, state.total)
}
