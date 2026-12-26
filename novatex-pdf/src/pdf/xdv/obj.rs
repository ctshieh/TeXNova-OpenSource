// SPDX-License-Identifier: GPL-2.0-or-later
//
// Ported to Rust from parts of these files, and changed:
//   dvipdfmx, pdfobj.c:
//     Copyright (C) 2002-2025 by Jin-Hwan Cho and Shunsaku Hirata, the dvipdfmx project team.
//     Copyright (C) 1998, 1999 by Mark A. Wicks <mwicks@kettering.edu>
// Changed by TeXNova between 2026-12-17 and 2026-12-18.
//! PDF objects and the file writer as xdvipdfmx writes them (pdfobj.c):
//! PDF 1.7, non-stream objects in compressed object streams, a
//! cross-reference stream, Flate at level 9.

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Obj {
    Null,
    Bool(bool),
    Num(f64),
    Str(Vec<u8>),
    Name(Vec<u8>),
    Array(Vec<Obj>),
    Dict(Dict),
    Ref(u32),
    /// A special's named object (@name), numbered when the document is written.
    User(u32),
}

impl Obj {
    pub fn name(name: &str) -> Obj {
        Obj::Name(name.as_bytes().to_vec())
    }

    pub fn as_dict(&self) -> Option<&Dict> {
        match self {
            Obj::Dict(dict) => Some(dict),
            _ => None,
        }
    }

    fn kind(&self) -> u8 {
        match self {
            Obj::Bool(_) => 1,
            Obj::Num(_) => 2,
            Obj::Str(_) => 3,
            Obj::Name(_) => 4,
            Obj::Array(_) => 5,
            Obj::Dict(_) => 6,
            Obj::Null => 8,
            Obj::Ref(_) | Obj::User(_) => 9,
        }
    }
}

/// A dictionary in insertion order; pdf_add_dict replaces in place.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Dict(pub Vec<(Vec<u8>, Obj)>);

impl Dict {
    pub fn new() -> Self {
        Self(Vec::new())
    }

    pub fn set(&mut self, key: &str, value: Obj) {
        self.set_bytes(key.as_bytes(), value);
    }

    pub fn set_bytes(&mut self, key: &[u8], value: Obj) {
        match self.0.iter_mut().find(|(name, _)| name == key) {
            Some((_, slot)) => *slot = value,
            None => self.0.push((key.to_vec(), value)),
        }
    }

    pub fn get(&self, key: &str) -> Option<&Obj> {
        self.0.iter().find(|(name, _)| name == key.as_bytes()).map(|(_, value)| value)
    }

    pub fn get_mut(&mut self, key: &[u8]) -> Option<&mut Obj> {
        self.0.iter_mut().find(|(name, _)| name == key).map(|(_, value)| value)
    }

    pub fn remove(&mut self, key: &str) {
        self.0.retain(|(name, _)| name != key.as_bytes());
    }

    /// pdf_merge_dict: keys of `other` added or replaced.
    pub fn merge(&mut self, other: &Dict) {
        for (key, value) in &other.0 {
            self.set_bytes(key, value.clone());
        }
    }
}

/// p_dtoa: at most `prec` decimals, trailing zeros and a leading zero
/// dropped.
pub(crate) fn dtoa(value: f64, prec: u32, out: &mut Vec<u8>) {
    const P: [i64; 10] = [1, 10, 100, 1000, 10000, 100000, 1000000, 10000000, 100000000, 1000000000];
    let start = out.len();
    let mut value = value;
    if value < 0.0 {
        value = -value;
        out.push(b'-');
    }
    let mut i = value.trunc();
    let f = value - i;
    let mut g = (f * P[prec as usize] as f64 + 0.5) as i32 as i64;
    if g == P[prec as usize] {
        g = 0;
        i += 1.0;
    }
    if i != 0.0 {
        out.extend(format!("{i:.0}").as_bytes());
    } else if g == 0 {
        out.truncate(start);
        out.push(b'0');
        return;
    }
    if g != 0 {
        out.push(b'.');
        let mut digits = vec![b'0'; prec as usize];
        let mut rest = g;
        for slot in digits.iter_mut().rev() {
            *slot = b'0' + (rest % 10) as u8;
            rest /= 10;
        }
        while digits.last() == Some(&b'0') {
            digits.pop();
        }
        out.extend(digits);
    }
}

