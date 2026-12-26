//! Compressed streams kept from render to render (NTPF 1.8): a live preview
//! writes the same pages again on every keystroke, and compressing them
//! takes longer than all the rest of a long document's render.

use std::collections::HashMap;
use std::sync::Arc;

use miniz_oxide::deflate::core::{compress_to_output, create_comp_flags_from_zip_params, CompressorOxide, TDEFLFlush, TDEFLStatus};

/// The most bytes kept, data and compressed data together: those of
/// about 2000 pages of text.
const MOST: usize = 32 << 20;
/// What an entry takes besides its bytes, about.
const ENTRY: usize = 128;
/// The most bytes kept for pictures, their files and compressed samples.
/// The files are the server's own as long as it holds them.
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
    /// `swept` for the pictures.
    pictures_swept: u64,
}

/// The address of the file's bytes, which `Picture` holds; whether 16-bit
/// samples and whether the alpha channel are kept.
type PictureKey = (usize, bool, bool);

/// A decoded picture's samples and alpha channel.
#[derive(Debug)]
struct Picture {
    file: Arc<[u8]>,
    parts: PictureParts,
    round: u64,
}

/// None for a part that compressing does not make shorter, or that the
/// picture does not have.
pub(crate) type PictureParts = [Option<Arc<[u8]>>; 2];

impl Picture {
    fn cost(&self) -> usize {
        ENTRY + self.file.len() + self.parts.iter().flatten().map(|part| part.len()).sum::<usize>()
    }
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
    }

    /// Pictures whose files nobody else holds any more go.
    pub(crate) fn forget_pictures(&mut self) {
        let mut own: HashMap<usize, usize> = HashMap::new();
        for (file, ..) in self.pictures.keys() {
            *own.entry(*file).or_default() += 1;
        }
        self.retain_pictures(|(file, ..), picture| Arc::strong_count(&picture.file) > own[file]);
    }

    fn retain_pictures(&mut self, keep: impl Fn(&PictureKey, &Picture) -> bool) {
        let bytes = &mut self.picture_bytes;
        self.pictures.retain(|key, picture| {
            let keep = keep(key, picture);
            if !keep {
                *bytes -= picture.cost();
            }
            keep
        });
    }

    /// What an earlier render made of a picture.
    pub(crate) fn picture(&mut self, file: &Arc<[u8]>, hicolor: bool, alpha: bool) -> Option<PictureParts> {
        let picture = self.pictures.get_mut(&(file.as_ptr() as usize, hicolor, alpha))?;
        picture.round = self.round;
        Some(picture.parts.clone())
    }

    pub(crate) fn keep_picture(&mut self, file: &Arc<[u8]>, hicolor: bool, alpha: bool, parts: PictureParts) {
        let picture = Picture { file: file.clone(), parts, round: self.round };
        let cost = picture.cost();
        if self.picture_bytes.saturating_add(cost) > MOST_PICTURES && self.pictures_swept != self.round {
            self.pictures_swept = self.round;
            let round = self.round;
            self.retain_pictures(|_, picture| picture.round == round);
        }
        if self.picture_bytes.saturating_add(cost) <= MOST_PICTURES {
            self.picture_bytes += cost;
            if let Some(old) = self.pictures.insert((file.as_ptr() as usize, hicolor, alpha), picture) {
                self.picture_bytes -= old.cost();
            }
        }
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
        // A file counts too.
        let file: Arc<[u8]> = Arc::from(vec![0; MOST_PICTURES]);
        streams.keep_picture(&file, false, true, [None, None]);
        assert!(streams.pictures.is_empty());
        streams.start(1);
        assert!(streams.pictures.is_empty());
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
