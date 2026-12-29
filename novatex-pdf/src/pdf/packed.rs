// SPDX-License-Identifier: GPL-2.0-or-later
//! Compressed streams kept from render to render (NTPF 1.8): a live preview
//! writes the same pages again on every keystroke, and compressing them
//! takes longer than all the rest of a long document's render.

use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use miniz_oxide::deflate::core::{compress_to_output, create_comp_flags_from_zip_params, CompressorOxide, TDEFLFlush, TDEFLStatus};

/// The most bytes kept, data and compressed data together: those of
/// about 2000 pages of text.
const MOST: usize = 32 << 20;
/// What an entry takes besides its bytes, about.
const ENTRY: usize = 128;
/// The most bytes kept for the compressed samples of pictures. Their files
/// are the server's own; a picture goes with its file (`forget_pictures`).
const MOST_PICTURES: usize = 128 << 20;

#[derive(Debug, Default)]
pub(crate) struct PackedStreams {
    level: u8,
    /// Counts the renders.
    round: u64,
    /// The round that last dropped what it did not use.
    swept: u64,
    bytes: usize,
    streams: HashMap<Box<[u8]>, Kept>,
    pictures: HashMap<PictureKey, Picture>,
    picture_bytes: usize,
    /// The part of `picture_bytes` that this round used.
    round_bytes: usize,
    /// Counts the uses of pictures.
    uses: u64,
    /// The pictures in the order in which they make room: the oldest round
    /// first, and in a round the last used first. A render that goes
    /// through the pages again then misses few pictures, not all.
    order: BTreeSet<(u64, Reverse<u64>, PictureKey)>,
}

/// The address of the file's bytes, which `Picture` holds; whether 16-bit
/// samples and whether the alpha channel are kept.
pub(crate) type PictureKey = (usize, bool, bool);

pub(crate) fn picture_key(file: &Arc<[u8]>, hicolor: bool, alpha: bool) -> PictureKey {
    (file.as_ptr() as usize, hicolor, alpha)
}

/// A decoded picture's samples and alpha channel.
#[derive(Debug)]
struct Picture {
    file: Arc<[u8]>,
    parts: PictureParts,
    round: u64,
    used: u64,
}

/// None for a part that compressing does not make shorter, or that the
/// picture does not have.
pub(crate) type PictureParts = [Option<Arc<[u8]>>; 2];

impl Picture {
    fn cost(&self) -> usize {
        parts_cost(&self.parts)
    }
}

fn parts_cost(parts: &PictureParts) -> usize {
    ENTRY + parts.iter().flatten().map(|part| part.len()).sum::<usize>()
}

/// Compresses data that comes in pieces, up to a size.
pub(crate) struct Packer {
    compressor: CompressorOxide,
    /// None once it is longer than `most`.
    out: Option<Vec<u8>>,
    most: usize,
}

impl Packer {
    pub(crate) fn new(level: u8, most: usize) -> Self {
        let flags = create_comp_flags_from_zip_params(i32::from(level), 15, 0);
        Self { compressor: CompressorOxide::new(flags), out: Some(Vec::new()), most }
    }

    pub(crate) fn write(&mut self, data: &[u8]) {
        self.give(data, TDEFLFlush::None);
    }

    fn give(&mut self, data: &[u8], flush: TDEFLFlush) {
        let (Some(out), most) = (&mut self.out, self.most) else { return };
        let (status, _) = compress_to_output(&mut self.compressor, data, flush, |bytes| {
            let fits = bytes.len() <= most.saturating_sub(out.len());
            if fits {
                out.extend_from_slice(bytes);
            }
            fits
        });
        if !matches!(status, TDEFLStatus::Okay | TDEFLStatus::Done) {
            self.out = None;
        }
    }

    pub(crate) fn finish(mut self) -> Option<Arc<[u8]>> {
        self.give(&[], TDEFLFlush::Finish);
        self.out.map(Arc::from)
    }
}

#[derive(Debug)]
struct Kept {
    /// None: compressing does not make it shorter.
    packed: Option<Arc<[u8]>>,
    round: u64,
}

fn cost(data: &[u8], packed: Option<&Arc<[u8]>>) -> usize {
    ENTRY + data.len() + packed.map_or(0, |packed| packed.len())
}

impl PackedStreams {
    /// A render at `level` begins.
    pub(crate) fn start(&mut self, level: u8) {
        if self.level != level {
            *self = Self { level, round: self.round, ..Self::default() };
        }
        self.round += 1;
        self.round_bytes = 0;
    }

    /// Pictures whose files nobody else holds any more go.
    pub(crate) fn forget_pictures(&mut self) {
        let mut own: HashMap<usize, usize> = HashMap::new();
        for (file, ..) in self.pictures.keys() {
            *own.entry(*file).or_default() += 1;
        }
        let gone: Vec<PictureKey> = (self.pictures.iter())
            .filter(|((file, ..), picture)| Arc::strong_count(&picture.file) <= own[file])
            .map(|(key, _)| *key)
            .collect();
        for key in gone {
            self.take_picture(key);
        }
    }

