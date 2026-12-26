// SPDX-License-Identifier: GPL-2.0-or-later
//
// Ported to Rust from parts of these files, and changed:
//   pdfTeX, pdftoepdf.cc:
//     Copyright 1996-2024 Han The Thanh, <thanh@pdftex.org>
// What the comments below say of xpdf follows xpdf, which is under the GNU
// General Public License, version 2 or 3:
//   xpdf, XRef.cc:
//     Copyright 1996-2003 Glyph & Cog, LLC
//   xpdf, Page.cc:
//     Copyright 1996-2007 Glyph & Cog, LLC
//   xpdf, Catalog.cc:
//     Copyright 1996-2013 Glyph & Cog, LLC
// Changed by TeXNova between 2026-12-16 and 2026-12-24.
//! Reading PDF files for \pdfximage (pdftoepdf.cc's job, which pdfTeX
//! does with xpdf): objects, the cross-reference table or stream, object
//! streams, the page tree with its inherited attributes, and stream
//! decoding for the filters included files use.

use std::collections::HashMap;
use std::sync::Arc;

use super::crypt::{Cipher, Crypt, PROTECTED};
use super::inflate;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Obj {
    Null,
    Bool(bool),
    Int(i64),
    /// A real number with the text it was written as.
    Real(f64, Arc<[u8]>),
    Str(Arc<[u8]>),
    Name(Arc<[u8]>),
    Array(Arc<Vec<Obj>>),
    Dict(Arc<Dict>),
    Stream(Arc<Dict>, Raw),
    Ref(u32, u16),
}

/// A stream's data as the file has it: a part of the file's own bytes, so
/// that many objects at one place take no more memory than one.
#[derive(Clone)]
pub(crate) struct Raw(Arc<Part>);

struct Part {
    data: Arc<[u8]>,
    from: usize,
    to: usize,
    /// How the file has it encrypted.
    cipher: Option<Cipher>,
}

impl Raw {
    fn stored(&self) -> &[u8] {
        &self.0.data[self.0.from..self.0.to]
    }

    /// The length in the file; the data is no longer than this.
    pub(crate) fn len(&self) -> usize {
        self.0.to - self.0.from
    }

    /// The data, decrypted: a copy that is not kept, if it was encrypted.
    pub(crate) fn data(&self) -> Result<std::borrow::Cow<'_, [u8]>> {
        Ok(match &self.0.cipher {
            Some(cipher) => cipher.decrypt(self.stored())?.into(),
            None => self.stored().into(),
        })
    }
}

impl PartialEq for Raw {
    fn eq(&self, other: &Self) -> bool {
        self.stored() == other.stored() && self.0.cipher == other.0.cipher
    }
}

impl std::fmt::Debug for Raw {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} bytes", self.len())
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Dict(pub(crate) Vec<(Arc<[u8]>, Obj)>);

impl Dict {
    pub(crate) fn get(&self, key: &[u8]) -> Option<&Obj> {
        self.0.iter().find(|(name, _)| name.as_ref() == key).map(|(_, value)| value)
    }
}

impl Obj {
    pub(crate) fn number(&self) -> Option<f64> {
        match self {
            Obj::Int(value) => Some(*value as f64),
            Obj::Real(value, _) => Some(*value),
            _ => None,
        }
    }

    pub(crate) fn dict(&self) -> Option<&Dict> {
        match self {
            Obj::Dict(dict) | Obj::Stream(dict, _) => Some(dict),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ReadError(pub(crate) &'static str);

type Result<T> = std::result::Result<T, ReadError>;

fn is_white(byte: u8) -> bool {
    matches!(byte, 0 | 9 | 10 | 12 | 13 | 32)
}

fn is_delimiter(byte: u8) -> bool {
    matches!(byte, b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%')
}

/// Every byte it reads is counted, whatever comes of it.
struct Lexer<'a> {
    data: &'a [u8],
    pos: usize,
    work: &'a Work,
}

#[derive(Debug, PartialEq)]
enum Token {
    Obj(Obj),
    ArrayStart,
    ArrayEnd,
    DictStart,
    DictEnd,
    Keyword(Vec<u8>),
}

impl<'a> Lexer<'a> {
    fn skip_white(&mut self) {
        while let Some(&byte) = self.data.get(self.pos) {
            if is_white(byte) {
                self.pos += 1;
            } else if byte == b'%' {
                while let Some(&byte) = self.data.get(self.pos) {
                    if byte == b'\n' || byte == b'\r' {
                        break;
                    }
                    self.pos += 1;
                }
            } else {
                break;
            }
        }
    }

    /// White space and comments, which the next token skips again.
    fn skip(&mut self) -> Result<()> {
        let from = self.pos;
        self.skip_white();
        self.work.take((self.pos - from).saturating_mul(LEXED_WORK)).map(|_| ())
    }

    fn token(&mut self) -> Result<Token> {
        let from = self.pos;
        let token = self.read_token();
        self.work.take((self.pos - from).saturating_mul(LEXED_WORK))?;
        token
    }

    /// Where the next `endstream` is.
    fn endstream(&self, from: usize) -> Result<Option<usize>> {
        let at = find(&self.data[from..], b"endstream");
        self.work.take(at.unwrap_or(self.data.len() - from).saturating_mul(LEXED_WORK))?;
        Ok(at)
    }

    fn read_token(&mut self) -> Result<Token> {
        self.skip_white();
        let Some(&byte) = self.data.get(self.pos) else {
            return Err(ReadError("unexpected end of file"));
        };
        self.pos += 1;
        Ok(match byte {
            b'[' => Token::ArrayStart,
            b']' => Token::ArrayEnd,
            b'<' if self.data.get(self.pos) == Some(&b'<') => {
                self.pos += 1;
                Token::DictStart
            }
            b'>' if self.data.get(self.pos) == Some(&b'>') => {
                self.pos += 1;
                Token::DictEnd
            }
            b'<' => {
                let mut digits = Vec::new();
                loop {
                    let byte = *self.data.get(self.pos).ok_or(ReadError("unterminated hex string"))?;
                    self.pos += 1;
                    match byte {
                        b'>' => break,
                        byte if byte.is_ascii_hexdigit() => digits.push(hex_value(byte)),
                        _ => {}
                    }
                }
                if digits.len() % 2 == 1 {
                    digits.push(0);
                }
                Token::Obj(Obj::Str(digits.chunks(2).map(|pair| pair[0] << 4 | pair[1]).collect::<Vec<u8>>().into()))
            }
            b'(' => Token::Obj(Obj::Str(self.literal_string()?.into())),
            b'/' => {
                let start = self.pos;
                while self.data.get(self.pos).is_some_and(|&byte| !is_white(byte) && !is_delimiter(byte)) {
                    self.pos += 1;
                }
                let mut name = Vec::new();
                let raw = &self.data[start..self.pos];
                let mut index = 0;
                while index < raw.len() {
                    if raw[index] == b'#' && index + 2 < raw.len() + 0 && raw[index + 1].is_ascii_hexdigit()
                        && raw.get(index + 2).is_some_and(u8::is_ascii_hexdigit)
                    {
                        name.push(hex_value(raw[index + 1]) << 4 | hex_value(raw[index + 2]));
                        index += 3;
                    } else {
                        name.push(raw[index]);
                        index += 1;
                    }
                }
                Token::Obj(Obj::Name(name.into()))
            }
            _ => {
                let start = self.pos - 1;
                while self.data.get(self.pos).is_some_and(|&byte| !is_white(byte) && !is_delimiter(byte)) {
                    self.pos += 1;
                }
                let word = &self.data[start..self.pos];
                if let Some(number) = parse_number(word) {
                    Token::Obj(number)
                } else {
                    match word {
                        b"true" => Token::Obj(Obj::Bool(true)),
                        b"false" => Token::Obj(Obj::Bool(false)),
                        b"null" => Token::Obj(Obj::Null),
                        _ => Token::Keyword(word.to_vec()),
                    }
                }
            }
        })
    }

    fn literal_string(&mut self) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        let mut depth = 1;
        loop {
            let byte = *self.data.get(self.pos).ok_or(ReadError("unterminated string"))?;
            self.pos += 1;
            match byte {
                b'(' => {
                    depth += 1;
                    out.push(byte);
                }
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        return Ok(out);
                    }
                    out.push(byte);
                }
                b'\\' => {
                    let next = *self.data.get(self.pos).ok_or(ReadError("unterminated string"))?;
                    self.pos += 1;
                    match next {
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'b' => out.push(8),
                        b'f' => out.push(12),
                        b'\r' => {
                            if self.data.get(self.pos) == Some(&b'\n') {
                                self.pos += 1;
                            }
                        }
                        b'\n' => {}
                        b'0'..=b'7' => {
                            let mut value = u32::from(next - b'0');
                            for _ in 0..2 {
                                match self.data.get(self.pos) {
                                    Some(&digit @ b'0'..=b'7') => {
                                        value = value * 8 + u32::from(digit - b'0');
                                        self.pos += 1;
                                    }
                                    _ => break,
                                }
                            }
                            out.push(value as u8);
                        }
                        other => out.push(other),
                    }
                }
                _ => out.push(byte),
            }
        }
    }
}

fn hex_value(byte: u8) -> u8 {
    match byte {
        b'0'..=b'9' => byte - b'0',
        b'a'..=b'f' => byte - b'a' + 10,
        _ => byte - b'A' + 10,
    }
}

fn parse_number(word: &[u8]) -> Option<Obj> {
    let text = std::str::from_utf8(word).ok()?;
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit() || matches!(byte, b'+' | b'-' | b'.')) {
        return None;
    }
    if !text.contains('.') {
        if let Ok(value) = text.parse::<i64>() {
            return Some(Obj::Int(value));
        }
    }
    let normalized = if text.starts_with('.') || text.starts_with("-.") || text.starts_with("+.") {
        text.replacen('.', "0.", 1)
    } else {
        text.to_owned()
    };
    let normalized = normalized.trim_end_matches('.');
    let value = normalized.parse::<f64>().ok().or_else(|| (text == "-" || text == "+" || text == ".").then_some(0.0))?;
    Some(Obj::Real(value, word.into()))
}

