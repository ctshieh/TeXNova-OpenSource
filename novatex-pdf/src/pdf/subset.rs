// SPDX-License-Identifier: GPL-2.0-or-later
//
// Ported to Rust from parts of these files, and changed:
//   pdfTeX, writet1.c:
//     Copyright 1996-2023 Han The Thanh <thanh@pdftex.org>
//   pdfTeX, writefont.c:
//     Copyright 1996-2021 Han The Thanh, <thanh@pdftex.org>
// Changed by TeXNova between 2026-12-17 and 2026-12-31.
//! Type 1 font subsetting as pdfTeX's writet1.c does it: the program
//! keeps the glyphs a document shows (with .notdef and the parts of
//! `seac` accented glyphs) and the Subrs they call, unused Subrs become
//! a bare `return`, and the font is renamed with writefont.c's six-letter
//! subset tag (make_subset_tag: MD5 of the glyph names).

use std::collections::{BTreeSet, HashSet};

/// A subset font program and what its descriptor says about it.
pub(crate) struct Subset {
    /// TAG+FontName.
    pub(crate) name: String,
    /// The glyph names shown, sorted, as /CharSet lists them.
    pub(crate) charset: String,
    /// The lengths of the clear text, the encrypted private part and
    /// the (empty) trailer.
    pub(crate) lengths: [usize; 3],
    /// The program, zlib-compressed for /FlateDecode.
    pub(crate) packed: Vec<u8>,
    /// Its compress level, as pack_font takes it.
    pub(crate) level: u8,
}

const EEXEC_KEY: u16 = 55665;
const CHARSTRING_KEY: u16 = 4330;

fn decrypt(data: &[u8], key: u16, skip: usize) -> Vec<u8> {
    let mut r = key;
    let mut plain = Vec::with_capacity(data.len());
    for &cipher in data {
        plain.push(cipher ^ (r >> 8) as u8);
        r = u16::from(cipher).wrapping_add(r).wrapping_mul(52845).wrapping_add(22719);
    }
    plain.drain(..skip.min(plain.len()));
    plain
}

fn encrypt(plain: &[u8], key: u16) -> Vec<u8> {
    let mut r = key;
    plain
        .iter()
        .map(|&byte| {
            let cipher = byte ^ (r >> 8) as u8;
            r = u16::from(cipher).wrapping_add(r).wrapping_mul(52845).wrapping_add(22719);
            cipher
        })
        .collect()
}

/// One `dup i n RD <bytes> NP` or `/name n RD <bytes> ND` entry of the
/// decrypted private part: where its bytes are.
struct Entry {
    key: Vec<u8>,
    data: std::ops::Range<usize>,
}

/// The parsed private part of a font program.
pub(crate) struct Program {
    clear: Vec<u8>,
    private: Vec<u8>,
    font_name: String,
    len_iv: Option<usize>,
    /// RD, NP and ND as this font spells them.
    rd: Vec<u8>,
    np: Vec<u8>,
    /// Subrs: the count's bytes, the entries, where the array ends.
    subrs: Option<(std::ops::Range<usize>, Vec<Entry>, usize)>,
    /// CharStrings: the count's bytes, the entries, where they end, and
    /// the text after each entry's bytes (ND or `noaccess def`).
    charstrings: (std::ops::Range<usize>, Vec<Entry>, usize, Vec<u8>),
}

fn skip_space(data: &[u8], mut at: usize) -> usize {
    while data.get(at).is_some_and(|byte| byte.is_ascii_whitespace()) {
        at += 1;
    }
    at
}

fn token(data: &[u8], at: usize) -> (std::ops::Range<usize>, usize) {
    let start = skip_space(data, at);
    let mut end = start;
    while data.get(end).is_some_and(|byte| !byte.is_ascii_whitespace()) {
        end += 1;
    }
    (start..end, end)
}

fn integer(data: &[u8], at: usize) -> Option<(usize, std::ops::Range<usize>, usize)> {
    let (range, end) = token(data, at);
    let value = std::str::from_utf8(&data[range.clone()]).ok()?.parse().ok()?;
    Some((value, range, end))
}