/// zlib at level 9 with FlateDecode first among `dict`'s filters.
pub(crate) fn deflate(dict: &mut Dict, data: &[u8]) -> Vec<u8> {
    match dict.get_mut(b"Filter") {
        Some(Obj::Array(filters)) => filters.insert(0, Obj::name("FlateDecode")),
        Some(other) => *other = Obj::Array(vec![Obj::name("FlateDecode"), other.clone()]),
        None => dict.set("Filter", Obj::name("FlateDecode")),
    }
    miniz_oxide::deflate::compress_to_vec_zlib(data, 9)
}

/// Where objects go: the document, or a recording of one font's objects.
pub(crate) trait Sink {
    fn alloc(&mut self) -> u32;
    fn object(&mut self, label: u32, object: &Obj);
    fn stream(&mut self, label: u32, dict: Dict, data: &[u8], compress: bool);
}

impl Sink for Writer {
    fn alloc(&mut self) -> u32 {
        Writer::alloc(self)
    }
    fn object(&mut self, label: u32, object: &Obj) {
        Writer::object(self, label, object)
    }
    fn stream(&mut self, label: u32, dict: Dict, data: &[u8], compress: bool) {
        Writer::stream(self, label, dict, data, compress)
    }
}

/// Objects numbered from 0, compressed, to be written into any document.
#[derive(Default)]
pub(crate) struct Recording {
    labels: u32,
    pieces: Vec<(u32, Obj, Option<Vec<u8>>)>,
}

impl Sink for Recording {
    fn alloc(&mut self) -> u32 {
        self.labels += 1;
        self.labels - 1
    }
    fn object(&mut self, label: u32, object: &Obj) {
        self.pieces.push((label, object.clone(), None));
    }
    fn stream(&mut self, label: u32, mut dict: Dict, data: &[u8], compress: bool) {
        let data = if compress && !data.is_empty() { deflate(&mut dict, data) } else { data.to_vec() };
        self.pieces.push((label, Obj::Dict(dict), Some(data)));
    }
}

impl Recording {
    /// Writes the objects with new numbers; returns them by old number.
    pub fn replay(&self, pdf: &mut Writer) -> Vec<u32> {
        let labels: Vec<u32> = (0..self.labels).map(|_| pdf.alloc()).collect();
        fn remap(object: &Obj, labels: &[u32]) -> Obj {
            match object {
                Obj::Ref(label) => Obj::Ref(labels[*label as usize]),
                Obj::Array(items) => Obj::Array(items.iter().map(|item| remap(item, labels)).collect()),
                Obj::Dict(dict) => Obj::Dict(Dict(dict.0.iter().map(|(key, value)| (key.clone(), remap(value, labels))).collect())),
                other => other.clone(),
            }
        }
        for (label, object, data) in &self.pieces {
            let object = remap(object, &labels);
            match (data, object) {
                (Some(data), Obj::Dict(dict)) => pdf.stream_prepared(labels[*label as usize], dict, data),
                (_, object) => pdf.object(labels[*label as usize], &object),
            }
        }
        labels
    }

    pub fn size(&self) -> usize {
        self.pieces.iter().map(|(_, _, data)| data.as_ref().map_or(64, Vec::len)).sum()
    }
}

/// The first bytes of xdvipdfmx's PDF.
pub(crate) const HEADER: &[u8] = b"%PDF-1.7\n%\xe4\xf0\xed\xf8\n";

pub(crate) struct Writer {
    pub out: Vec<u8>,
    /// Per object number: (type, field 2, field 3).
    xref: Vec<(u8, u32, u16)>,
    objstm: Option<(u32, Vec<(u32, usize)>, Vec<u8>)>,
    line: usize,
    pub compress: bool,
}