/// Arrays and dictionaries in each other and objects read for another
/// (a stream's /Length, an object stream) go at most this deep together:
/// a file can nest them without end, or name an object in itself.
const MAX_DEPTH: u32 = 256;

thread_local! {
    static DEPTH: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// One level of MAX_DEPTH, until it is dropped.
struct Level;

impl Level {
    fn enter() -> Result<Self> {
        DEPTH.with(|depth| {
            if depth.get() >= MAX_DEPTH {
                return Err(ReadError("objects nested too deep"));
            }
            depth.set(depth.get() + 1);
            Ok(Self)
        })
    }
}

impl Drop for Level {
    fn drop(&mut self) {
        DEPTH.with(|depth| depth.set(depth.get() - 1));
    }
}

/// The most bytes one cross-reference or object stream unpacks to: a file
/// of 100 MB has a few of them, of less than a megabyte each.
const MAX_STRUCTURE: usize = 1 << 28;
/// The same for a font program. The largest of TeX Live has 2.6 MB.
const MAX_FONT: usize = 1 << 26;
/// The work one file may be, all together, in bytes unpacked; and how often
/// its own length may be more: its objects can name one place again and
/// again. Work is counted when it is done, whatever becomes of it.
const MAX_WORK: usize = 1 << 32;
const WORK_RATIO: usize = 16;
/// What a byte counts that is read as PDF syntax, or searched for the end
/// of a stream; one of a cross-reference or object stream, which can be
/// unpacked for each of many objects; one of a font program, which is also
/// read word by word; one that is kept.
const LEXED_WORK: usize = 4;
const STRUCTURE_WORK: usize = 2;
const FONT_WORK: usize = 8;
const KEPT_WORK: usize = 8;
/// What a parsed value counts, for its memory, and a row of a
/// cross-reference table (20 bytes, so a table read once is far within
/// WORK_RATIO); an entry of a dictionary
/// that is looked through, or of a cross-reference stream; a glyph's name
/// read from a font's dictionaries; a font that is replaced.
const VALUE_WORK: usize = 256;
const ENTRY_WORK: usize = 32;
const NAME_WORK: usize = 512;
pub(crate) const REPLACED_WORK: usize = 1 << 15;
/// How many trailers of a damaged file are looked at.
const MAX_TRAILERS: usize = 64;
/// How many places with the name /Encrypt are looked at, and how much of
/// each.
const MAX_WORDS: usize = 1024;
const MAX_DIRECT: usize = 4096;
/// The most filters of one stream.
const MAX_FILTERS: usize = 16;
const TOO_MANY_FILTERS: ReadError = ReadError("a stream has too many filters");
/// The bytes of unpacked object streams kept for their other objects.
const KEPT_STREAMS: usize = 1 << 27;

/// The most entries of a cross-reference table (ISO 32000-1, Annex C), and
/// how many more than its bytes a file can have.
const MAX_ENTRIES: usize = 1 << 23;
const SPARE_ENTRIES: usize = 1 << 16;

pub(crate) const TOO_LONG: ReadError = ReadError("a compressed stream unpacks to too much data");
const STRUCTURE_TOO_LONG: ReadError = ReadError("the file's object or cross-reference streams unpack to too much data");
const TOO_MUCH_WORK: ReadError = ReadError("the file's streams unpack to too much data");

/// The most memory the values parsed from one file take: about ten million
/// numbers or names. Many object numbers can name one large array.
const MAX_PARSED: usize = 1 << 30;
/// What a value in an allocation of its own takes beside its bytes.
const ALLOCATION: usize = 32;
/// An entry of the cross-reference table, in a hash table.
const ENTRY: usize = 48;

const TOO_MANY: ReadError = ReadError("the file's objects take too much memory");

/// The memory the included files of a job take together, as far as it is
/// not their own bytes: parsed values, cross-reference tables, and the
/// object streams kept.
#[derive(Debug)]
pub(crate) struct Budget {
    most: usize,
    used: std::sync::atomic::AtomicUsize,
    passed: std::sync::atomic::AtomicBool,
}

impl Budget {
    fn new(most: usize) -> Self {
        Self { most, used: Default::default(), passed: Default::default() }
    }

    fn take(&self, bytes: usize) -> Result<()> {
        use std::sync::atomic::Ordering;
        if self.used.fetch_add(bytes, Ordering::Relaxed) + bytes > self.most {
            self.passed.store(true, Ordering::Relaxed);
            return Err(TOO_MANY);
        }
        Ok(())
    }

    fn give_back(&self, bytes: usize) {
        self.used.fetch_sub(bytes, std::sync::atomic::Ordering::Relaxed);
    }

    /// The files took more than the job may.
    pub(crate) fn is_passed(&self) -> bool {
        self.passed.load(std::sync::atomic::Ordering::Relaxed)
    }
}

/// One file's part of it.
#[derive(Debug)]
struct Meter {
    budget: Arc<Budget>,
    parsed: std::sync::atomic::AtomicUsize,
    /// A limit was met: what was read since may lack objects.
    over: std::sync::OnceLock<ReadError>,
}

impl Meter {
    /// Before `bytes` more of memory are taken for parsed values.
    fn take(&self, bytes: usize) -> Result<()> {
        let parsed = self.parsed.fetch_add(bytes, std::sync::atomic::Ordering::Relaxed) + bytes;
        let taken = if parsed > MAX_PARSED { Err(TOO_MANY) } else { self.budget.take(bytes) };
        if taken.is_err() {
            let _ = self.over.set(TOO_MANY);
        }
        taken
    }

    /// Pushes onto a growing array of parsed values.
    fn push<T>(&self, items: &mut Vec<T>, item: T) -> Result<()> {
        if items.len() == items.capacity() {
            let more = items.capacity().max(4);
            self.take(more * std::mem::size_of::<T>())?;
            items.reserve_exact(more);
        }
        items.push(item);
        Ok(())
    }
}

/// The PDF files a job includes, each read once.
pub(crate) struct Files {
    pub(crate) budget: Arc<Budget>,
    /// By the place of the file's bytes, which each keeps.
    read: std::cell::RefCell<HashMap<usize, Arc<Contents>>>,
}

impl Files {
    /// `most`: the bytes the files may take together.
    pub(crate) fn new(most: usize) -> Self {
        Self { budget: Arc::new(Budget::new(most)), read: Default::default() }
    }

    /// The file as one of its own: what is copied from it is not shared
    /// with another PdfFile of the same bytes.
    pub(crate) fn read(&self, data: &Arc<[u8]>) -> Result<PdfFile> {
        let place = data.as_ptr() as usize;
        if let Some(contents) = self.read.borrow().get(&place).filter(|contents| Arc::ptr_eq(&contents.data, data)) {
            return Ok(PdfFile(contents.clone()));
        }
        let contents = Arc::new(Contents::parse(data.clone(), self.budget.clone())?);
        self.read.borrow_mut().insert(place, contents.clone());
        Ok(PdfFile(contents))
    }
}

#[cfg(test)]
thread_local! {
    /// MAX_WORK, or less for tests of what goes beyond it.
    pub(crate) static TEST_WORK: std::cell::Cell<usize> = const { std::cell::Cell::new(MAX_WORK) };
}

/// The work done for a file, and the first limit it met. The pages of one
/// file that a job includes share it.
/// Where work is counted, always before a later step can fail:
///
/// - PDF syntax (names, strings, numbers, white space, comments; tables,
///   trailers, offsets of object streams): Lexer::token and skip, when the
///   token is read, whether it is a right one or not. Values, also before
///   an array or dictionary turns out to have no end: Parser::object_from.
/// - The search for `endstream`: Lexer::endstream, found or not.
/// - Rows of cross-reference tables and streams: read_section, each. That
///   ends chains of /Prev and /XRefStm too; /Extends is not followed.
/// - A stream's bytes: decode_within, those read before the first filter,
///   those of each filter before the next one or the predictor, and the
///   whole allowance when it is exceeded. Its dictionary and /DecodeParms:
///   decode_within, before they are looked through. At most 16 filters.
/// - Object and cross-reference streams: structure, through decode_within.
/// - Font programs: builtin, through decode_within. Names of /CharSet and
///   /Differences, a font's descriptor, /Encoding and the dictionary of its
///   /FontFile3, replaced fonts: epdf_font.rs, before.
/// - Nodes of the page tree and of a name tree: before they are read.
/// - Decryption: Cipher::decrypt, with a total of its own, before; a kept
///   stream's copy in decode_within. The /CF and the parameters of a /Crypt
///   filter: taken_cipher, before. Trailers looked through for /Encrypt:
///   see_trailer, before.
/// - A file without a table: reconstruct, before it is searched; then its
///   objects as above.
#[derive(Debug, Default)]
pub(crate) struct Work {
    most: usize,
    done: std::sync::atomic::AtomicUsize,
    /// What was read since may lack objects.
    over: std::sync::OnceLock<ReadError>,
}

impl Work {
    /// Counts work: gives how much more there may be.
    pub(crate) fn take(&self, bytes: usize) -> Result<usize> {
        use std::sync::atomic::Ordering::Relaxed;
        // Not past the end of the numbers, however often it is asked.
        let add = |done: usize| done.saturating_add(bytes).min(self.most.saturating_add(1));
        let done = add(self.done.fetch_update(Relaxed, Relaxed, |done| Some(add(done))).unwrap_or(0));
        self.most.checked_sub(done).ok_or_else(|| self.fail(TOO_MUCH_WORK))
    }

    fn fail(&self, error: ReadError) -> ReadError {
        let _ = self.over.set(error);
        error
    }
}

/// An unpacked object stream: where each of its objects starts.
#[derive(Debug)]
struct ObjectStream {
    data: Vec<u8>,
    starts: Vec<usize>,
}

impl ObjectStream {
    fn size(&self) -> usize {
        self.data.len() + self.starts.capacity() * std::mem::size_of::<usize>()
    }
}

/// The most nodes of a page or name tree; one can name its kids again and
/// again.
const MAX_NODES: usize = 1 << 20;
/// The most names looked at in a name tree.
const MAX_NAMES: usize = 1 << 24;

/// A parser over a buffer; `objects` resolves stream lengths given by
/// reference.
struct Parser<'a, 'f> {
    lexer: Lexer<'a>,
    file: Option<&'f Contents>,
    /// The file's bytes, when the lexer reads them.
    source: Option<&'f Arc<[u8]>>,
    meter: &'f Meter,
    /// In an object of an encrypted file, outside object streams.
    crypt: Option<Encrypted<'f>>,
}

/// An object of an encrypted file: what its strings are encrypted with,
/// and what its stream's cipher is made from.
struct Encrypted<'f> {
    crypt: &'f Crypt,
    number: u32,
    generation: u16,
    strings: Option<Cipher>,
}