/// `integer` for a count, which can be written as `132.` too.
fn count(data: &[u8], at: usize) -> Option<(usize, std::ops::Range<usize>, usize)> {
    integer(data, at).or_else(|| {
        let (range, end) = token(data, at);
        let value: f64 = std::str::from_utf8(&data[range.clone()]).ok()?.parse().ok()?;
        (0.0..=65536.0).contains(&value).then_some((value as usize, range, end))
    })
}

/// Where the entries of a list are looked for that begin with `mark`: at one
/// on the rest of the line, else on the lines after it, without comments.
fn first_entry(data: &[u8], at: usize, mark: &[u8]) -> usize {
    let next_line = rest_of_line(data, at);
    let mut position = at;
    loop {
        let (word, after) = token(data, position);
        if word.is_empty() || word.start >= next_line || data[word.clone()].starts_with(b"%") {
            break;
        }
        if data[word.clone()].starts_with(mark) {
            return position;
        }
        position = after;
    }
    position = next_line;
    while data.get(skip_space(data, position)) == Some(&b'%') {
        position = rest_of_line(data, position);
    }
    position
}

/// Where the entry begins whose bytes are at `data_start`: at its line, or at
/// its `mark` when the list's count, which ends at `from`, is on that line.
fn entry_start(data: &[u8], data_start: usize, mark: &[u8], from: usize) -> usize {
    let line = line_start(data, data_start);
    if line >= from {
        return line;
    }
    data[from..data_start].windows(mark.len()).rposition(|window| window == mark).map_or(data_start, |at| from + at)
}

/// Whether a program's encrypted part has glyphs and reaches its end, as
/// pdfTeX requires of one that is embedded whole.
pub(crate) fn has_its_end(segments: &[&[u8]], lengths: [usize; 3]) -> bool {
    let all = segments.concat();
    let private = all.get(lengths[0]..).and_then(|rest| rest.get(..lengths[1])).map(|part| decrypt(part, EEXEC_KEY, 4));
    private.is_some_and(|private| find(&private, b"/CharStrings", 0).is_some_and(|at| find(&private, b"closefile", at).is_some()))
}

fn find(data: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    data.get(from..)?.windows(needle.len()).position(|window| window == needle).map(|at| at + from)
}

/// `<len> RD <bytes>`: the bytes, and where the text after them starts.
fn binary(data: &[u8], at: usize) -> Option<(usize, std::ops::Range<usize>, std::ops::Range<usize>)> {
    let (length, _, after_length) = integer(data, at)?;
    let (rd, after_rd) = token(data, after_length);
    let start = after_rd + 1;
    let end = start.checked_add(length)?;
    (end <= data.len()).then_some((length, rd, start..end))
}

/// The rest of the line after an entry's bytes: " NP", " noaccess put".
fn rest_of_line(data: &[u8], at: usize) -> usize {
    let mut end = at;
    while data.get(end).is_some_and(|&byte| byte != b'\n' && byte != b'\r') {
        end += 1;
    }
    while data.get(end).is_some_and(|&byte| byte == b'\n' || byte == b'\r') {
        end += 1;
    }
    end
}

/// Whether a decrypted private part ends before its glyphs do, in XeTeX mode,
/// where nothing after them is needed. One that is only written in a way not
/// known here is not cut short.
pub(crate) fn is_cut_short(private: &[u8]) -> bool {
    let Some(at) = find(private, b"/CharStrings", 0) else { return true };
    let Some((_, _, after_count)) = integer(private, at + 12) else { return token(private, at + 12).1 == private.len() };
    let Some(begin) = find(private, b"begin", after_count) else { return true };
    let mut position = begin + 5;
    loop {
        let (word, after) = token(private, position);
        if word.is_empty() {
            return true;
        }
        if private[word.start] != b'/' {
            return after == private.len() && &private[word] != b"end";
        }
        let Some((length, _, after_length)) = integer(private, after) else { return token(private, after).1 == private.len() };
        let (_, after_rd) = token(private, after_length);
        position = (after_rd + 1).saturating_add(length);
        if position >= private.len() {
            return true;
        }
        position = rest_of_line(private, position);
    }
}

