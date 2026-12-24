// SPDX-License-Identifier: GPL-2.0-or-later
//! Included PDF files that are encrypted and open without a password: the
//! standard security handler of ISO 32000-1, 7.6, and ISO 32000-2, 7.6
//! (revisions 2 to 6), with the empty user password only. Written from the
//! public standards: these two, FIPS 197 (AES), NIST SP 800-38A (CBC), FIPS
//! 180-4 (SHA-2), RFC 1321 (MD5) and RFC 6229 (RC4's test vectors). No code
//! of qpdf, xpdf or poppler was read for it.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use super::reader::{Dict, Obj, ReadError};
use super::subset::md5;

/// The password is not empty, or the encryption is not a known one.
pub(super) const PROTECTED: ReadError = ReadError("this PDF is protected (encrypted)");
/// As pdfTeX: the one permission it asks for.
const NO_PRINTING: ReadError = ReadError("this PDF does not allow printing");

type Result<T> = std::result::Result<T, ReadError>;

/// What pads a password to 32 bytes: the empty one, padded.
const PADDING: [u8; 32] = [
    0x28, 0xBF, 0x4E, 0x5E, 0x4E, 0x75, 0x8A, 0x41, 0x64, 0x00, 0x4E, 0x56, 0xFF, 0xFA, 0x01, 0x08, 0x2E, 0x2E, 0x00, 0xB6, 0xD0,
    0x68, 0x3E, 0x80, 0x2F, 0x0C, 0xA9, 0xFE, 0x64, 0x53, 0x69, 0x7A,
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Method {
    Identity,
    Rc4,
    /// AESV2 and AESV3; the key's length tells them apart.
    Aes,
}

/// More than a file of this size needs decrypted: its objects can name one
/// long stream again and again.
const TOO_MUCH: ReadError = ReadError("the file's encrypted data takes too long to read");

/// That is eight times what it holds, for all of it can be read more than
/// once, and this many bytes. Tests have less, for the time they take.
const ALWAYS: usize = if cfg!(test) { 1 << 21 } else { 1 << 29 };

/// The most bytes of decrypted streams a file keeps; never more than its
/// own length, for many small files can be in a job.
const KEPT: usize = 1 << 26;

/// How much of a file may be decrypted, and has been.
#[derive(Debug)]
struct Work {
    most: usize,
    done: std::sync::atomic::AtomicUsize,
    kept: std::sync::Mutex<Kept>,
}

impl Work {
    fn new(size: usize) -> Self {
        let kept = Kept { most: size.min(KEPT), ..Kept::default() };
        Self { most: size.saturating_mul(8).saturating_add(ALWAYS), done: Default::default(), kept: kept.into() }
    }
}

/// The streams decrypted or asked for last, by their objects' numbers: the
/// pages of a handout share a letterhead, which is copied for each.
#[derive(Debug, Default)]
struct Kept {
    most: usize,
    size: usize,
    streams: HashMap<u32, (u64, Vec<u8>)>,
    /// When each was asked for.
    uses: BTreeMap<u64, u32>,
    clock: u64,
}

impl Kept {
    fn get(&mut self, number: u32) -> Option<Vec<u8>> {
        let (used, data) = self.streams.get_mut(&number)?;
        self.uses.remove(used);
        self.clock += 1;
        *used = self.clock;
        self.uses.insert(self.clock, number);
        Some(data.clone())
    }

    fn keep(&mut self, number: u32, data: &[u8]) {
        // An entry is worth something by itself too.
        let size = |length: usize| length + 256;
        if size(data.len()) > self.most || self.streams.contains_key(&number) {
            return;
        }
        self.size += size(data.len());
        while self.size > self.most {
            let Some((_, oldest)) = self.uses.pop_first() else { break };
            if let Some((_, data)) = self.streams.remove(&oldest) {
                self.size -= size(data.len());
            }
        }
        self.clock += 1;
        self.uses.insert(self.clock, number);
        self.streams.insert(number, (self.clock, data.to_vec()));
    }
}

/// How one object's strings or its stream are encrypted.
#[derive(Clone, Debug)]
pub(super) struct Cipher {
    aes: bool,
    key: Vec<u8>,
    work: Arc<Work>,
    /// The object's number, for its stream.
    stream: Option<u32>,
}

impl PartialEq for Cipher {
    fn eq(&self, other: &Self) -> bool {
        self.aes == other.aes && self.key == other.key
    }
}

impl Cipher {
    /// The one way to a file's encrypted data: strings, streams, object
    /// streams, fonts and page contents are all read, and counted, here.
    /// Never longer than `data`. An incomplete last block is left out, and
    /// a last byte that is no padding is kept, as readers do.
    /// A stream that is kept does not count again.
    pub(super) fn decrypt(&self, data: &[u8]) -> Result<Vec<u8>> {
        if let Some(kept) = self.stream.and_then(|number| self.work.kept.lock().unwrap().get(number)) {
            return Ok(kept);
        }
        // The key's own preparation is worth a few hundred bytes.
        let more = data.len() + 256;
        if self.work.done.fetch_add(more, std::sync::atomic::Ordering::Relaxed) + more > self.work.most {
            return Err(TOO_MUCH);
        }
        let plain = self.plain(data);
        if let Some(number) = self.stream {
            self.work.kept.lock().unwrap().keep(number, &plain);
        }
        Ok(plain)
    }

    fn plain(&self, data: &[u8]) -> Vec<u8> {
        if !self.aes {
            return rc4(&self.key, data);
        }
        let Some((start, data)) = data.split_first_chunk::<16>() else { return Vec::new() };
        let mut plain = Aes::new(&self.key).decrypt_cbc(*start, data);
        if let Some(&pad @ 1..=16) = plain.last() {
            plain.truncate(plain.len() - usize::from(pad));
        }
        plain
    }
}

/// A file's key and methods.
#[derive(Debug)]
pub(super) struct Crypt {
    key: Vec<u8>,
    strings: Method,
    streams: Method,
    /// /CF.
    filters: Option<Arc<Dict>>,
    work: Arc<Work>,
}

impl Crypt {
    /// From the encryption dictionary, its entries resolved, and the first
    /// string of the trailer's /ID. `size`: the file's bytes.
    pub(super) fn new(dict: &Dict, id: &[u8], size: usize) -> Result<Self> {
        let integer = |key: &[u8]| match dict.get(key) {
            Some(Obj::Int(value)) => Some(*value),
            _ => None,
        };
        let name = |key: &[u8]| match dict.get(key) {
            Some(Obj::Name(name)) => Some(name.as_ref()),
            _ => None,
        };
        if name(b"Filter") != Some(b"Standard") {
            return Err(PROTECTED);
        }
        let (version, revision) = (integer(b"V").unwrap_or(0), integer(b"R").unwrap_or(0));
        // Some writers give the unsigned number.
        let permissions = integer(b"P").ok_or(PROTECTED)? as u32;
        let length = match integer(b"Length") {
            None => Some(5),
            Some(bits @ 40..=128) if bits % 8 == 0 => Some(bits as usize / 8),
            Some(_) => None,
        };
        let filters = match dict.get(b"CF") {
            Some(Obj::Dict(filters)) => Some(filters.clone()),
            _ => None,
        };
        // The key lengths to try: a file of version 4 can lack /Length,
        // whose default is not what such a file has.
        let lengths = match (version, revision) {
            (1, 2 | 3) => vec![Some(5)],
            (2, 2) => vec![Some(5)],
            (2, 3) => vec![length],
            (4, 4) => vec![Some(16), length],
            (5, 5 | 6) => vec![],
            _ => return Err(PROTECTED),
        };
        let key = if version == 5 {
            key_256(dict, revision == 6)
        } else {
            let metadata = dict.get(b"EncryptMetadata") != Some(&Obj::Bool(false));
            lengths.into_iter().flatten().find_map(|length| key_128(dict, id, permissions, revision, length, metadata))
        };
        let mut crypt = Self { key: key.ok_or(PROTECTED)?, strings: Method::Rc4, streams: Method::Rc4, filters, work: Arc::new(Work::new(size)) };
        if version >= 4 {
            crypt.strings = crypt.method(name(b"StrF").unwrap_or(b"Identity"))?;
            crypt.streams = crypt.method(name(b"StmF").unwrap_or(b"Identity"))?;
        }
        if permissions & 4 == 0 {
            return Err(NO_PRINTING);
        }
        Ok(crypt)
    }

    /// The method of a crypt filter.
    fn method(&self, name: &[u8]) -> Result<Method> {
        if name == b"Identity" {
            return Ok(Method::Identity);
        }
        let Some(Obj::Dict(filter)) = self.filters.as_ref().and_then(|filters| filters.get(name)) else { return Err(PROTECTED) };
        match filter.get(b"CFM") {
            Some(Obj::Name(method)) => match (method.as_ref(), self.key.len()) {
                (b"V2", 5..=16) => Ok(Method::Rc4),
                (b"AESV2", 16) | (b"AESV3", 32) => Ok(Method::Aes),
                _ => Err(PROTECTED),
            },
            _ => Err(PROTECTED),
        }
    }

    /// ISO 32000-1, algorithm 1; the file's key itself in version 5.
    fn cipher(&self, method: Method, number: u32, generation: u16) -> Option<Cipher> {
        let aes = match method {
            Method::Identity => return None,
            Method::Rc4 => false,
            Method::Aes => true,
        };
        if self.key.len() == 32 {
            return Some(Cipher { aes, key: self.key.clone(), work: self.work.clone(), stream: None });
        }
        let mut text = self.key.clone();
        text.extend_from_slice(&number.to_le_bytes()[..3]);
        text.extend_from_slice(&generation.to_le_bytes());
        if aes {
            text.extend_from_slice(b"sAlT");
        }
        Some(Cipher { aes, key: md5(&text)[..(self.key.len() + 5).min(16)].to_vec(), work: self.work.clone(), stream: None })
    }

    /// An error once more was asked for than may be decrypted.
    pub(super) fn within_limits(&self) -> Result<()> {
        if self.work.done.load(std::sync::atomic::Ordering::Relaxed) > self.work.most { Err(TOO_MUCH) } else { Ok(()) }
    }

    /// How many entries looking for a crypt filter's method can meet: the
    /// filters, and what they hold.
    pub(super) fn filter_count(&self) -> usize {
        let own = |filter: &Obj| if let Obj::Dict(own) = filter { own.0.len() } else { 0 };
        self.filters.as_ref().map_or(0, |filters| filters.0.iter().map(|(_, filter)| 1 + own(filter)).sum())
    }

    /// A crypt filter that streams have anyway.
    pub(super) fn is_default(&self, filter: &[u8]) -> bool {
        self.method(filter) == Ok(self.streams)
    }

    /// So many bytes may still be decrypted.
    #[cfg(test)]
    pub(super) fn leave(&self, bytes: usize) {
        self.work.done.store(self.work.most - bytes, std::sync::atomic::Ordering::Relaxed);
    }

    pub(super) fn string_cipher(&self, number: u32, generation: u16) -> Option<Cipher> {
        self.cipher(self.strings, number, generation)
    }

    /// `filter`: the name a /Crypt filter of the stream's own gives.
    pub(super) fn stream_cipher(&self, filter: Option<&[u8]>, number: u32, generation: u16) -> Result<Option<Cipher>> {
        let method = filter.map_or(Ok(self.streams), |name| self.method(name))?;
        Ok(self.cipher(method, number, generation).map(|cipher| Cipher { stream: Some(number), ..cipher }))
    }
}

/// The first `length` bytes of a string entry.
fn entry<'d>(dict: &'d Dict, key: &[u8], length: usize) -> Option<&'d [u8]> {
    match dict.get(key) {
        Some(Obj::Str(text)) => text.get(..length),
        _ => None,
    }
}