    fn take_picture(&mut self, key: PictureKey) -> Option<Picture> {
        let picture = self.pictures.remove(&key)?;
        self.order.remove(&(picture.round, Reverse(picture.used), key));
        self.picture_bytes -= picture.cost();
        if picture.round == self.round {
            self.round_bytes -= picture.cost();
        }
        Some(picture)
    }

    /// Puts in a picture that is not there, as used now.
    fn put_picture(&mut self, key: PictureKey, file: Arc<[u8]>, parts: PictureParts) {
        self.uses += 1;
        let picture = Picture { file, parts, round: self.round, used: self.uses };
        self.order.insert((picture.round, Reverse(picture.used), key));
        self.picture_bytes += picture.cost();
        self.round_bytes += picture.cost();
        self.pictures.insert(key, picture);
    }

    /// What an earlier render made of a picture.
    pub(crate) fn picture(&mut self, file: &Arc<[u8]>, hicolor: bool, alpha: bool) -> Option<PictureParts> {
        let key = picture_key(file, hicolor, alpha);
        let Picture { file, parts, .. } = self.take_picture(key)?;
        self.put_picture(key, file, parts.clone());
        Some(parts)
    }

    /// Keeps a picture if there is room beside those of this round. Others
    /// go for it, no more than it needs.
    pub(crate) fn keep_picture(&mut self, file: &Arc<[u8]>, hicolor: bool, alpha: bool, parts: PictureParts) {
        let key = picture_key(file, hicolor, alpha);
        self.take_picture(key);
        let cost = parts_cost(&parts);
        if self.round_bytes.saturating_add(cost) > MOST_PICTURES {
            return;
        }
        while self.picture_bytes + cost > MOST_PICTURES {
            let Some(&(.., oldest)) = self.order.first() else { break };
            self.take_picture(oldest);
        }
        self.put_picture(key, file.clone(), parts);
    }