const OBJSTM_MAX_OBJS: usize = 200;

impl Writer {
    pub fn new() -> Self {
        Self { out: HEADER.to_vec(), xref: vec![(0, 0, 0xffff)], objstm: None, line: 0, compress: true }
    }

    /// A document that starts with `data`, which begins with HEADER and
    /// holds objects 1..=offsets.len() at their offsets; a number without
    /// one is free unless written later.
    pub fn with_prefix(data: Vec<u8>, offsets: &[Option<usize>]) -> Self {
        let mut xref = vec![(0, 0, 0xffff)];
        xref.extend(offsets.iter().map(|offset| offset.map_or((0, 0, 0), |offset| (1, offset as u32, 0))));
        Self { out: data, xref, objstm: None, line: 0, compress: true }
    }

    /// pdf_label_obj: the next object number.
    pub fn alloc(&mut self) -> u32 {
        self.xref.push((0, 0, 0));
        (self.xref.len() - 1) as u32
    }

    /// A non-stream object, kept in the current object stream.
    pub fn object(&mut self, label: u32, object: &Obj) {
        let mut text = Vec::new();
        let mut line = 0;
        write_obj(&mut text, &mut line, object);
        self.object_bytes(label, &text);
    }

    /// A non-stream object's text, kept in the current object stream.
    pub fn object_bytes(&mut self, label: u32, object: &[u8]) {
        let mut text = object.to_vec();
        text.push(b'\n');
        if self.objstm.is_none() {
            let number = self.alloc();
            self.objstm = Some((number, Vec::new(), Vec::new()));
        }
        let (stream, entries, data) = self.objstm.as_mut().unwrap();
        let stream = *stream;
        let index = entries.len();
        entries.push((label, data.len()));
        data.extend(text);
        self.xref[label as usize] = (2, stream, index as u16);
        if index + 1 >= OBJSTM_MAX_OBJS {
            self.flush_objstm();
        }
    }

    fn flush_objstm(&mut self) {
        let Some((number, entries, data)) = self.objstm.take() else { return };
        let mut head = Vec::new();
        for (label, offset) in &entries {
            head.extend(format!("{label} {offset} ").as_bytes());
        }
        let mut dict = Dict::new();
        dict.set("Type", Obj::name("ObjStm"));
        dict.set("N", Obj::Num(entries.len() as f64));
        dict.set("First", Obj::Num(head.len() as f64));
        head.extend(data);
        self.stream(number, dict, &head, true);
    }

    /// A stream object, written directly.
    pub fn stream(&mut self, label: u32, mut dict: Dict, data: &[u8], compress: bool) {
        let compressed;
        let data = if compress && self.compress && !data.is_empty() {
            compressed = deflate(&mut dict, data);
            &compressed[..]
        } else {
            data
        };
        self.stream_prepared(label, dict, data);
    }

    /// A stream whose data is already filtered as `dict` says.
    pub fn stream_prepared(&mut self, label: u32, mut dict: Dict, data: &[u8]) {
        dict.set("Length", Obj::Num(data.len() as f64));
        self.xref[label as usize] = (1, self.out.len() as u32, 0);
        self.out.extend(format!("{label} 0 obj\n").as_bytes());
        write_obj(&mut self.out, &mut self.line, &Obj::Dict(dict));
        self.out.extend(b"\nstream\n");
        self.out.extend_from_slice(data);
        self.out.extend(b"\nendstream\nendobj\n");
        self.line = 0;
    }