impl Program {
    pub(crate) fn parse(segments: &[&[u8]], lengths: [usize; 3]) -> Option<Self> {
        let all: Vec<u8> = segments.concat();
        let clear = all.get(..lengths[0])?.to_vec();
        let encrypted = all.get(lengths[0]..lengths[0] + lengths[1])?;
        let private = decrypt(encrypted, EEXEC_KEY, 4);
        let name_at = find(&clear, b"/FontName", 0)?;
        let (name, _) = token(&clear, name_at + 9);
        let font_name = std::str::from_utf8(&clear[name])
            .ok()?
            .strip_prefix('/')?
            .to_owned();
        let len_iv = match find(&private, b"/lenIV", 0) {
            Some(at) => {
                let (range, _) = token(&private, at + 6);
                let value: i32 = std::str::from_utf8(&private[range]).ok()?.parse().ok()?;
                usize::try_from(value).ok()
            }
            None => Some(4),
        };
        let mut rd = b"RD".to_vec();
        let mut np = b" NP".to_vec();
        let subrs = match find(&private, b"/Subrs", 0) {
            Some(at) => {
                let (_, count, after_count) = count(&private, at + 6)?;
                let mut position = first_entry(&private, after_count, b"dup");
                let mut entries = Vec::new();
                loop {
                    let (word, after) = token(&private, position);
                    if &private[word.clone()] != b"dup" {
                        break;
                    }
                    let (index, _, after_index) = integer(&private, after)?;
                    let (_, spelled, data) = binary(&private, after_index)?;
                    if entries.is_empty() {
                        rd = private[spelled].to_vec();
                        let end = rest_of_line(&private, data.end);
                        np = private[data.end..end].iter().copied().filter(|&byte| byte != b'\n' && byte != b'\r').collect();
                    }
                    entries.push(Entry { key: index.to_string().into_bytes(), data: data.clone() });
                    position = rest_of_line(&private, data.end);
                }
                Some((count, entries, position))
            }
            None => None,
        };
        let at = find(&private, b"/CharStrings", 0)?;
        let (_, count, after_count) = count(&private, at + 12)?;
        // Subsets are written in this order.
        if subrs.as_ref().is_some_and(|(_, _, end)| *end > count.start) {
            return None;
        }
        let begin = find(&private, b"begin", after_count)? + 5;
        let mut position = first_entry(&private, begin, b"/");
        let mut entries = Vec::new();
        let mut nd = b" ND".to_vec();
        loop {
            let (word, after) = token(&private, position);
            let Some(name) = private[word.clone()].strip_prefix(b"/") else { break };
            let (_, _, data) = binary(&private, after)?;
            if entries.is_empty() {
                let end = rest_of_line(&private, data.end);
                nd = private[data.end..end].iter().copied().filter(|&byte| byte != b'\n' && byte != b'\r').collect();
            }
            entries.push(Entry { key: name.to_vec(), data: data.clone() });
            position = rest_of_line(&private, data.end);
        }
        Some(Self {
            clear,
            private,
            font_name,
            len_iv,
            rd,
            np,
            subrs,
            charstrings: (count, entries, position, nd),
        })
    }

    /// The glyphs' names and charstrings, as the file has them.
    #[cfg(test)]
    pub(crate) fn glyphs(&self) -> std::collections::BTreeMap<Vec<u8>, Vec<u8>> {
        self.charstrings.1.iter().rev().map(|entry| (entry.key.clone(), self.private[entry.data.clone()].to_vec())).collect()
    }

    fn charstring(&self, data: &std::ops::Range<usize>) -> Vec<u8> {
        let bytes = &self.private[data.clone()];
        match self.len_iv {
            Some(skip) => decrypt(bytes, CHARSTRING_KEY, skip),
            None => bytes.to_vec(),
        }
    }