    /// What `pack` made of `data` in this render or an earlier one.
    pub(crate) fn of(&mut self, data: &[u8], pack: impl FnOnce(&[u8]) -> Option<Vec<u8>>) -> Option<Arc<[u8]>> {
        if let Some(kept) = self.streams.get_mut(data) {
            kept.round = self.round;
            return kept.packed.clone();
        }
        let packed: Option<Arc<[u8]>> = pack(data).map(Arc::from);
        let cost = cost(data, packed.as_ref());
        if self.bytes + cost > MOST && self.swept != self.round {
            self.swept = self.round;
            let round = self.round;
            self.streams.retain(|_, kept| kept.round == round);
            self.bytes = self.streams.iter().map(|(data, kept)| self::cost(data, kept.packed.as_ref())).sum();
        }
        if self.bytes + cost <= MOST {
            self.bytes += cost;
            self.streams.insert(data.into(), Kept { packed: packed.clone(), round: self.round });
        }
        packed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_what_was_packed_up_to_a_limit() {
        let mut streams = PackedStreams::default();
        streams.start(9);
        let half = |data: &[u8]| Some(data[..data.len() / 2].to_vec());
        assert_eq!(streams.of(b"abcd", half).as_deref(), Some(&b"ab"[..]));
        assert_eq!(streams.of(b"none", |_| None), None);
        streams.start(9);
        assert_eq!(streams.of(b"abcd", |_| panic!("kept")).as_deref(), Some(&b"ab"[..]));
        assert_eq!(streams.of(b"none", |_| panic!("kept")), None);
        // Another level makes others.
        streams.start(1);
        assert_eq!(streams.of(b"abcd", |_| None), None);
        // Never more than MOST; what this render does not use goes first.
        let large = |byte: u8| vec![byte; MOST / 4];
        for round in 0..4 {
            streams.start(1);
            for byte in 0..6 {
                assert!(streams.of(&large(10 * round + byte), half).is_some());
                assert!(streams.bytes <= MOST);
            }
            assert_eq!(streams.bytes, streams.streams.iter().map(|(data, kept)| cost(data, kept.packed.as_ref())).sum::<usize>());
            assert!(streams.streams.contains_key(&large(10 * round)[..]));
        }
        assert!(streams.of(&vec![1; MOST], half).is_some());
        assert!(streams.bytes <= MOST);
    }

    #[test]
    fn keeps_pictures_while_their_files_are_held() {
        let mut streams = PackedStreams::default();
        let part = |size: usize| [Some(Arc::from(vec![0u8; size])), None];
        let files: Vec<Arc<[u8]>> = (0..4u8).map(|byte| Arc::from([byte])).collect();
        streams.start(9);
        streams.keep_picture(&files[0], false, true, part(MOST_PICTURES / 2));
        assert!(streams.picture(&files[0], true, true).is_none() && streams.picture(&files[1], false, true).is_none());
        streams.start(9);
        assert!(streams.picture(&files[0], false, true).is_some());
        // No room while both are of this render; the unused one goes later.
        streams.keep_picture(&files[1], false, true, part(MOST_PICTURES / 2));
        assert!(streams.picture(&files[0], false, true).is_some() && streams.picture(&files[1], false, true).is_none());
        streams.start(9);
        streams.keep_picture(&files[1], false, true, part(MOST_PICTURES / 2));
        streams.keep_picture(&files[2], false, true, part(100));
        streams.keep_picture(&files[3], false, true, part(MOST_PICTURES));
        assert_eq!(files.iter().map(|file| streams.picture(file, false, true).is_some()).collect::<Vec<_>>(), [false, true, true, false]);
        let mut files = files;
        files.remove(1);
        streams.forget_pictures();
        assert_eq!(streams.pictures.len(), 1);
        let bytes = |streams: &PackedStreams| streams.pictures.values().map(Picture::cost).sum::<usize>();
        assert_eq!(streams.picture_bytes, bytes(&streams));
        // One file kept in several ways goes like any other, and what is
        // kept again is counted once.
        for (hicolor, alpha) in [(false, false), (true, true), (true, true)] {
            streams.keep_picture(&files[1], hicolor, alpha, part(100));
        }
        assert_eq!((streams.pictures.len(), streams.picture_bytes), (3, bytes(&streams)));
        streams.forget_pictures();
        assert_eq!(streams.pictures.len(), 3);
        files.clear();
        streams.forget_pictures();
        assert_eq!((streams.pictures.len(), streams.picture_bytes), (0, 0));
        // The file is the server's own and does not count.
        let file: Arc<[u8]> = Arc::from(vec![0; MOST_PICTURES]);
        streams.keep_picture(&file, false, true, [None, None]);
        assert_eq!((streams.pictures.len(), streams.picture_bytes, streams.order.len()), (1, ENTRY, 1));
        streams.start(1);
        assert!(streams.pictures.is_empty() && streams.order.is_empty());
    }

    /// All pages, one page, all pages again: only what never had room is
    /// compressed again.
    #[test]
    fn a_preview_drops_no_pictures() {
        let files: Vec<Arc<[u8]>> = (0..70u8).map(|byte| Arc::from([byte])).collect();
        // As the compressed samples of a screenshot of 2880 by 1800 pixels.
        let samples: Arc<[u8]> = Arc::from(vec![0u8; 1_960_000]);
        let fit = MOST_PICTURES / (samples.len() + ENTRY);
        let render = |streams: &mut PackedStreams, files: &[Arc<[u8]>]| {
            streams.start(6);
            let mut missed = 0;
            for file in files {
                if streams.picture(file, false, true).is_none() {
                    missed += 1;
                    streams.keep_picture(file, false, true, [Some(samples.clone()), None]);
                }
            }
            let cost = |round| streams.pictures.values().filter(|picture| picture.round >= round).map(Picture::cost).sum::<usize>();
            assert_eq!((streams.picture_bytes, streams.round_bytes), (cost(0), cost(streams.round)));
            assert!(streams.picture_bytes <= MOST_PICTURES && streams.order.len() == streams.pictures.len());
            missed
        };
        let mut streams = PackedStreams::default();
        assert_eq!([&files[..60], &files[30..31], &files[..60]].map(|files| render(&mut streams, files)), [60, 0, 0]);
        // Too many: those over stay over, and one shown alone takes the place of one.
        let over = files.len() - fit;
        let mut streams = PackedStreams::default();
        assert_eq!([&files[..], &files[..], &files[69..], &files[..]].map(|files| render(&mut streams, files)), [70, over, 1, over + 1]);
        // A new picture on the first page takes the place of one.
        let mut streams = PackedStreams::default();
        assert_eq!([&files[1..=fit], &files[..=fit]].map(|files| render(&mut streams, files)), [fit, 2]);
    }

    #[test]
    fn a_packer_stops_at_its_size() {
        let data: Vec<u8> = (0..200_000u32).map(|index| (index.wrapping_mul(index) >> 7) as u8).collect();
        let run = |most| {
            let mut packer = Packer::new(9, most);
            data.chunks(777).for_each(|part| packer.write(part));
            packer.finish()
        };
        let packed = run(usize::MAX).unwrap();
        assert!(super::super::inflate::inflate_zlib(&packed, false, 1 << 20).unwrap() == data);
        assert_eq!(run(packed.len()), Some(packed.clone()));
        assert_eq!(run(packed.len() - 1), None);
        assert_eq!(run(0), None);
    }
}