/// Revisions 2 to 4: the key of the empty password (algorithm 2), when /U
/// says it is the one (algorithms 4 to 6).
fn key_128(dict: &Dict, id: &[u8], permissions: u32, revision: i64, length: usize, metadata: bool) -> Option<Vec<u8>> {
    let mut text = PADDING.to_vec();
    text.extend_from_slice(entry(dict, b"O", 32)?);
    text.extend_from_slice(&permissions.to_le_bytes());
    text.extend_from_slice(id);
    if revision >= 4 && !metadata {
        text.extend_from_slice(&[0xFF; 4]);
    }
    let mut key = md5(&text);
    if revision == 2 {
        return (rc4(&key[..length], &PADDING) == entry(dict, b"U", 32)?).then(|| key[..length].to_vec());
    }
    for _ in 0..50 {
        key = md5(&key[..length]);
    }
    let key = &key[..length];
    let mut check = md5(&[&PADDING, id].concat()).to_vec();
    for round in 0..20 {
        let round_key: Vec<u8> = key.iter().map(|byte| byte ^ round).collect();
        check = rc4(&round_key, &check);
    }
    (check == entry(dict, b"U", 16)?).then(|| key.to_vec())
}

/// Revisions 5 and 6 (ISO 32000-2, algorithm 2.A).
fn key_256(dict: &Dict, hardened: bool) -> Option<Vec<u8>> {
    let user = entry(dict, b"U", 48)?;
    let hash = |salt: &[u8]| if hardened { hash_r6(salt) } else { sha256(salt) };
    if hash(&user[32..40]) != user[..32] {
        return None;
    }
    let key = Aes::new(&hash(&user[40..])).decrypt_cbc([0; 16], entry(dict, b"UE", 32)?);
    // Algorithm 13: /Perms says whether it is the file's key. (One block
    // of ECB is one of CBC that starts with zeros.)
    let permissions = Aes::new(&key).decrypt_cbc([0; 16], entry(dict, b"Perms", 16)?);
    (&permissions[9..12] == b"adb").then_some(key)
}