    /// The Subrs and seac glyphs a decrypted charstring uses. A Subr runs
    /// on its caller's stacks (hint replacement passes the Subr to call
    /// through Subr 4 in Blue Sky fonts), so each call is followed.
    fn mark(&self, code: &[u8], subrs: &mut HashSet<usize>, glyphs: &mut Vec<&'static str>) {
        let mut stack = Vec::new();
        let mut postscript = Vec::new();
        let mut budget = 100_000;
        self.run(code, &mut stack, &mut postscript, subrs, glyphs, 0, &mut budget);
    }

    /// Interprets `code`; true when the glyph ended (endchar or seac).
    #[allow(clippy::too_many_arguments)]
    fn run(
        &self,
        code: &[u8],
        stack: &mut Vec<i32>,
        postscript: &mut Vec<i32>,
        subrs: &mut HashSet<usize>,
        glyphs: &mut Vec<&'static str>,
        depth: usize,
        budget: &mut usize,
    ) -> bool {
        if depth > 32 || *budget == 0 {
            return true;
        }
        *budget -= 1;
        let mut at = 0;
        while at < code.len() {
            let byte = code[at];
            at += 1;
            match byte {
                32..=246 => stack.push(i32::from(byte) - 139),
                247..=250 => {
                    let Some(&next) = code.get(at) else { return true };
                    at += 1;
                    stack.push((i32::from(byte) - 247) * 256 + i32::from(next) + 108);
                }
                251..=254 => {
                    let Some(&next) = code.get(at) else { return true };
                    at += 1;
                    stack.push(-(i32::from(byte) - 251) * 256 - i32::from(next) - 108);
                }
                255 => {
                    let Some(bytes) = code.get(at..at + 4) else { return true };
                    at += 4;
                    stack.push(i32::from_be_bytes(bytes.try_into().unwrap()));
                }
                // callsubr
                10 => {
                    let Some(index) = stack.pop().and_then(|index| usize::try_from(index).ok()) else { return true };
                    subrs.insert(index);
                    let key = index.to_string();
                    let entry = self.subrs.as_ref().and_then(|(_, entries, _)| entries.iter().find(|entry| entry.key == key.as_bytes()));
                    if let Some(entry) = entry {
                        let called = self.charstring(&entry.data);
                        if self.run(&called, stack, postscript, subrs, glyphs, depth + 1, budget) {
                            return true;
                        }
                    }
                }
                // return
                11 => return false,
                // endchar
                14 => return true,
                12 => {
                    let Some(&escape) = code.get(at) else { return true };
                    at += 1;
                    match escape {
                        // seac
                        6 => {
                            if stack.len() >= 5 {
                                for code in [stack[stack.len() - 2], stack[stack.len() - 1]] {
                                    if let Some(name) = u8::try_from(code).ok().and_then(standard_encoding) {
                                        glyphs.push(name);
                                    }
                                }
                            }
                            return true;
                        }
                        // div
                        12 => {
                            let b = stack.pop().unwrap_or(1);
                            let a = stack.pop().unwrap_or(0);
                            stack.push(if b == 0 { 0 } else { a / b });
                        }
                        // callothersubr: its arguments go to the PostScript stack.
                        16 => {
                            let _ = stack.pop();
                            let count = stack.pop().and_then(|count| usize::try_from(count).ok()).unwrap_or(0);
                            for _ in 0..count {
                                postscript.push(stack.pop().unwrap_or(0));
                            }
                        }
                        // pop
                        17 => stack.push(postscript.pop().unwrap_or(0)),
                        _ => stack.clear(),
                    }
                }
                _ => stack.clear(),
            }
        }
        false
    }

    /// Its encrypted part reaches its end, as pdfTeX requires.
    pub(crate) fn is_whole(&self) -> bool {
        find(&self.private, b"closefile", self.charstrings.2).is_some()
    }

    /// The names of the glyphs it has.
    pub(crate) fn glyph_names(&self) -> HashSet<&[u8]> {
        self.charstrings.1.iter().map(|entry| entry.key.as_slice()).collect()
    }

