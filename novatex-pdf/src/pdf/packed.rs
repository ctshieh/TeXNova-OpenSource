//! Compressed streams kept from render to render (NTPF 1.8): a live preview
//! writes the same pages again on every keystroke, and compressing them
//! takes longer than all the rest of a long document's render.

use std::collections::HashMap;
use std::sync::Arc;

/// The most bytes kept, data and compressed data together: those of
/// about 2000 pages of text.
const MOST: usize = 32 << 20;
/// What an entry takes besides its bytes, about.
const ENTRY: usize = 128;

#[derive(Debug, Default)]
pub(crate) struct PackedStreams {
    level: u8,
    /// Counts the renders.
    round: u64,
    /// The round that last dropped what it did not use.
    swept: u64,
    bytes: usize,
    streams: HashMap<Box<[u8]>, Kept>,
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
}