/// Algorithm 2.B for the empty password. The 64th round or a later one
/// ends it when the last byte is at most its number less 32: the 287th at
/// the latest.
fn hash_r6(salt: &[u8]) -> Vec<u8> {
    let mut key = sha256(salt);
    for round in 0.. {
        let start: [u8; 16] = key[16..32].try_into().unwrap();
        let text = Aes::new(&key[..16]).encrypt_cbc(start, &key.repeat(64));
        // A number of 16 bytes modulo 3: 256 is 1.
        let sum: u32 = text[..16].iter().map(|&byte| u32::from(byte)).sum();
        key = match sum % 3 {
            0 => sha256(&text),
            1 => sha384(&text),
            _ => sha512(&text),
        };
        if round >= 63 && i32::from(text[text.len() - 1]) <= round + 1 - 32 {
            break;
        }
    }
    key.truncate(32);
    key
}

fn rc4(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut state: [u8; 256] = std::array::from_fn(|i| i as u8);
    let mut j = 0u8;
    for i in 0..256 {
        j = j.wrapping_add(state[i]).wrapping_add(key[i % key.len()]);
        state.swap(i, usize::from(j));
    }
    let (mut i, mut j) = (0u8, 0u8);
    data.iter()
        .map(|byte| {
            i = i.wrapping_add(1);
            j = j.wrapping_add(state[usize::from(i)]);
            state.swap(usize::from(i), usize::from(j));
            byte ^ state[usize::from(state[usize::from(i)].wrapping_add(state[usize::from(j)]))]
        })
        .collect()
}