impl Parser<'_, '_> {
    fn object(&mut self) -> Result<Obj> {
        let token = self.lexer.token()?;
        self.object_from(token)
    }

    fn object_from(&mut self, token: Token) -> Result<Obj> {
        let _level = Level::enter()?;
        match token {
            Token::Obj(Obj::Int(number)) => {
                // number generation R
                let save = self.lexer.pos;
                if let Ok(Token::Obj(Obj::Int(generation))) = self.lexer.token() {
                    let after = self.lexer.pos;
                    if let Ok(Token::Keyword(word)) = self.lexer.token() {
                        if word == b"R" && number >= 0 && (0..=65_535).contains(&generation) {
                            return Ok(Obj::Ref(number as u32, generation as u16));
                        }
                    }
                    let _ = after;
                }
                self.lexer.pos = save;
                Ok(Obj::Int(number))
            }
            Token::Obj(mut obj) => {
                if let Obj::Str(bytes) | Obj::Name(bytes) | Obj::Real(_, bytes) = &obj {
                    self.meter.take(bytes.len() + ALLOCATION)?;
                    self.lexer.work.take(bytes.len().saturating_mul(KEPT_WORK))?;
                }
                if let (Obj::Str(text), Some(Encrypted { strings: Some(cipher), .. })) = (&mut obj, &self.crypt) {
                    *text = cipher.decrypt(text)?.into();
                }
                Ok(obj)
            }
            Token::ArrayStart => {
                self.meter.take(ALLOCATION + std::mem::size_of::<Vec<Obj>>())?;
                let mut items = Vec::new();
                loop {
                    let token = self.lexer.token()?;
                    self.lexer.work.take(VALUE_WORK)?;
                    if token == Token::ArrayEnd {
                        return Ok(Obj::Array(Arc::new(items)));
                    }
                    let item = self.object_from(token)?;
                    self.meter.push(&mut items, item)?;
                }
            }
            Token::DictStart => {
                self.meter.take(ALLOCATION + std::mem::size_of::<Dict>())?;
                let mut entries = Vec::new();
                loop {
                    let token = self.lexer.token()?;
                    let key = match token {
                        Token::DictEnd => break,
                        Token::Obj(Obj::Name(name)) => name,
                        _ => return Err(ReadError("dictionary key is not a name")),
                    };
                    self.meter.take(key.len() + ALLOCATION)?;
                    self.lexer.work.take(2 * VALUE_WORK)?;
                    let value = self.object()?;
                    self.meter.push(&mut entries, (key, value))?;
                }
                let mut dict = Dict(entries);
                // A stream follows its dictionary.
                let save = self.lexer.pos;
                self.lexer.skip()?;
                if self.lexer.data[self.lexer.pos..].starts_with(b"stream") {
                    let mut start = self.lexer.pos + 6;
                    if self.lexer.data.get(start) == Some(&b'\r') {
                        start += 1;
                    }
                    if self.lexer.data.get(start) == Some(&b'\n') {
                        start += 1;
                    }
                    let declared = match dict.get(b"Length") {
                        Some(Obj::Int(length)) => Some(*length),
                        Some(reference @ Obj::Ref(..)) => {
                            self.file.and_then(|file| match file.resolve(reference) {
                                Ok(Obj::Int(length)) => Some(length),
                                _ => None,
                            })
                        }
                        _ => None,
                    };
                    let data = self.lexer.data;
                    let start = start.min(data.len());
                    let end = match declared {
                        Some(length)
                            if length >= 0
                                && length as usize <= data.len().saturating_sub(start)
                                && find(&data[start + length as usize..data.len().min(start + length as usize + 72)], b"endstream").is_some() =>
                        {
                            start + length as usize
                        }
                        _ => {
                            // xpdf recovers a wrong /Length by searching.
                            let at = self.lexer.endstream(start)?.ok_or(ReadError("missing endstream"))?;
                            let mut end = start + at;
                            if end > start && data[end - 1] == b'\n' {
                                end -= 1;
                            }
                            if end > start && data[end - 1] == b'\r' {
                                end -= 1;
                            }
                            end
                        }
                    };
                    self.lexer.pos = end;
                    if let Some(at) = self.lexer.endstream(end)? {
                        self.lexer.pos = end + at + 9;
                    }
                    self.meter.take(ALLOCATION + std::mem::size_of::<Part>())?;
                    let cipher = self.stream_cipher(&mut dict)?;
                    let part = match self.source {
                        Some(source) => Part { data: source.clone(), from: start, to: end, cipher },
                        None => {
                            self.meter.take(end - start + ALLOCATION)?;
                            self.lexer.work.take((end - start).saturating_mul(KEPT_WORK))?;
                            Part { data: data[start..end].into(), from: 0, to: end - start, cipher }
                        }
                    };
                    return Ok(Obj::Stream(Arc::new(dict), Raw(Arc::new(part))));
                }
                self.lexer.pos = save;
                Ok(Obj::Dict(Arc::new(dict)))
            }
            Token::ArrayEnd | Token::DictEnd => Err(ReadError("unexpected delimiter")),
            Token::Keyword(_) => Err(ReadError("unexpected keyword")),
        }
    }

    /// A stream's cipher. Its /Crypt filter is taken from its dictionary:
    /// copied without encryption it has no meaning.
    fn stream_cipher(&self, dict: &mut Dict) -> Result<Option<Cipher>> {
        let Some(encrypted) = &self.crypt else { return Ok(None) };
        if matches!(dict.get(b"Type"), Some(Obj::Name(name)) if name.as_ref() == b"XRef") {
            return Ok(None);
        }
        let cipher = self.taken_cipher(encrypted, dict);
        if let Err(error) = &cipher {
            // Not as if the object were missing.
            let _ = self.meter.over.set(error.clone());
        }
        cipher
    }