    /// The program with the glyphs `shown` (by name), renamed with its
    /// subset tag; `taken` holds the tags already given in this PDF.
    /// `codes` are the codes shown and their glyph names, ascending.
    pub(crate) fn subset(&self, shown: &BTreeSet<&str>, codes: &[(u8, &str)], taken: &mut HashSet<String>, level: u8) -> Subset {
        let mut wanted: HashSet<Vec<u8>> = shown.iter().map(|name| name.as_bytes().to_vec()).collect();
        wanted.insert(b".notdef".to_vec());
        let mut subrs = HashSet::new();
        let mut accents = Vec::new();
        let (count_range, entries, charstrings_end, nd) = &self.charstrings;
        for entry in entries.iter().filter(|entry| wanted.contains(&entry.key)) {
            let code = self.charstring(&entry.data);
            self.mark(&code, &mut subrs, &mut accents);
        }
        // The parts of an accented letter (seac) are in the /CharSet too, but
        // the tag is of the glyphs shown.
        let mut listed = shown.clone();
        for name in accents {
            if entries.iter().any(|entry| entry.key == name.as_bytes()) {
                listed.insert(name);
            }
            if wanted.insert(name.as_bytes().to_vec()) {
                if let Some(entry) = entries.iter().find(|entry| entry.key == name.as_bytes()) {
                    let code = self.charstring(&entry.data);
                    self.mark(&code, &mut subrs, &mut Vec::new());
                }
            }
        }
        // writet1.c: Subrs 0 to 3 serve flex and hint replacement.
        subrs.extend(0..4);

        let private = &self.private;
        let mut out = Vec::with_capacity(private.len() / 4);
        let mut copied = 0;
        if let Some((subrs_count, subr_entries, subrs_end)) = &self.subrs {
            let last = subr_entries
                .iter()
                .filter_map(|entry| std::str::from_utf8(&entry.key).ok()?.parse::<usize>().ok())
                .filter(|index| subrs.contains(index))
                .max();
            let count = last.map_or(0, |last| last + 1);
            out.extend_from_slice(&private[..subrs_count.start]);
            out.extend_from_slice(count.to_string().as_bytes());
            let first = subr_entries.first().map_or(*subrs_end, |entry| entry_start(private, entry.data.start, b"dup", subrs_count.end));
            out.extend_from_slice(&private[subrs_count.end..first]);
            let mut plain = vec![0; self.len_iv.unwrap_or(0)];
            plain.push(11);
            let return_code = if self.len_iv.is_some() { encrypt(&plain, CHARSTRING_KEY) } else { vec![11] };
            for entry in subr_entries {
                let Ok(index) = std::str::from_utf8(&entry.key).unwrap_or("").parse::<usize>() else { continue };
                if index >= count {
                    continue;
                }
                let data: &[u8] = if subrs.contains(&index) { &private[entry.data.clone()] } else { &return_code };
                out.extend_from_slice(format!("dup {index} {} ", data.len()).as_bytes());
                out.extend_from_slice(&self.rd);
                out.push(b' ');
                out.extend_from_slice(data);
                out.extend_from_slice(&self.np);
                out.push(b'\n');
            }
            copied = *subrs_end;
        }
        out.extend_from_slice(&private[copied..count_range.start]);
        let kept: Vec<&Entry> = entries.iter().filter(|entry| wanted.contains(&entry.key)).collect();
        out.extend_from_slice(kept.len().to_string().as_bytes());
        let first = entries.first().map_or(*charstrings_end, |entry| entry_start(private, entry.data.start, b"/", count_range.end));
        out.extend_from_slice(&private[count_range.end..first]);
        for entry in kept {
            out.push(b'/');
            out.extend_from_slice(&entry.key);
            out.extend_from_slice(format!(" {} ", entry.data.len()).as_bytes());
            out.extend_from_slice(&self.rd);
            out.push(b' ');
            out.extend_from_slice(&private[entry.data.clone()]);
            out.extend_from_slice(nd);
            out.push(b'\n');
        }
        out.extend_from_slice(&private[*charstrings_end..]);

        let tag = subset_tag(shown, &self.font_name, taken);
        let name = format!("{tag}+{}", self.font_name);
        let mut clear = Vec::with_capacity(self.clear.len() + 7);
        let at = find(&self.clear, b"/FontName", 0).unwrap();
        let (old, _) = token(&self.clear, at + 9);
        clear.extend_from_slice(&self.clear[..old.start]);
        clear.push(b'/');
        clear.extend_from_slice(name.as_bytes());
        clear.extend_from_slice(&self.clear[old.end..]);
        let clear = subset_encoding(clear, codes);
        let mut plain = vec![0; 4];
        plain.extend_from_slice(&out);
        let charset = listed.iter().map(|name| format!("/{name}")).collect();
        // writet1.c ends the program at the encrypted part: no trailer.
        let private = encrypt(&plain, EEXEC_KEY);
        let lengths = [clear.len(), private.len(), 0];
        let mut program = clear;
        program.extend_from_slice(&private);
        Subset { name, charset, lengths, packed: super::pack_font(&program, level), level }
    }
}