/// FIPS 197, 4.2: a product in GF(2^8).
const fn times(mut a: u8, mut b: u8) -> u8 {
    let mut product = 0;
    while b != 0 {
        if b & 1 != 0 {
            product ^= a;
        }
        a = (a << 1) ^ if a & 0x80 != 0 { 0x1B } else { 0 };
        b >>= 1;
    }
    product
}

/// A direction of the cipher: its S-box, and the S-box with the matrix of
/// MixColumns for a column's first byte.
struct Tables {
    sbox: [u8; 256],
    columns: [u32; 256],
}

/// The cipher's tables, and the inverse cipher's.
const fn tables() -> [Tables; 2] {
    let mut sbox = [0x63; 256];
    let mut inverse = [0; 256];
    // 3 generates the field: `other` is the inverse of `value`.
    let (mut value, mut other) = (1u8, 1u8);
    loop {
        sbox[value as usize] = other ^ other.rotate_left(1) ^ other.rotate_left(2) ^ other.rotate_left(3) ^ other.rotate_left(4) ^ 0x63;
        value = times(value, 3);
        other = times(other, 0xF6);
        if value == 1 {
            break;
        }
    }
    let mut columns = [[0; 256]; 2];
    let mut i = 0;
    while i < 256 {
        inverse[sbox[i] as usize] = i as u8;
        i += 1;
    }
    i = 0;
    while i < 256 {
        let (s, t) = (sbox[i], inverse[i]);
        columns[0][i] = u32::from_be_bytes([times(s, 2), s, s, times(s, 3)]);
        columns[1][i] = u32::from_be_bytes([times(t, 14), times(t, 9), times(t, 13), times(t, 11)]);
        i += 1;
    }
    let [one, two] = columns;
    [Tables { sbox, columns: one }, Tables { sbox: inverse, columns: two }]
}