    fn taken_cipher(&self, encrypted: &Encrypted<'_>, dict: &mut Dict) -> Result<Option<Cipher>> {
        let Encrypted { crypt, number, generation, .. } = encrypted;
        let resolve = |value: &Obj| self.file.and_then(|file| file.resolve(value).ok()).unwrap_or(Obj::Null);
        // One value, or an array of them.
        let list = |key: &[u8]| match dict.get(key).map(resolve) {
            None | Some(Obj::Null) => Ok(Vec::new()),
            Some(Obj::Array(items)) if items.len() > MAX_FILTERS => Err(TOO_MANY_FILTERS),
            Some(Obj::Array(items)) => Ok(items.to_vec()),
            Some(other) => Ok(vec![other]),
        };
        let mut filters = list(b"Filter")?;
        let mut places = (0..filters.len()).filter(|&at| matches!(resolve(&filters[at]), Obj::Name(name) if name.as_ref() == b"Crypt"));
        let (place, more) = (places.next(), places.next());
        let Some(place) = place else { return crypt.stream_cipher(None, *number, *generation) };
        // Both the encryption dictionary's /CF and the parameters can be
        // long, and belong to many streams.
        self.lexer.work.take(crypt.filter_count().saturating_add(8).saturating_mul(2 * ENTRY_WORK))?;
        let mut parameters = list(b"DecodeParms")?;
        let own = parameters.get(place).map(resolve);
        if let Some(Obj::Dict(own)) = &own {
            self.lexer.work.take(own.0.len().saturating_mul(ENTRY_WORK))?;
        }
        let name = match own {
            Some(Obj::Dict(own)) => match own.get(b"Name").map(resolve) {
                Some(Obj::Name(name)) => Some(name),
                _ => None,
            },
            _ => None,
        };
        let name = name.as_deref().unwrap_or(b"Identity");
        // It has to be the first, and the only one; elsewhere it is only
        // harmless when it says what holds without it.
        if more.is_some() || (place > 0 && !crypt.is_default(name)) {
            return Err(PROTECTED);
        }
        filters.remove(place);
        if place < parameters.len() {
            parameters.remove(place);
        }
        for (key, value) in &mut dict.0 {
            match key.as_ref() {
                b"Filter" => *value = Obj::Array(Arc::new(std::mem::take(&mut filters))),
                b"DecodeParms" => *value = Obj::Array(Arc::new(std::mem::take(&mut parameters))),
                _ => {}
            }
        }
        crypt.stream_cipher(Some(name), *number, *generation)
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|window| window == needle)
}

/// The same for a name, whose slash is looked for first.
fn find_name(haystack: &[u8], name: &[u8]) -> Option<usize> {
    let mut from = 0;
    loop {
        from += haystack[from..].iter().position(|&byte| byte == b'/')?;
        if haystack[from..].starts_with(name) {
            return Some(from);
        }
        from += 1;
    }
}

fn rfind(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).rposition(|window| window == needle)
}

#[derive(Clone, Copy, Debug)]
enum Entry {
    Offset(usize),
    Compressed { stream: u32, index: u32 },
}

/// An included PDF file. Two of the same bytes share what was parsed.
#[derive(Debug)]
pub(crate) struct PdfFile(Arc<Contents>);

impl std::ops::Deref for PdfFile {
    type Target = Contents;
    fn deref(&self) -> &Contents {
        &self.0
    }
}

/// A parsed PDF file.
#[derive(Debug)]
pub(crate) struct Contents {
    data: Arc<[u8]>,
    entries: HashMap<u32, Entry>,
    trailer: Dict,
    cache: std::sync::Mutex<HashMap<u32, Obj>>,
    /// The object streams unpacked last, and their size.
    streams: std::sync::Mutex<(HashMap<u32, Arc<ObjectStream>>, usize)>,
    pub(crate) work: Arc<Work>,
    /// The file is encrypted; its password is empty.
    crypt: Option<Crypt>,
    /// The built-in encodings of Type 1 programs, by the object number of
    /// their /FontFile.
    builtins: std::sync::Mutex<HashMap<u32, Builtin>>,
    /// The page tree's leaves, when they were asked for.
    leaves: std::sync::OnceLock<Result<Arc<Vec<PdfPage>>>>,
    meter: Meter,
}

/// The glyph names of a font's 256 codes.
pub(crate) type Encoding = Vec<Option<Arc<[u8]>>>;
/// A font program's, when it could be read.
pub(crate) type Builtin = Option<Arc<Encoding>>;

/// A page with its inherited attributes resolved.
#[derive(Clone, Debug)]
pub(crate) struct PdfPage {
    pub(crate) reference: (u32, u16),
    pub(crate) dict: Arc<Dict>,
    pub(crate) resources: Option<Obj>,
    pub(crate) media_box: [f64; 4],
    pub(crate) crop_box: [f64; 4],
    pub(crate) bleed_box: [f64; 4],
    pub(crate) trim_box: [f64; 4],
    pub(crate) art_box: [f64; 4],
    pub(crate) rotate: i64,
}

impl PdfFile {
    #[cfg(test)]
    pub(crate) fn parse(data: Arc<[u8]>) -> Result<Self> {
        Files::new(usize::MAX).read(&data)
    }
}

impl Contents {
    /// The trailer's /Info, when it is an indirect object.
    pub(crate) fn info_ref(&self) -> Option<u32> {
        match self.trailer.get(b"Info") {
            Some(Obj::Ref(number, _)) => Some(*number),
            _ => None,
        }
    }

    fn parse(data: Arc<[u8]>, budget: Arc<Budget>) -> Result<Self> {
        #[cfg(not(test))]
        let most = MAX_WORK;
        #[cfg(test)]
        let most = TEST_WORK.with(std::cell::Cell::get);
        let most = data.len().saturating_mul(WORK_RATIO).saturating_add(most);
        let mut file = Self {
            data,
            entries: HashMap::new(),
            trailer: Dict::default(),
            cache: Default::default(),
            streams: Default::default(),
            work: Arc::new(Work { most, ..Work::default() }),
            crypt: None,
            builtins: Default::default(),
            leaves: Default::default(),
            meter: Meter { budget, parsed: Default::default(), over: Default::default() },
        };
        let damaged = file.read_xref().is_err() || file.trailer.get(b"Root").is_none();
        if damaged {
            // Without what a cross-reference stream over the limits says.
            file.meter.over = Default::default();
            let done = file.work.done.load(std::sync::atomic::Ordering::Relaxed).into();
            file.work = Arc::new(Work { most, done, over: Default::default() });
            file.reconstruct().map_err(|error| file.within_limits().err().unwrap_or(error))?;
        }
        file.within_limits()?;
        file.decide_encryption(damaged)?;
        file.within_limits()?;
        Ok(file)
    }

    /// The file has an encryption dictionary, or should have the one that
    /// its trailer names.
    fn is_protected(&self) -> bool {
        !matches!(self.trailer.get(b"Encrypt"), None | Some(Obj::Null))
    }

    /// Every trailer and cross-reference stream but the newest comes here:
    /// /Encrypt and /ID count from any, the newest first. A file's objects
    /// are all encrypted or none is.
    fn see_trailer(&mut self, older: &Dict) {
        // Looked through for each of many sections; beyond the limit the
        // file is refused.
        let entries = self.trailer.0.len().saturating_add(older.0.len());
        if self.work.take(entries.saturating_mul(ENTRY_WORK)).is_err() {
            return;
        }
        for key in [&b"Encrypt"[..], b"ID"] {
            if let (None | Some(Obj::Null), Some(value)) = (self.trailer.get(key), older.get(key)) {
                let value = value.clone();
                self.trailer.0.retain(|(name, _)| name.as_ref() != key);
                self.trailer.0.push((key.into(), value));
            }
        }
    }

    /// The one decision whether the file is encrypted, when all of its
    /// trailers that are in use were seen.
    fn decide_encryption(&mut self, damaged: bool) -> Result<()> {
        if !self.is_protected() {
            return if self.unused_encryption(damaged) { Err(PROTECTED) } else { Ok(()) };
        }
        self.crypt = Some(self.read_crypt()?);
        // What was read without it.
        self.cache = Default::default();
        let (_, size) = std::mem::take(&mut *self.streams.lock().unwrap());
        self.meter.budget.give_back(size);
        Ok(())
    }

    /// Whether the file has an /Encrypt that no trailer in use led to. It
    /// can belong to another PDF, attached as it is: a sound file's counts
    /// only when it names an encryption dictionary among the file's own
    /// objects. In a damaged file nobody can tell, so any does, and the
    /// dictionary itself too.
    fn unused_encryption(&self, damaged: bool) -> bool {
        for (count, at) in self.words(b"/Encrypt").enumerate() {
            if count == MAX_WORDS {
                return damaged;
            }
            let lexer = Lexer { data: &self.data[..self.data.len().min(at + MAX_DIRECT)], pos: at, work: &self.work };
            let value = Parser { lexer, file: None, source: None, meter: &self.meter, crypt: None }.object();
            let counts = match &value {
                Ok(Obj::Ref(..) | Obj::Dict(_)) if damaged => true,
                Ok(reference @ Obj::Ref(..)) => {
                    matches!(self.resolve(reference), Ok(Obj::Dict(dict)) if dict.get(b"Filter").is_some() && dict.get(b"P").is_some())
                }
                _ => false,
            };
            if counts {
                return true;
            }
        }
        damaged && self.words(b"/Standard").any(|at| self.data[..at - b"/Standard".len()].trim_ascii_end().ends_with(b"/Filter"))
    }