/// writet1.c t1_subset_ascii_part: a built-in encoding array keeps the
/// codes shown only.
fn subset_encoding(clear: Vec<u8>, codes: &[(u8, &str)]) -> Vec<u8> {
    let Some(start) = find(&clear, b"/Encoding 256 array", 0) else { return clear };
    let Some(def) = find(&clear, b"readonly def", start) else { return clear };
    let end = rest_of_line(&clear, def + 12);
    let mut out = clear[..start].to_vec();
    out.extend_from_slice(b"/Encoding 256 array\n0 1 255 {1 index exch /.notdef put} for\n");
    for (code, name) in codes {
        out.extend_from_slice(format!("dup {code} /{name} put\n").as_bytes());
    }
    out.extend_from_slice(b"readonly def\n");
    out.extend_from_slice(&clear[end..]);
    out
}

/// Where the line holding `at` starts.
fn line_start(data: &[u8], at: usize) -> usize {
    data[..at].iter().rposition(|&byte| byte == b'\n' || byte == b'\r').map_or(0, |end| end + 1)
}

/// writefont.c make_subset_tag: MD5 of the glyph names, each followed by
/// a space, in strcmp order, then the font name and a collision counter.
impl Program {
    /// The tag `subset` would give the glyphs `shown` now, taking nothing.
    pub(crate) fn next_tag(&self, shown: &BTreeSet<&str>, taken: &HashSet<String>) -> String {
        let mut scratch = taken.clone();
        subset_tag(shown, &self.font_name, &mut scratch)
    }
}

fn subset_tag(shown: &BTreeSet<&str>, font_name: &str, taken: &mut HashSet<String>) -> String {
    for counter in 0_i32..100 {
        let mut text = Vec::new();
        for name in shown {
            text.extend_from_slice(name.as_bytes());
            text.push(b' ');
        }
        text.extend_from_slice(font_name.as_bytes());
        text.extend_from_slice(&counter.to_le_bytes());
        let digest = md5(&text);
        let mut a = [0_i32; 6];
        a[0] = digest[..13].iter().map(|&byte| i32::from(byte)).sum();
        for i in 1..6 {
            a[i] = a[i - 1] - i32::from(digest[i - 1]) + i32::from(digest[(i + 12) % 16]);
        }
        let tag: String = a.iter().map(|value| char::from(b'A' + value.rem_euclid(26) as u8)).collect();
        if taken.insert(tag.clone()) {
            return tag;
        }
    }
    unreachable!("a hundred subset tags collided")
}