static TABLES: [Tables; 2] = tables();

/// AES with a key of 16 or 32 bytes.
struct Aes {
    keys: Vec<[u32; 4]>,
}

impl Aes {
    fn new(key: &[u8]) -> Self {
        let sbox = &TABLES[0].sbox;
        let substitute = |word: u32| u32::from_be_bytes(word.to_be_bytes().map(|byte| sbox[usize::from(byte)]));
        let count = key.len() / 4;
        let mut words: Vec<u32> = key.chunks_exact(4).map(|word| u32::from_be_bytes(word.try_into().unwrap())).collect();
        let mut constant = 1;
        for i in count..4 * (count + 7) {
            let mut word = words[i - 1];
            if i % count == 0 {
                word = substitute(word.rotate_left(8)) ^ u32::from(constant) << 24;
                constant = times(constant, 2);
            } else if count > 6 && i % count == 4 {
                word = substitute(word);
            }
            words.push(words[i - count] ^ word);
        }
        Self { keys: words.chunks_exact(4).map(|key| key.try_into().unwrap()).collect() }
    }

    /// Rounds over the keys in their order. `turn`: the columns ShiftRows
    /// moves the second row by.
    fn block(keys: &[[u32; 4]], tables: &Tables, turn: usize, block: [u8; 16]) -> [u8; 16] {
        let mut state: [u32; 4] = std::array::from_fn(|c| u32::from_be_bytes(block[4 * c..4 * c + 4].try_into().unwrap()) ^ keys[0][c]);
        let byte = |state: &[u32; 4], c: usize, row: usize| (state[(c + row * turn) % 4] >> (24 - 8 * row)) as u8 as usize;
        for key in &keys[1..keys.len() - 1] {
            state = std::array::from_fn(|c| {
                (0..4).fold(key[c], |word, row| word ^ tables.columns[byte(&state, c, row)].rotate_right(8 * row as u32))
            });
        }
        let last = keys[keys.len() - 1];
        let mut out = [0; 16];
        for c in 0..4 {
            let word = u32::from_be_bytes(std::array::from_fn(|row| tables.sbox[byte(&state, c, row)])) ^ last[c];
            out[4 * c..4 * c + 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }

    /// `data` in whole blocks; no padding is added.
    fn encrypt_cbc(&self, mut last: [u8; 16], data: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(data.len());
        for block in data.chunks_exact(16) {
            last = Self::block(&self.keys, &TABLES[0], 1, std::array::from_fn(|i| block[i] ^ last[i]));
            out.extend_from_slice(&last);
        }
        out
    }

    /// The whole blocks of `data`, padding and all.
    fn decrypt_cbc(&self, mut last: [u8; 16], data: &[u8]) -> Vec<u8> {
        // The equivalent inverse cipher (5.3.5): InvMixColumns of the keys
        // between the first and the last.
        let sbox = &TABLES[0].sbox;
        let mut keys = self.keys.clone();
        keys.reverse();
        let middle = keys.len() - 1;
        for word in keys[1..middle].iter_mut().flatten() {
            let bytes = word.to_be_bytes();
            *word = (0..4).fold(0, |sum, row| {
                sum ^ TABLES[1].columns[usize::from(sbox[usize::from(bytes[row])])].rotate_right(8 * row as u32)
            });
        }
        let mut out = Vec::with_capacity(data.len());
        for block in data.chunks_exact(16) {
            let plain = Self::block(&keys, &TABLES[1], 3, block.try_into().unwrap());
            out.extend(plain.iter().zip(last).map(|(byte, last)| byte ^ last));
            last = block.try_into().unwrap();
        }
        out
    }
}

// FIPS 180-4. SHA-256's constants are the upper halves of SHA-512's.
const ROUND: [u64; 80] = [
    0x428a_2f98_d728_ae22, 0x7137_4491_23ef_65cd, 0xb5c0_fbcf_ec4d_3b2f, 0xe9b5_dba5_8189_dbbc,
    0x3956_c25b_f348_b538, 0x59f1_11f1_b605_d019, 0x923f_82a4_af19_4f9b, 0xab1c_5ed5_da6d_8118,
    0xd807_aa98_a303_0242, 0x1283_5b01_4570_6fbe, 0x2431_85be_4ee4_b28c, 0x550c_7dc3_d5ff_b4e2,
    0x72be_5d74_f27b_896f, 0x80de_b1fe_3b16_96b1, 0x9bdc_06a7_25c7_1235, 0xc19b_f174_cf69_2694,
    0xe49b_69c1_9ef1_4ad2, 0xefbe_4786_384f_25e3, 0x0fc1_9dc6_8b8c_d5b5, 0x240c_a1cc_77ac_9c65,
    0x2de9_2c6f_592b_0275, 0x4a74_84aa_6ea6_e483, 0x5cb0_a9dc_bd41_fbd4, 0x76f9_88da_8311_53b5,
    0x983e_5152_ee66_dfab, 0xa831_c66d_2db4_3210, 0xb003_27c8_98fb_213f, 0xbf59_7fc7_beef_0ee4,
    0xc6e0_0bf3_3da8_8fc2, 0xd5a7_9147_930a_a725, 0x06ca_6351_e003_826f, 0x1429_2967_0a0e_6e70,
    0x27b7_0a85_46d2_2ffc, 0x2e1b_2138_5c26_c926, 0x4d2c_6dfc_5ac4_2aed, 0x5338_0d13_9d95_b3df,
    0x650a_7354_8baf_63de, 0x766a_0abb_3c77_b2a8, 0x81c2_c92e_47ed_aee6, 0x9272_2c85_1482_353b,
    0xa2bf_e8a1_4cf1_0364, 0xa81a_664b_bc42_3001, 0xc24b_8b70_d0f8_9791, 0xc76c_51a3_0654_be30,
    0xd192_e819_d6ef_5218, 0xd699_0624_5565_a910, 0xf40e_3585_5771_202a, 0x106a_a070_32bb_d1b8,
    0x19a4_c116_b8d2_d0c8, 0x1e37_6c08_5141_ab53, 0x2748_774c_df8e_eb99, 0x34b0_bcb5_e19b_48a8,
    0x391c_0cb3_c5c9_5a63, 0x4ed8_aa4a_e341_8acb, 0x5b9c_ca4f_7763_e373, 0x682e_6ff3_d6b2_b8a3,
    0x748f_82ee_5def_b2fc, 0x78a5_636f_4317_2f60, 0x84c8_7814_a1f0_ab72, 0x8cc7_0208_1a64_39ec,
    0x90be_fffa_2363_1e28, 0xa450_6ceb_de82_bde9, 0xbef9_a3f7_b2c6_7915, 0xc671_78f2_e372_532b,
    0xca27_3ece_ea26_619c, 0xd186_b8c7_21c0_c207, 0xeada_7dd6_cde0_eb1e, 0xf57d_4f7f_ee6e_d178,
    0x06f0_67aa_7217_6fba, 0x0a63_7dc5_a2c8_98a6, 0x113f_9804_bef9_0dae, 0x1b71_0b35_131c_471b,
    0x28db_77f5_2304_7d84, 0x32ca_ab7b_40c7_2493, 0x3c9e_be0a_15c9_bebc, 0x431d_67c4_9c10_0d4c,
    0x4cc5_d4be_cb3e_42b6, 0x597f_299c_fc65_7e2a, 0x5fcb_6fab_3ad6_faec, 0x6c44_198c_4a47_5817,
];
const START_512: [u64; 8] = [
    0x6a09_e667_f3bc_c908, 0xbb67_ae85_84ca_a73b, 0x3c6e_f372_fe94_f82b, 0xa54f_f53a_5f1d_36f1,
    0x510e_527f_ade6_82d1, 0x9b05_688c_2b3e_6c1f, 0x1f83_d9ab_fb41_bd6b, 0x5be0_cd19_137e_2179,
];
const START_384: [u64; 8] = [
    0xcbbb_9d5d_c105_9ed8, 0x629a_292a_367c_d507, 0x9159_015a_3070_dd17, 0x152f_ecd8_f70e_5939,
    0x6733_2667_ffc0_0b31, 0x8eb4_4a87_6858_1511, 0xdb0c_2e0d_64f9_8fa7, 0x47b5_481d_befa_4fa4,
];

/// 4.1.2, 5.1.1 and 6.2.2, or 4.1.3, 5.1.2 and 6.4.2: the rotations and the
/// shift (the third of the small ones) are the standard's.
macro_rules! sha2 {
    ($name:ident, $word:ty, $rounds:expr, $block:expr, $big0:expr, $big1:expr, $small0:expr, $small1:expr) => {
        fn $name(mut state: [$word; 8], constant: impl Fn(usize) -> $word, data: &[u8]) -> Vec<u8> {
            const WORD: usize = std::mem::size_of::<$word>();
            let big = |x: $word, r: [u32; 3]| x.rotate_right(r[0]) ^ x.rotate_right(r[1]) ^ x.rotate_right(r[2]);
            let small = |x: $word, r: [u32; 3]| x.rotate_right(r[0]) ^ x.rotate_right(r[1]) ^ (x >> r[2]);
            // The end of the message: a one, zeros and its length in bits.
            let whole = data.len() / $block * $block;
            let mut tail = data[whole..].to_vec();
            tail.push(0x80);
            while tail.len() % $block != $block - 8 {
                tail.push(0);
            }
            if WORD == 8 && tail.len() + 8 - (data.len() - whole) < 17 {
                tail.extend_from_slice(&[0; $block]);
            }
            tail.extend_from_slice(&(data.len() as u64 * 8).to_be_bytes());
            for block in data[..whole].chunks_exact($block).chain(tail.chunks_exact($block)) {
                let mut words = [0 as $word; $rounds];
                for (word, bytes) in words.iter_mut().zip(block.chunks_exact(WORD)) {
                    *word = <$word>::from_be_bytes(bytes.try_into().unwrap());
                }
                for t in 16..$rounds {
                    words[t] = small(words[t - 2], $small1)
                        .wrapping_add(words[t - 7])
                        .wrapping_add(small(words[t - 15], $small0))
                        .wrapping_add(words[t - 16]);
                }
                let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;
                for (t, word) in words.iter().enumerate() {
                    let one = h
                        .wrapping_add(big(e, $big1))
                        .wrapping_add((e & f) ^ (!e & g))
                        .wrapping_add(constant(t))
                        .wrapping_add(*word);
                    let two = big(a, $big0).wrapping_add((a & b) ^ (a & c) ^ (b & c));
                    (h, g, f, e, d, c, b, a) = (g, f, e, d.wrapping_add(one), c, b, a, one.wrapping_add(two));
                }
                for (sum, word) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
                    *sum = sum.wrapping_add(word);
                }
            }
            state.iter().flat_map(|word| word.to_be_bytes()).collect()
        }
    };
}

sha2!(sha2_32, u32, 64, 64, [2, 13, 22], [6, 11, 25], [7, 18, 3], [17, 19, 10]);
sha2!(sha2_64, u64, 80, 128, [28, 34, 39], [14, 18, 41], [1, 8, 7], [19, 61, 6]);

fn sha256(data: &[u8]) -> Vec<u8> {
    sha2_32(START_512.map(|word| (word >> 32) as u32), |t| (ROUND[t] >> 32) as u32, data)
}

fn sha384(data: &[u8]) -> Vec<u8> {
    let mut digest = sha2_64(START_384, |t| ROUND[t], data);
    digest.truncate(48);
    digest
}

fn sha512(data: &[u8]) -> Vec<u8> {
    sha2_64(START_512, |t| ROUND[t], data)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(data: &[u8]) -> String {
        data.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    /// FIPS 197, appendix C.
    #[test]
    fn aes_as_fips_197() {
        let key: Vec<u8> = (0..32).collect();
        let plain: Vec<u8> = (0..16u8).map(|i| i * 0x11).collect();
        for (length, cipher) in [(16, "69c4e0d86a7b0430d8cdb78070b4c55a"), (32, "8ea2b7ca516745bfeafc49904b496089")] {
            let aes = Aes::new(&key[..length]);
            let text = aes.encrypt_cbc([0; 16], &plain);
            assert_eq!(hex(&text), cipher);
            assert_eq!(aes.decrypt_cbc([0; 16], &text), plain);
            let long: Vec<u8> = (0..160u8).map(|i| i.wrapping_mul(3)).collect();
            assert_eq!(aes.decrypt_cbc([7; 16], &aes.encrypt_cbc([7; 16], &long)), long);
        }
    }

    /// RFC 6229, the keys of 40 and 128 bits.
    #[test]
    fn rc4_as_rfc_6229() {
        let key: Vec<u8> = (1..=16).collect();
        assert_eq!(hex(&rc4(&key[..5], &[0; 16])), "b2396305f03dc027ccc3524a0a1118a8");
        assert_eq!(hex(&rc4(&key, &[0; 16])), "9ac7cc9a609d1ef7b2932899cde41b97");
    }

    /// The hashes of 200 salts, by pypdf's calculate_hash: one in twenty
    /// ends at the first round that may end it.
    #[test]
    fn the_hash_of_revision_6() {
        let all: Vec<u8> = (0..200u64).flat_map(|salt| hash_r6(&salt.to_le_bytes())).collect();
        assert_eq!(hex(&md5(&all)), "c990d666976377682d540de54406cab3");
    }

    /// FIPS 180-4's "abc", then messages of 0 to 300 bytes: the hash of
    /// their hashes is Python's hashlib's.
    #[test]
    fn sha2_as_fips_180() {
        assert_eq!(hex(&sha256(b"abc")), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert!(hex(&sha384(b"abc")).starts_with("cb00753f45a35e8bb5a03d699ac65007272c32ab0eded163"));
        assert!(hex(&sha512(b"abc")).starts_with("ddaf35a193617abacc417349ae20413112e6fa4e89a97ea2"));
        for (sha, digest) in [(sha256 as fn(&[u8]) -> Vec<u8>, "60d63ff40b5558727a9b786ac0be9300"), (sha384, "022ac2b92dcdb9358b044b9475cd22ba"), (sha512, "e1f2f7d5d8fc48db06ec2a0eed639593")] {
            let all: Vec<u8> = (0..=300usize).flat_map(|k| sha(&(0..k).map(|i| (i * 7 + k) as u8).collect::<Vec<u8>>())).collect();
            assert_eq!(hex(&sha(&all)[..16]), digest);
        }
    }
}