    /// Where the file has this name; the places after it.
    fn words<'s>(&'s self, name: &'static [u8]) -> impl Iterator<Item = usize> + 's {
        let mut from = 0;
        std::iter::from_fn(move || loop {
            let at = from + find_name(&self.data[from..], name)? + name.len();
            from = at;
            if self.data.get(at).is_none_or(|byte| !byte.is_ascii_alphanumeric()) {
                return Some(at);
            }
        })
    }

    /// The encryption dictionary, whose own strings are not encrypted.
    fn read_crypt(&self) -> Result<Crypt> {
        let Some(Obj::Dict(dict)) = self.resolved(&self.trailer, b"Encrypt") else { return Err(PROTECTED) };
        let direct = |dict: &Dict| {
            let entry = |(key, value): &(Arc<[u8]>, Obj)| (key.clone(), self.resolve(value).unwrap_or(Obj::Null));
            self.meter.take(dict.0.len() * std::mem::size_of::<(Arc<[u8]>, Obj)>())?;
            Ok(Dict(dict.0.iter().map(entry).collect()))
        };
        let id = match self.resolved(&self.trailer, b"ID") {
            Some(Obj::Array(items)) => items.first().map(|id| self.resolve(id)),
            _ => None,
        };
        match id {
            Some(Ok(Obj::Str(id))) => Crypt::new(&direct(&dict)?, &id, self.data.len()),
            _ => Crypt::new(&direct(&dict)?, b"", self.data.len()),
        }
    }

    /// An error when a compressed stream of the file was not read for its
    /// size, perhaps behind something that then counted as missing.
    pub(crate) fn within_limits(&self) -> Result<()> {
        self.work.over.get().or(self.meter.over.get()).map_or(Ok(()), |error| Err(error.clone()))?;
        self.crypt.as_ref().map_or(Ok(()), Crypt::within_limits)
    }

    /// Unpacks a cross-reference or object stream.
    fn structure(&self, dict: &Dict, raw: &Raw, file: Option<&Contents>) -> Result<Vec<u8>> {
        let data = decode_within(dict, raw.data()?, file, MAX_STRUCTURE, Some((&self.work, STRUCTURE_WORK)));
        data.map_err(|error| if error == TOO_LONG { self.work.fail(STRUCTURE_TOO_LONG) } else { error })
    }

    /// Before a dictionary is looked through, which can be a long one that
    /// many objects name.
    pub(crate) fn take_entries(&self, dict: &Dict) -> Result<()> {
        self.work.take(dict.0.len().saturating_add(8).saturating_mul(ENTRY_WORK)).map(|_| ())
    }

    /// Before this many glyph names of a font's dictionaries are read.
    pub(crate) fn take_names(&self, count: usize) -> Result<()> {
        self.work.take(count.saturating_mul(NAME_WORK)).map(|_| ())
    }

    /// The encoding that `read` finds in a font program, read once for all
    /// fonts that name the same object.
    pub(crate) fn builtin(&self, value: Option<&Obj>, dict: &Dict, raw: &Raw, read: impl FnOnce(&[u8]) -> Encoding) -> Builtin {
        let number = if let Some(Obj::Ref(number, _)) = value { Some(*number) } else { None };
        if let Some(known) = number.and_then(|number| self.builtins.lock().unwrap().get(&number).cloned()) {
            return known;
        }
        let program = decode_within(dict, raw.data().ok()?, Some(self), inflate::limit(raw.len()).min(MAX_FONT), Some((&self.work, FONT_WORK)));
        if program == Err(TOO_LONG) {
            self.work.fail(TOO_LONG);
        }
        let encoding = program.ok().map(|program| Arc::new(read(&program)));
        let names = encoding.as_deref().map_or(0, |names| names.iter().map(|name| 16 + name.as_ref().map_or(0, |name| name.len() + ALLOCATION)).sum());
        self.meter.take(ENTRY + names).ok()?;
        if let Some(number) = number {
            self.builtins.lock().unwrap().insert(number, encoding.clone());
        }
        encoding
    }

    fn object_stream(&self, number: u32) -> Result<Arc<ObjectStream>> {
        if let Some(stream) = self.streams.lock().unwrap().0.get(&number) {
            return Ok(stream.clone());
        }
        let Obj::Stream(dict, raw) = self.object(number)? else {
            return Err(ReadError("object stream expected"));
        };
        let data = self.structure(&dict, &raw, Some(self))?;
        let integer = |key: &[u8]| match dict.get(key) {
            Some(Obj::Int(value)) => usize::try_from(*value).unwrap_or(usize::MAX),
            _ => 0,
        };
        let (count, first) = (integer(b"N"), integer(b"First"));
        let mut lexer = Lexer { data: &data, pos: 0, work: &self.work };
        let mut starts = Vec::new();
        while starts.len() < count {
            let Ok(Token::Obj(Obj::Int(_))) = lexer.token() else { break };
            let Ok(Token::Obj(Obj::Int(relative))) = lexer.token() else { break };
            starts.push(first.saturating_add(usize::try_from(relative).unwrap_or(usize::MAX)));
        }
        let stream = Arc::new(ObjectStream { data, starts });
        let mut kept = self.streams.lock().unwrap();
        let budget = &self.meter.budget;
        if kept.1 + stream.size() > KEPT_STREAMS {
            budget.give_back(kept.1);
            *kept = Default::default();
        }
        kept.1 += stream.size();
        if budget.take(stream.size()).is_err() {
            let _ = self.meter.over.set(TOO_MANY);
            return Err(TOO_MANY);
        }
        kept.0.insert(number, stream.clone());
        Ok(stream)
    }

    fn read_xref(&mut self) -> Result<()> {
        let (data, work) = (self.data.clone(), self.work.clone());
        let tail_start = data.len().saturating_sub(1024);
        let at = rfind(&data[tail_start..], b"startxref").ok_or(ReadError("no startxref"))? + tail_start;
        let mut lexer = Lexer { data: &data, pos: at + 9, work: &work };
        let Token::Obj(Obj::Int(mut offset)) = lexer.token()? else {
            return Err(ReadError("bad startxref"));
        };
        let mut seen = std::collections::HashSet::new();
        let mut first = true;
        loop {
            if offset < 0 || offset as usize >= data.len() || !seen.insert(offset) {
                return Err(ReadError("bad xref offset"));
            }
            let trailer = self.read_section(offset as usize)?;
            if first {
                self.trailer = trailer.clone();
                first = false;
            } else {
                self.see_trailer(&trailer);
            }
            // A hybrid file's XRefStm comes before its own section's /Prev.
            if let Some(Obj::Int(stream)) = trailer.get(b"XRefStm") {
                if let Ok(older) = self.read_section(*stream as usize) {
                    self.see_trailer(&older);
                }
            }
            match trailer.get(b"Prev") {
                Some(Obj::Int(previous)) => offset = *previous,
                _ => return Ok(()),
            }
        }
    }

    /// One cross-reference section; entries already read (from a later
    /// section) win.
    fn read_section(&mut self, offset: usize) -> Result<Dict> {
        let before = self.entries.len();
        let trailer = self.read_entries(offset);
        self.meter.take((self.entries.len() - before) * ENTRY)?;
        trailer
    }

    fn read_entries(&mut self, offset: usize) -> Result<Dict> {
        let (data, work) = (self.data.clone(), self.work.clone());
        if offset >= data.len() {
            return Err(ReadError("bad xref offset"));
        }
        let mut lexer = Lexer { data: &data, pos: offset, work: &work };
        lexer.skip()?;
        if data[lexer.pos..].starts_with(b"xref") {
            lexer.pos += 4;
            loop {
                let token = lexer.token()?;
                match token {
                    Token::Keyword(word) if word == b"trailer" => break,
                    Token::Obj(Obj::Int(start)) => {
                        let Token::Obj(Obj::Int(count)) = lexer.token()? else {
                            return Err(ReadError("bad xref subsection"));
                        };
                        for number in start..start.saturating_add(count) {
                            work.take(VALUE_WORK)?;
                            let Token::Obj(Obj::Int(position)) = lexer.token()? else {
                                return Err(ReadError("bad xref entry"));
                            };
                            let _generation = lexer.token()?;
                            let Token::Keyword(kind) = lexer.token()? else {
                                return Err(ReadError("bad xref entry"));
                            };
                            if kind == b"n" && position > 0 {
                                self.entries.entry(number as u32).or_insert(Entry::Offset(position as usize));
                            } else {
                                self.entries.entry(number as u32).or_insert(Entry::Offset(0));
                            }
                        }
                    }
                    _ => return Err(ReadError("bad xref table")),
                }
            }
            let mut parser = Parser { lexer, file: None, source: None, meter: &self.meter, crypt: None };
            match parser.object()? {
                Obj::Dict(dict) => Ok((*dict).clone()),
                _ => Err(ReadError("bad trailer")),
            }
        } else {
            // An xref stream: "n g obj << ... >> stream".
            let mut parser = Parser { lexer, file: None, source: None, meter: &self.meter, crypt: None };
            let _number = parser.lexer.token()?;
            let _generation = parser.lexer.token()?;
            let _obj = parser.lexer.token()?;
            let Obj::Stream(dict, raw) = parser.object()? else {
                return Err(ReadError("bad xref stream"));
            };
            let decoded = self.structure(&dict, &raw, None)?;
            let widths: Vec<usize> = match dict.get(b"W") {
                Some(Obj::Array(items)) => items.iter().map(|item| item.number().unwrap_or(0.0) as usize).collect(),
                _ => return Err(ReadError("xref stream without /W")),
            };
            if widths.len() != 3 || widths.iter().any(|&width| width > 8) {
                return Err(ReadError("bad /W"));
            }
            let size = match dict.get(b"Size") {
                Some(Obj::Int(size)) => *size,
                _ => 0,
            };
            let index: Vec<i64> = match dict.get(b"Index") {
                Some(Obj::Array(items)) => items.iter().map(|item| item.number().unwrap_or(0.0) as i64).collect(),
                _ => vec![0, size],
            };
            let row = widths.iter().sum::<usize>();
            let mut rows = decoded.chunks_exact(row.max(1));
            for pair in index.chunks(2) {
                let [start, count] = pair else { break };
                for number in *start..start.saturating_add(*count) {
                    let Some(entry) = rows.next() else { break };
                    work.take(ENTRY_WORK)?;
                    if self.entries.len() >= MAX_ENTRIES.min(data.len() + SPARE_ENTRIES) {
                        return Err(ReadError("too many objects"));
                    }
                    let field = |from: usize, width: usize, default: u64| {
                        if width == 0 {
                            default
                        } else {
                            entry[from..from + width].iter().fold(0u64, |value, byte| value << 8 | u64::from(*byte))
                        }
                    };
                    let kind = field(0, widths[0], 1);
                    let second = field(widths[0], widths[1], 0);
                    let third = field(widths[0] + widths[1], widths[2], 0);
                    let entry = match kind {
                        1 => Entry::Offset(second as usize),
                        2 => Entry::Compressed { stream: second as u32, index: third as u32 },
                        _ => Entry::Offset(0),
                    };
                    self.entries.entry(number as u32).or_insert(entry);
                }
            }
            Ok((*dict).clone())
        }
    }