    /// pdf_out_flush with a cross-reference stream.
    pub fn finish(mut self, root: u32, info: Option<u32>, id: [u8; 16]) -> Vec<u8> {
        self.flush_objstm();
        let xref = self.alloc();
        let start = self.out.len() as u32;
        let mut poslen = 1;
        let mut pos = start;
        while {
            pos >>= 8;
            pos != 0
        } {
            poslen += 1;
        }
        self.xref[xref as usize] = (1, start, 0);
        let mut data = Vec::new();
        for &(kind, field2, field3) in &self.xref {
            data.push(kind);
            for j in (0..poslen).rev() {
                data.push((field2 >> (8 * j)) as u8);
            }
            data.extend(field3.to_be_bytes());
        }
        let mut dict = Dict::new();
        dict.set("Type", Obj::name("XRef"));
        dict.set("Root", Obj::Ref(root));
        if let Some(info) = info {
            dict.set("Info", Obj::Ref(info));
        }
        dict.set("ID", Obj::Array(vec![Obj::Str(id.to_vec()), Obj::Str(id.to_vec())]));
        dict.set("Size", Obj::Num(self.xref.len() as f64));
        dict.set("W", Obj::Array(vec![Obj::Num(1.0), Obj::Num(f64::from(poslen)), Obj::Num(2.0)]));
        self.stream(xref, dict, &data, true);
        self.out.extend(format!("startxref\n{start}\n%%EOF\n").as_bytes());
        self.out
    }
}

fn need_white(type1: u8, type2: u8) -> bool {
    !(matches!(type1, 3 | 5 | 6) || matches!(type2, 3 | 4 | 5 | 6))
}

fn push(out: &mut Vec<u8>, line: &mut usize, bytes: &[u8]) {
    for &byte in bytes {
        out.push(byte);
        if byte == b'\n' {
            *line = 0;
        } else {
            *line += 1;
        }
    }
}

fn white(out: &mut Vec<u8>, line: &mut usize) {
    if *line >= 80 {
        push(out, line, b"\n");
    } else {
        push(out, line, b" ");
    }
}

pub(crate) fn write_obj(out: &mut Vec<u8>, line: &mut usize, object: &Obj) {
    match object {
        Obj::Null => push(out, line, b"null"),
        Obj::Bool(value) => push(out, line, if *value { b"true" } else { b"false" }),
        Obj::Num(value) => {
            let mut text = Vec::new();
            dtoa(*value, 8, &mut text);
            push(out, line, &text);
        }
        Obj::Str(bytes) => {
            let escaped = bytes.iter().filter(|&&byte| !(0x20..=0x7e).contains(&byte)).count();
            let mut text = Vec::new();
            if escaped > bytes.len() / 3 {
                text.push(b'<');
                for byte in bytes {
                    text.extend(format!("{byte:02x}").as_bytes());
                }
                text.push(b'>');
            } else {
                text.push(b'(');
                escape_string(bytes, &mut text);
                text.push(b')');
            }
            push(out, line, &text);
        }
        Obj::Name(name) => {
            let mut text = vec![b'/'];
            for &byte in name {
                if !(b'!'..=b'~').contains(&byte) || byte == b'#' || b"()/<>[]{}%".contains(&byte) {
                    text.extend(format!("#{byte:02x}").as_bytes());
                } else {
                    text.push(byte);
                }
            }
            push(out, line, &text);
        }
        Obj::Array(items) => {
            push(out, line, b"[");
            let mut previous = None;
            for item in items {
                if let Some(previous) = previous {
                    if need_white(previous, item.kind()) {
                        white(out, line);
                    }
                }
                previous = Some(item.kind());
                write_obj(out, line, item);
            }
            push(out, line, b"]");
        }
        Obj::Dict(dict) => {
            push(out, line, b"<<");
            for (key, value) in &dict.0 {
                write_obj(out, line, &Obj::Name(key.clone()));
                if need_white(4, value.kind()) {
                    white(out, line);
                }
                write_obj(out, line, value);
            }
            push(out, line, b">>");
        }
        Obj::Ref(label) => push(out, line, format!("{label} 0 R").as_bytes()),
        Obj::User(_) => push(out, line, b"null"),
    }
}

/// pdfobj_escape_str.
pub(crate) fn escape_string(bytes: &[u8], out: &mut Vec<u8>) {
    for &byte in bytes {
        if !(32..=126).contains(&byte) {
            out.extend(format!("\\{byte:03o}").as_bytes());
        } else if matches!(byte, b'(' | b')' | b'\\') {
            out.push(b'\\');
            out.push(byte);
        } else {
            out.push(byte);
        }
    }
}