pub(crate) fn md5(input: &[u8]) -> [u8; 16] {
    const SHIFTS: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 4, 11,
        16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    let constants: Vec<u32> = (0..64).map(|i| ((i as f64 + 1.0).sin().abs() * 4_294_967_296.0) as u32).collect();
    let mut state: [u32; 4] = [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476];
    let mut message = input.to_vec();
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&((input.len() as u64).wrapping_mul(8)).to_le_bytes());
    for block in message.chunks(64) {
        let words: Vec<u32> = block.chunks(4).map(|word| u32::from_le_bytes(word.try_into().unwrap())).collect();
        let [mut a, mut b, mut c, mut d] = state;
        for i in 0..64 {
            let (f, g) = match i / 16 {
                0 => ((b & c) | (!b & d), i),
                1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let rotated = a.wrapping_add(f).wrapping_add(constants[i]).wrapping_add(words[g]).rotate_left(SHIFTS[i]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(rotated);
        }
        state = [state[0].wrapping_add(a), state[1].wrapping_add(b), state[2].wrapping_add(c), state[3].wrapping_add(d)];
    }
    let mut digest = [0; 16];
    for (chunk, word) in digest.chunks_mut(4).zip(state) {
        chunk.copy_from_slice(&word.to_le_bytes());
    }
    digest
}

/// Adobe StandardEncoding, which `seac` names its parts by.
pub(crate) fn standard_encoding(code: u8) -> Option<&'static str> {
    const LOW: [&str; 95] = [
        "space", "exclam", "quotedbl", "numbersign", "dollar", "percent", "ampersand", "quoteright", "parenleft", "parenright",
        "asterisk", "plus", "comma", "hyphen", "period", "slash", "zero", "one", "two", "three", "four", "five", "six", "seven",
        "eight", "nine", "colon", "semicolon", "less", "equal", "greater", "question", "at", "A", "B", "C", "D", "E", "F", "G",
        "H", "I", "J", "K", "L", "M", "N", "O", "P", "Q", "R", "S", "T", "U", "V", "W", "X", "Y", "Z", "bracketleft",
        "backslash", "bracketright", "asciicircum", "underscore", "quoteleft", "a", "b", "c", "d", "e", "f", "g", "h", "i", "j",
        "k", "l", "m", "n", "o", "p", "q", "r", "s", "t", "u", "v", "w", "x", "y", "z", "braceleft", "bar", "braceright",
        "asciitilde",
    ];
    const HIGH: [(u8, &str); 54] = [
        (161, "exclamdown"), (162, "cent"), (163, "sterling"), (164, "fraction"), (165, "yen"), (166, "florin"), (167, "section"),
        (168, "currency"), (169, "quotesingle"), (170, "quotedblleft"), (171, "guillemotleft"), (172, "guilsinglleft"),
        (173, "guilsinglright"), (174, "fi"), (175, "fl"), (177, "endash"), (178, "dagger"), (179, "daggerdbl"),
        (180, "periodcentered"), (182, "paragraph"), (183, "bullet"), (184, "quotesinglbase"), (185, "quotedblbase"),
        (186, "quotedblright"), (187, "guillemotright"), (188, "ellipsis"), (189, "perthousand"), (191, "questiondown"),
        (193, "grave"), (194, "acute"), (195, "circumflex"), (196, "tilde"), (197, "macron"), (198, "breve"), (199, "dotaccent"),
        (200, "dieresis"), (202, "ring"), (203, "cedilla"), (205, "hungarumlaut"), (206, "ogonek"), (207, "caron"),
        (208, "emdash"), (225, "AE"), (227, "ordfeminine"), (232, "Lslash"), (233, "Oslash"), (234, "OE"), (235, "ordmasculine"),
        (241, "ae"), (245, "dotlessi"), (248, "lslash"), (249, "oslash"), (250, "oe"), (251, "germandbls"),
    ];
    match code {
        32..=126 => Some(LOW[usize::from(code - 32)]),
        _ => HIGH.iter().find(|(high, _)| *high == code).map(|(_, name)| *name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn md5_and_tags_match_pdftex() {
        let hex: String = md5(b"abc").iter().map(|byte| format!("{byte:02x}")).collect();
        assert_eq!(hex, "900150983cd24fb0d6963f7d28e17f72");
        // Tags from pdflatex's own output.
        let shown: BTreeSet<&str> = ["uniFF01", "uniFF08", "uniFF09", "uniFF0C", "uniFF1A", "uniFF1B", "uniFF1F"].into();
        assert_eq!(subset_tag(&shown, "bsmiuff", &mut HashSet::new()), "QWKQRN");
        let shown: BTreeSet<&str> = ["E", "b", "d", "g", "h", "i", "l", "n", "o", "s"].into();
        assert_eq!(subset_tag(&shown, "CMBX10", &mut HashSet::new()), "FHKAYM");
    }
}