    /// xpdf's constructXRef: every "n g obj" in the file, and the last
    /// trailer dictionary or the catalog found.
    fn reconstruct(&mut self) -> Result<()> {
        let (data, work) = (self.data.clone(), self.work.clone());
        self.entries.clear();
        // Two searches through the file.
        work.take(data.len().saturating_mul(2))?;
        let mut position = 0;
        let mut root = None;
        while let Some(at) = find(&data[position..], b" obj") {
            let end = position + at;
            // Walk back over "n g".
            let mut start = end;
            let mut fields = 0;
            while fields < 2 {
                while start > 0 && data[start - 1] == b' ' {
                    start -= 1;
                }
                let digits_end = start;
                while start > 0 && data[start - 1].is_ascii_digit() {
                    start -= 1;
                }
                if start == digits_end {
                    break;
                }
                fields += 1;
            }
            if fields == 2 {
                let text = String::from_utf8_lossy(&data[start..end]).into_owned();
                if let Some(number) = text.split_whitespace().next().and_then(|n| n.parse::<u32>().ok()) {
                    self.entries.insert(number, Entry::Offset(start));
                }
            }
            position = end + 4;
        }
        self.meter.take(self.entries.len() * ENTRY)?;
        // The last trailer, with what the older ones say of encryption.
        let read = std::mem::take(&mut self.trailer);
        let mut end = data.len();
        for index in 0..MAX_TRAILERS {
            let Some(at) = rfind(&data[..end], b"trailer") else { break };
            end = at;
            let mut parser = Parser { lexer: Lexer { data: &data, pos: at + 7, work: &work }, file: None, source: None, meter: &self.meter, crypt: None };
            if let Ok(Obj::Dict(dict)) = parser.object() {
                if index == 0 {
                    self.trailer = (*dict).clone();
                } else {
                    self.see_trailer(&dict);
                }
            }
        }
        self.see_trailer(&read);
        if self.trailer.get(b"Root").is_none() {
            let mut numbers: Vec<u32> = self.entries.keys().copied().collect();
            numbers.sort_unstable();
            for number in numbers {
                let object = self.object(number);
                // A cross-reference stream is a trailer too.
                if let Ok(Obj::Stream(dict, _)) = &object {
                    if matches!(dict.get(b"Type"), Some(Obj::Name(name)) if name.as_ref() == b"XRef") {
                        self.see_trailer(dict);
                    }
                }
                if let Ok(Obj::Dict(dict)) = object {
                    // Nor does anything name an encryption dictionary when
                    // the file ends before its trailer.
                    if matches!(dict.get(b"Filter"), Some(Obj::Name(name)) if name.as_ref() == b"Standard")
                        && self.trailer.get(b"Encrypt").is_none()
                        && [b"O", b"U"].iter().all(|key| matches!(dict.get(*key), Some(Obj::Str(_))))
                    {
                        self.trailer.0.push((b"Encrypt".as_slice().into(), Obj::Ref(number, 0)));
                    }
                    if matches!(dict.get(b"Type"), Some(Obj::Name(name)) if name.as_ref() == b"Catalog") {
                        root = Some(number);
                    }
                }
            }
            // An encrypted file's catalog can be in an encrypted stream.
            let root = root.ok_or_else(|| if self.is_protected() { PROTECTED } else { ReadError("no catalog") })?;
            self.trailer.0.push((b"Root".as_slice().into(), Obj::Ref(root, 0)));
        }
        Ok(())
    }

    pub(crate) fn object(&self, number: u32) -> Result<Obj> {
        if let Some(cached) = self.cache.lock().unwrap().get(&number) {
            return Ok(cached.clone());
        }
        // Not one more token for each object of a file that is refused.
        self.within_limits()?;
        let _level = Level::enter()?;
        let object = match self.entries.get(&number) {
            None | Some(Entry::Offset(0)) => Obj::Null,
            Some(&Entry::Offset(offset)) => {
                let mut parser = Parser { lexer: Lexer { data: &self.data, pos: offset, work: &self.work }, file: Some(self), source: Some(&self.data), meter: &self.meter, crypt: None };
                let _number = parser.lexer.token()?;
                let generation = match parser.lexer.token()? {
                    Token::Obj(Obj::Int(generation)) => generation as u16,
                    _ => 0,
                };
                parser.crypt = self.crypt.as_ref().map(|crypt| Encrypted { crypt, number, generation, strings: crypt.string_cipher(number, generation) });
                match parser.lexer.token()? {
                    Token::Keyword(word) if word == b"obj" => {}
                    _ => return Err(ReadError("object header expected")),
                }
                parser.object()?
            }
            Some(&Entry::Compressed { stream, index }) => {
                let stream = self.object_stream(stream)?;
                let start = *stream.starts.get(index as usize).ok_or(ReadError("object not in its stream"))?;
                let mut parser = Parser { lexer: Lexer { data: &stream.data, pos: start.min(stream.data.len()), work: &self.work }, file: Some(self), source: None, meter: &self.meter, crypt: None };
                parser.object()?
            }
        };
        self.meter.take(ENTRY + std::mem::size_of::<Obj>())?;
        self.cache.lock().unwrap().insert(number, object.clone());
        Ok(object)
    }

    pub(crate) fn resolve(&self, object: &Obj) -> Result<Obj> {
        let mut current = object.clone();
        for _ in 0..32 {
            match current {
                Obj::Ref(number, _) => current = self.object(number)?,
                other => return Ok(other),
            }
        }
        Err(ReadError("reference loop"))
    }

    fn resolved(&self, dict: &Dict, key: &[u8]) -> Option<Obj> {
        dict.get(key).and_then(|value| self.resolve(value).ok()).filter(|value| *value != Obj::Null)
    }

    /// The page tree's leaves in order, with Resources, MediaBox, CropBox
    /// and Rotate inherited as xpdf's PageAttrs inherits them.
    pub(crate) fn pages(&self) -> Result<Arc<Vec<PdfPage>>> {
        self.leaves.get_or_init(|| self.read_pages().map(Arc::new)).clone()
    }

    fn read_pages(&self) -> Result<Vec<PdfPage>> {
        let root = self.trailer.get(b"Root").ok_or(ReadError("no root"))?;
        let catalog = self.resolve(root)?;
        let catalog = catalog.dict().ok_or(ReadError("bad catalog"))?;
        let tree = catalog.get(b"Pages").ok_or(ReadError("no page tree"))?.clone();
        let mut pages = Vec::new();
        let inherited = Inherited { resources: None, media_box: None, crop_box: None, rotate: 0 };
        self.collect_pages(&tree, &inherited, &mut pages, 0, &mut 0)?;
        Ok(pages)
    }

