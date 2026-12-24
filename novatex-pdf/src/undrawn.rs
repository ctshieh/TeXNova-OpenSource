//! NTPF 1.7, part 8: the characters a RENDER was asked for and could not
//! draw. They are found deep in the writers, which give only the PDF back, so
//! they are kept for the thread until the reply is made.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};

/// At most this many are named in a reply.
pub(crate) const MOST: usize = 256;

/// The most bytes of a file's name in a reply.
const MOST_NAME: usize = 1024;

/// The most bytes that the characters take in a reply.
pub(crate) const MOST_BYTES: u64 = 4 + MOST as u64 * (1 + 4 + MOST_NAME as u64 + 4 + 4 + 1) + 1;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum FontRef {
    /// A FONT's id.
    Tfm(u32),
    /// A native font's file and face.
    Native(String, u32),
}

/// Why nothing is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Reason {
    /// The encoding has no name for the character, or .notdef.
    NoName = 1,
    /// The font's program or bitmaps have no such glyph.
    NoGlyph = 2,
    /// The virtual font has no packet for it.
    NoPacket = 3,
}

/// The first `MOST` by font, code and reason, and whether there were more.
#[derive(Debug, Default)]
pub(crate) struct Undrawn {
    pub list: BTreeSet<(FontRef, u16, Reason)>,
    pub more: bool,
}

thread_local! {
    static UNDRAWN: RefCell<Undrawn> = RefCell::default();
    static IDS: RefCell<HashMap<usize, u32>> = RefCell::default();
}

/// Forgets what an earlier job left. `ids` are the job's FONTs by their
/// addresses (pdf::font_address), which the writers know them by.
pub(crate) fn start(ids: HashMap<usize, u32>) {
    UNDRAWN.take();
    IDS.set(ids);
}

/// A native font. Its file's name is cut where it is too long for a reply.
pub(crate) fn native(file: &str, face: u32) -> FontRef {
    let mut end = file.len().min(MOST_NAME);
    while !file.is_char_boundary(end) {
        end -= 1;
    }
    FontRef::Native(file[..end].to_owned(), face)
}

/// The font at an address; id 0 outside of a job (`xdv_cli`).
pub(crate) fn tfm(address: usize) -> FontRef {
    FontRef::Tfm(IDS.with_borrow(|ids| ids.get(&address).copied().unwrap_or(0)))
}

pub(crate) fn note(font: &FontRef, code: u16, reason: Reason) {
    UNDRAWN.with_borrow_mut(|undrawn| {
        let entry = (font.clone(), code, reason);
        if undrawn.list.len() >= MOST && undrawn.list.last().is_some_and(|last| *last < entry) {
            undrawn.more = true;
            return;
        }
        undrawn.list.insert(entry);
        if undrawn.list.len() > MOST {
            undrawn.list.pop_last();
            undrawn.more = true;
        }
    });
}

/// What was noted since `start`.
pub(crate) fn take() -> Undrawn {
    UNDRAWN.take()
}