    fn collect_pages(&self, node: &Obj, inherited: &Inherited, pages: &mut Vec<PdfPage>, depth: u32, nodes: &mut usize) -> Result<()> {
        *nodes += 1;
        if *nodes > MAX_NODES {
            return Err(ReadError("page tree too large"));
        }
        if depth > 64 {
            return Err(ReadError("page tree too deep"));
        }
        let reference = match node {
            Obj::Ref(number, generation) => (*number, *generation),
            _ => (0, 0),
        };
        let resolved = self.resolve(node)?;
        let (Obj::Dict(dict) | Obj::Stream(dict, _)) = &resolved else { return Ok(()) };
        self.take_entries(dict)?;
        let rect = |key: &[u8]| -> Option<[f64; 4]> {
            match self.resolved(dict, key)? {
                Obj::Array(items) if items.len() == 4 => {
                    let mut values = [0.0; 4];
                    for (slot, item) in values.iter_mut().zip(items.iter()) {
                        *slot = self.resolve(item).ok()?.number()?;
                    }
                    // xpdf normalizes so that x1 <= x2 and y1 <= y2.
                    if values[0] > values[2] {
                        values.swap(0, 2);
                    }
                    if values[1] > values[3] {
                        values.swap(1, 3);
                    }
                    Some(values)
                }
                _ => None,
            }
        };
        let here = Inherited {
            resources: self.resolved(dict, b"Resources").or_else(|| inherited.resources.clone()),
            media_box: rect(b"MediaBox").or(inherited.media_box),
            crop_box: rect(b"CropBox").or(inherited.crop_box),
            rotate: match self.resolved(dict, b"Rotate") {
                Some(value) => value.number().unwrap_or(0.0) as i64,
                None => inherited.rotate,
            },
        };
        let is_tree = matches!(self.resolved(dict, b"Type"), Some(Obj::Name(name)) if name.as_ref() == b"Pages")
            || dict.get(b"Kids").is_some();
        if is_tree {
            if let Some(Obj::Array(kids)) = self.resolved(dict, b"Kids") {
                for kid in kids.iter() {
                    self.collect_pages(kid, &here, pages, depth + 1, nodes)?;
                }
            }
            return Ok(());
        }
        // PageAttrs: the default MediaBox is US Letter; CropBox defaults
        // to it and is clipped to it; the other boxes default to the
        // CropBox and are clipped to the MediaBox.
        let media = here.media_box.unwrap_or([0.0, 0.0, 612.0, 792.0]);
        let clip = |r: [f64; 4]| [r[0].max(media[0]), r[1].max(media[1]), r[2].min(media[2]), r[3].min(media[3])];
        let crop = here.crop_box.map_or(media, clip);
        let other = |key: &[u8]| rect(key).map_or(crop, clip);
        let page = PdfPage {
            reference,
            dict: dict.clone(),
            resources: here.resources,
            media_box: media,
            crop_box: crop,
            bleed_box: other(b"BleedBox"),
            trim_box: other(b"TrimBox"),
            art_box: other(b"ArtBox"),
            rotate: here.rotate,
        };
        self.meter.push(pages, page)
    }

    /// A named destination's page (xpdf findDest, then findPage): the
    /// catalog's /Dests dictionary or the /Names /Dests name tree.
    pub(crate) fn find_dest_page(&self, name: &[u8]) -> Option<(u32, u16)> {
        let catalog = self.resolve(self.trailer.get(b"Root")?).ok()?;
        let catalog = catalog.dict()?;
        let mut dest = None;
        if let Some(Obj::Dict(dests)) = self.resolved(catalog, b"Dests") {
            dest = self.resolved(&dests, name);
        }
        if dest.is_none() {
            if let Some(Obj::Dict(names)) = self.resolved(catalog, b"Names") {
                if let Some(tree) = self.resolved(&names, b"Dests") {
                    dest = self.name_tree_lookup(&tree, name, 0, &mut (0, 0));
                }
            }
        }
        let dest = match dest? {
            Obj::Dict(dict) => self.resolved(&dict, b"D")?,
            other => other,
        };
        match dest {
            Obj::Array(items) => match items.first()? {
                Obj::Ref(number, generation) => Some((*number, *generation)),
                _ => None,
            },
            _ => None,
        }
    }

    /// `seen` counts the nodes and names looked at; a tree with too many is
    /// an error of the file (within_limits).
    fn name_tree_lookup(&self, node: &Obj, name: &[u8], depth: u32, seen: &mut (usize, usize)) -> Option<Obj> {
        seen.0 += 1;
        if seen.0 > MAX_NODES || seen.1 > MAX_NAMES {
            let _ = self.meter.over.set(ReadError("name tree too large"));
            return None;
        }
        if depth > 32 {
            return None;
        }
        let node = self.resolve(node).ok()?;
        let dict = node.dict()?;
        // A node can name itself, and a long array many times.
        self.take_entries(dict).ok()?;
        if let Some(Obj::Array(names)) = self.resolved(dict, b"Names") {
            seen.1 += names.len() / 2;
            self.work.take(names.len().saturating_mul(ENTRY_WORK)).ok()?;
            for pair in names.chunks(2) {
                if let [Obj::Str(key), value] = pair {
                    if key.as_ref() == name {
                        return self.resolve(value).ok();
                    }
                }
            }
        }
        if let Some(Obj::Array(kids)) = self.resolved(dict, b"Kids") {
            for kid in kids.iter() {
                if let Some(found) = self.name_tree_lookup(kid, name, depth + 1, seen) {
                    return Some(found);
                }
            }
        }
        None
    }
}

struct Inherited {
    resources: Option<Obj>,
    media_box: Option<[f64; 4]>,
    crop_box: Option<[f64; 4]>,
    rotate: i64,
}

/// A stream's data with its filters applied. Supports FlateDecode (with
/// PNG and TIFF predictors), ASCIIHexDecode and ASCII85Decode.
#[cfg(test)]
pub(crate) fn decode_stream(dict: &Dict, raw: &[u8], file: Option<&Contents>) -> Result<Vec<u8>> {
    decode_within(dict, raw.into(), file, inflate::limit(raw.len()), None)
}

/// The same; an error for more than `most` bytes, or than inflate::limit.
/// The bytes count for the file's total.
pub(crate) fn decode_up_to(dict: &Dict, raw: &Raw, file: Option<&Contents>, most: usize) -> Result<Vec<u8>> {
    let data = decode_within(dict, raw.data()?, file, inflate::limit(raw.len()).min(most), file.map(|file| (&*file.work, 1)));
    if let (Some(file), Err(TOO_LONG)) = (file, &data) {
        file.work.fail(TOO_LONG);
    }
    data
}

/// Decodes a stream; no step may give more than `most` bytes. `count`: the
/// file's work, and what a byte counts for it.
fn decode_within(dict: &Dict, raw: std::borrow::Cow<'_, [u8]>, file: Option<&Contents>, most: usize, count: Option<(&Work, usize)>) -> Result<Vec<u8>> {
    // How many bytes more there may be.
    let take = |bytes: usize| count.map_or(Ok(usize::MAX), |(work, factor)| work.take(bytes.saturating_mul(factor)).map(|left| left / factor));
    let entries = |dict: &Dict| count.map_or(Ok(0), |(work, _)| work.take(dict.0.len().saturating_add(8).saturating_mul(ENTRY_WORK)));
    // The bytes read, copied if they were encrypted; then those of each
    // step, before the next one.
    let mut left = take(raw.len())?;
    entries(dict)?;
    let resolve = |object: &Obj| match file {
        Some(file) => file.resolve(object).unwrap_or(Obj::Null),
        None => object.clone(),
    };
    let filters: Vec<Obj> = match dict.get(b"Filter").map(resolve) {
        None | Some(Obj::Null) => Vec::new(),
        Some(Obj::Array(items)) if items.len() > MAX_FILTERS => return Err(TOO_MANY_FILTERS),
        Some(Obj::Array(items)) => items.iter().map(resolve).collect(),
        Some(other) => vec![other],
    };
    let parameters: Vec<Obj> = match dict.get(b"DecodeParms").map(resolve) {
        None | Some(Obj::Null) => Vec::new(),
        Some(Obj::Array(items)) => items.iter().take(filters.len()).map(resolve).collect(),
        Some(other) => vec![other],
    };
    let mut data = raw.into_owned();
    for (index, filter) in filters.iter().enumerate() {
        let Obj::Name(name) = filter else {
            return Err(ReadError("bad filter"));
        };
        data = match name.as_ref() {
            b"FlateDecode" | b"Fl" => {
                let inflated = inflate::inflate_zlib(&data, true, most.min(left)).map_err(|error| match error {
                    // More than the file may still have: counted, that is
                    // the error.
                    inflate::InflateError::TooLong => take(most.min(left).saturating_add(1)).err().unwrap_or(TOO_LONG),
                    inflate::InflateError::Damaged => ReadError("bad flate data"),
                })?;
                match parameters.get(index) {
                    Some(Obj::Dict(parameters)) => {
                        // The predictor can refuse them.
                        take(inflated.len())?;
                        entries(parameters)?;
                        predict(inflated, parameters)?
                    }
                    _ => inflated,
                }
            }
            b"ASCIIHexDecode" | b"AHx" => {
                let digits: Vec<u8> = data
                    .iter()
                    .take_while(|&&byte| byte != b'>')
                    .filter(|byte| byte.is_ascii_hexdigit())
                    .map(|&byte| hex_value(byte))
                    .collect();
                digits.chunks(2).map(|pair| pair[0] << 4 | pair.get(1).copied().unwrap_or(0)).collect()
            }
            b"ASCII85Decode" | b"A85" => ascii85(&data),
            _ => return Err(ReadError("unsupported filter")),
        };
        left = take(data.len())?;
        if data.len() > most {
            return Err(TOO_LONG);
        }
    }
    Ok(data)
}

fn ascii85(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut group = Vec::with_capacity(5);
    for &byte in data {
        match byte {
            b'~' => break,
            b'z' if group.is_empty() => out.extend_from_slice(&[0; 4]),
            b'!'..=b'u' => {
                group.push(u32::from(byte - b'!'));
                if group.len() == 5 {
                    let value = group.iter().fold(0u32, |value, digit| value.wrapping_mul(85).wrapping_add(*digit));
                    out.extend_from_slice(&value.to_be_bytes());
                    group.clear();
                }
            }
            _ => {}
        }
    }
    if group.len() > 1 {
        let kept = group.len() - 1;
        while group.len() < 5 {
            group.push(84);
        }
        let value = group.iter().fold(0u32, |value, digit| value.wrapping_mul(85).wrapping_add(*digit));
        out.extend_from_slice(&value.to_be_bytes()[..kept]);
    }
    out
}

fn predict(data: Vec<u8>, parameters: &Dict) -> Result<Vec<u8>> {
    let integer = |key: &[u8], default: i64| match parameters.get(key) {
        Some(Obj::Int(value)) => *value,
        _ => default,
    };
    let predictor = integer(b"Predictor", 1);
    if predictor < 2 {
        return Ok(data);
    }
    let colors = integer(b"Colors", 1).max(1) as usize;
    let bits = integer(b"BitsPerComponent", 8).max(1) as usize;
    let columns = integer(b"Columns", 1).max(1) as usize;
    // A row longer than the data and 1 MiB is no row of it.
    let row = colors.checked_mul(bits).and_then(|pixel| pixel.checked_mul(columns)).map(|row| row.div_ceil(8));
    let row = row.filter(|&row| row <= data.len().max(1 << 20)).ok_or(ReadError("bad predictor"))?;
    let pixel = (colors * bits).div_ceil(8);
    if predictor == 2 {
        // TIFF predictor 2, for 8-bit components.
        let mut out = data;
        if bits == 8 {
            for line in out.chunks_mut(row) {
                for index in colors..line.len() {
                    line[index] = line[index].wrapping_add(line[index - colors]);
                }
            }
        }
        return Ok(out);
    }
    Ok(png_unfilter(data, row, pixel))
}

/// PNG row filters (each row starts with its filter type); a last row
/// that ends early goes on with zeros. Done in the data's own memory.
pub(crate) fn png_unfilter(mut data: Vec<u8>, row: usize, pixel: usize) -> Vec<u8> {
    let rows = data.len().div_ceil(row + 1);
    data.resize(rows * (row + 1), 0);
    let zeros = vec![0; row];
    for index in 0..rows {
        let (from, to) = (index * (row + 1), index * row);
        let kind = data[from];
        data.copy_within(from + 1..from + 1 + row, to);
        if index > 0 {
            let (above, line) = data.split_at_mut(to);
            png_unfilter_row(kind, &mut line[..row], &above[to - row..], pixel);
        } else {
            png_unfilter_row(kind, &mut data[..row], &zeros, pixel);
        }
    }
    data.truncate(rows * row);
    data
}

/// One row's filter `kind` undone; `above` is the row before it, zeros for
/// the first.
pub(crate) fn png_unfilter_row(kind: u8, line: &mut [u8], above: &[u8], pixel: usize) {
    for at in 0..line.len() {
        let (left, up_left) = if at >= pixel { (line[at - pixel], above[at - pixel]) } else { (0, 0) };
        let up = above[at];
        let add = match kind {
            1 => left,
            2 => up,
            3 => ((u16::from(left) + u16::from(up)) / 2) as u8,
            4 => {
                let p = i16::from(left) + i16::from(up) - i16::from(up_left);
                let (pa, pb, pc) = ((p - i16::from(left)).abs(), (p - i16::from(up)).abs(), (p - i16::from(up_left)).abs());
                if pa <= pb && pa <= pc {
                    left
                } else if pb <= pc {
                    up
                } else {
                    up_left
                }
            }
            _ => return,
        };
        line[at] = line[at].wrapping_add(add);
    }
}

/// Writes a direct object as PDF syntax; references go through `refer`.
pub(crate) fn write_object(object: &Obj, out: &mut Vec<u8>, refer: &mut dyn FnMut(u32, u16) -> usize) {
    match object {
        Obj::Null => out.extend_from_slice(b"null"),
        Obj::Bool(value) => out.extend_from_slice(if *value { b"true" } else { b"false" }),
        Obj::Int(value) => out.extend_from_slice(value.to_string().as_bytes()),
        Obj::Real(_, text) => out.extend_from_slice(text),
        Obj::Str(text) => write_string(text, out),
        Obj::Name(name) => write_name(name, out),
        Obj::Array(items) => {
            out.push(b'[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(b' ');
                }
                write_object(item, out, refer);
            }
            out.push(b']');
        }
        Obj::Dict(dict) => write_dict(dict, out, refer),
        Obj::Stream(dict, _) => write_dict(dict, out, refer),
        Obj::Ref(number, generation) => {
            let new = refer(*number, *generation);
            out.extend_from_slice(format!("{new} 0 R").as_bytes());
        }
    }
}

pub(crate) fn write_dict(dict: &Dict, out: &mut Vec<u8>, refer: &mut dyn FnMut(u32, u16) -> usize) {
    out.extend_from_slice(b"<<");
    for (key, value) in &dict.0 {
        write_name(key, out);
        out.push(b' ');
        write_object(value, out, refer);
    }
    out.extend_from_slice(b">>");
}

pub(crate) fn write_name(name: &[u8], out: &mut Vec<u8>) {
    out.push(b'/');
    for &byte in name {
        if byte <= b' ' || byte >= 0x7f || is_delimiter(byte) || byte == b'#' {
            out.extend_from_slice(format!("#{byte:02X}").as_bytes());
        } else {
            out.push(byte);
        }
    }
}

pub(crate) fn write_string(text: &[u8], out: &mut Vec<u8>) {
    out.push(b'(');
    for &byte in text {
        match byte {
            b'(' | b')' | b'\\' => {
                out.push(b'\\');
                out.push(byte);
            }
            b'\r' => out.extend_from_slice(b"\\r"),
            b'\n' => out.extend_from_slice(b"\\n"),
            _ => out.push(byte),
        }
    }
    out.push(b')');
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file of these objects, the first its catalog; no xref, so that it
    /// is reconstructed.
    fn file(objects: &[&str]) -> PdfFile {
        let mut text = String::from("%PDF-1.5\n");
        for (index, object) in objects.iter().enumerate() {
            text.push_str(&format!("{} 0 obj\n{object}\nendobj\n", index + 1));
        }
        text.push_str("trailer << /Root 1 0 R >>\nstartxref\n0\n%%EOF\n");
        PdfFile::parse(text.into_bytes().into()).unwrap()
    }

    /// Files that nest or name themselves without end give an error or an
    /// object, not a stack overflow or a loop.
    #[test]
    fn wild_files_end() {
        let deep = format!("{}{}", "[".repeat(1_000_000), "]".repeat(1_000_000));
        let dicts = "<< /A ".repeat(1_000_000);
        let read = file(&["<< /Pages 5 0 R >>", &deep, &dicts, "<< /Length 4 0 R >> stream\nabc\nendstream", "<< /Kids [5 0 R 5 0 R 5 0 R] >>"]);
        assert_eq!(read.object(2), Err(ReadError("objects nested too deep")));
        assert!(read.object(3).is_err());
        assert!(matches!(read.object(4), Ok(Obj::Stream(..))));
        assert!(read.pages().is_err());
        // The levels are given back.
        let good = format!("{}7{}", "[".repeat(200), "]".repeat(200));
        let own = file(&["<< /Pages 5 0 R >>", &good, "<< /Type /ObjStm /N 1 /First 4 /Length 9 >> stream\n4 0 [1 2]\nendstream"]);
        for _ in 0..300 {
            assert!(own.object(2).is_ok());
            own.cache.lock().unwrap().clear();
        }
        // An object stream that is in itself.
        let mut own = Arc::try_unwrap(own.0).unwrap();
        own.entries.insert(3, Entry::Compressed { stream: 3, index: 0 });
        assert!(own.object(3).is_err());
    }

    /// Decrypting an object stream counts, and is refused before it is done.
    #[test]
    fn work_on_encrypted_object_streams_is_limited() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/encrypted/dpx-128.pdf");
        for left in [100_000, 100] {
            let file = PdfFile::parse(std::fs::read(path).unwrap().into()).unwrap();
            let (&number, _) = file.entries.iter().find(|(_, entry)| matches!(entry, Entry::Compressed { .. })).unwrap();
            file.crypt.as_ref().unwrap().leave(left);
            assert_eq!(file.object(number).is_ok(), left > 100);
            assert_eq!(file.within_limits().is_ok(), left > 100);
        }
    }
}
