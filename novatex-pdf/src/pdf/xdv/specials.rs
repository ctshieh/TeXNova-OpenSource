// SPDX-License-Identifier: GPL-2.0-or-later
//
// Ported to Rust from parts of these files, and changed:
//   dvipdfmx, spc_color.c, spc_pdfm.c:
//     Copyright (C) 2002-2020 by Jin-Hwan Cho and Shunsaku Hirata, the dvipdfmx project team.
//     Copyright (C) 1998, 1999 by Mark A. Wicks <mwicks@kettering.edu>
//   dvipdfmx, dvi.c:
//     Copyright (C) 2002-2021 by Jin-Hwan Cho and Shunsaku Hirata, the dvipdfmx project team.
//     Copyright (C) 2012-2015 by Khaled Hosny <khaledhosny@eglug.org>
//     Copyright (C) 1998, 1999 by Mark A. Wicks <mwicks@kettering.edu>
// Changed by TeXNova between 2026-12-17 and 2026-12-26.
//! The specials xelatex documents use: spc_color.c, spc_pdfm.c (code,
//! literal, colors, transforms, content, objects, put, stream), and the
//! page size scan of dvi.c.

use super::dev::Device;
use super::obj::{Dict, Obj};

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Color {
    Gray(f64),
    Rgb([f64; 3]),
    Cmyk([f64; 4]),
}

const BLACK: Color = Color::Gray(0.0);

/// C's "%g" for the values ROUND(v, 0.001) gives.
fn g_format(value: f64) -> String {
    if value == 0.0 {
        return "0".into();
    }
    let digits = 6 - 1 - value.abs().log10().floor() as i32;
    let mut text = format!("{:.*}", digits.max(0) as usize, value);
    if text.contains('.') {
        while text.ends_with('0') {
            text.pop();
        }
        if text.ends_with('.') {
            text.pop();
        }
    }
    text
}

impl Color {
    /// pdf_color_set_color.
    fn operator(&self, fill: bool) -> String {
        let round = |v: f64| g_format((v / 0.001 + 0.5).floor() * 0.001);
        let (values, op): (Vec<f64>, &str) = match self {
            Color::Gray(g) => (vec![*g], "G"),
            Color::Rgb(c) => (c.to_vec(), "RG"),
            Color::Cmyk(c) => (c.to_vec(), "K"),
        };
        let mut out = String::new();
        for value in values {
            out.push(' ');
            out.push_str(&round(value));
        }
        out.push(' ');
        if fill {
            out.push_str(&op.to_ascii_lowercase());
        } else {
            out.push_str(op);
        }
        out
    }
}

/// The document-wide state specials change.
pub(crate) struct Specials {
    /// color_stack: (stroke, fill) per level; level 0 is the default.
    colors: Vec<(Color, Color)>,
    /// spc's coordinate stack (bcontent).
    coords: Vec<(f64, f64)>,
    pub names: std::collections::HashMap<String, u32>,
    /// Named objects' values by User number.
    pub objects: Vec<Obj>,
    /// Stream data of named objects that are streams.
    pub streams: Vec<Option<Vec<u8>>>,
    /// NTPF 1.7: the job whose objects specials name.
    pub job: Option<std::sync::Arc<crate::expand::PdfSettings>>,
    /// Its objects that are dictionaries, as `job_dict` read them.
    dicts: std::collections::HashMap<u32, Option<Dict>>,
    /// Which of them are merged into which category of the resources of the
    /// page or form being made.
    merged: std::collections::HashSet<(Vec<u8>, u32)>,
}

/// What a special that makes or shows a form asks for.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum FormSpecial<'t> {
    /// pdf:bxobj @name and its bounding box, in bp.
    Begin(String, [f64; 4]),
    /// pdf:exobj and a dictionary for the form's.
    End(&'t [u8]),
    /// pdf:uxobj @name and its size and matrix.
    Use(String, Dimensions),
}

/// The special as one of these; None for any other, and for one xdvipdfmx
/// reports as wrong.
pub(crate) fn form_special(text: &[u8]) -> Option<FormSpecial<'_>> {
    let mut at = 0;
    skip_white(text, &mut at);
    if !text[at..].starts_with(b"pdf:") {
        return None;
    }
    at += 4;
    skip_white(text, &mut at);
    let command = c_ident(text, &mut at)?;
    skip_white(text, &mut at);
    let rest = &text[at..];
    let mut at = 0;
    match command.as_str() {
        "bxobj" | "beginxobj" => {
            let name = opt_ident(rest, &mut at)?;
            let size = Dimensions::read(&rest[at..])?;
            let [width, height, depth] = [size.width, size.height, size.depth].map(|length| length.unwrap_or(0.0));
            let bbox = match size.bbox {
                Some(bbox) => bbox,
                None if width == 0.0 || height + depth == 0.0 => return None,
                None => [0.0, -depth, width, height],
            };
            bbox.iter().all(|value| value.is_finite()).then_some(FormSpecial::Begin(name, bbox))
        }
        "exobj" | "endxobj" => Some(FormSpecial::End(rest)),
        "uxobj" | "usexobj" => Some(FormSpecial::Use(opt_ident(rest, &mut at)?, Dimensions::read(&rest[at..])?)),
        _ => None,
    }
}

/// The PDF version that the first page's pdf:majorversion and
/// pdf:minorversion ask for, the last of each: 1.5 to 1.9 or 2.0. None for
/// others: 1.3 and 1.4 have no object streams, which this driver writes.
pub(crate) fn pdf_version<'t>(texts: impl Iterator<Item = &'t [u8]>) -> Option<(u8, u8)> {
    let (mut major, mut minor) = (1, 7);
    for text in texts {
        let mut at = 0;
        skip_white(text, &mut at);
        let Some(mut rest) = text[at..].strip_prefix(b"pdf:") else { continue };
        let mut word = || {
            let mut at = 0;
            skip_white(rest, &mut at);
            let word = c_ident(rest, &mut at);
            rest = &rest[at..];
            word
        };
        let slot = match word().as_deref() {
            Some("majorversion") => &mut major,
            Some("minorversion") => &mut minor,
            _ => continue,
        };
        let mut at = 0;
        skip_white(rest, &mut at);
        if matches!(rest.get(at), Some(b'=')) {
            at += 1;
            skip_white(rest, &mut at);
        }
        if matches!(rest.get(at), Some(b'+')) {
            at += 1;
        }
        let digits = rest[at..].iter().take_while(|byte| byte.is_ascii_digit());
        // A larger number is no version either.
        if rest.get(at).is_some_and(u8::is_ascii_digit) {
            *slot = digits.fold(0u8, |value, digit| value.saturating_mul(10).saturating_add(digit - b'0'));
        }
    }
    matches!((major, minor), (1, 5..=9) | (2, 0)).then_some((major, minor))
}

/// spc_util_read_dimtrns: a size and a transformation.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Dimensions {
    width: Option<f64>,
    height: Option<f64>,
    depth: Option<f64>,
    bbox: Option<[f64; 4]>,
    matrix: Option<[f64; 6]>,
}

impl Dimensions {
    fn read(p: &[u8]) -> Option<Self> {
        let mut out = Self::default();
        let mut at = 0;
        loop {
            skip_white(p, &mut at);
            let start = at;
            let Some(key) = c_ident(p, &mut at) else { break };
            match key.as_str() {
                "width" => out.width = Some(length(p, &mut at, 1.0)?),
                "height" => out.height = Some(length(p, &mut at, 1.0)?),
                "depth" => out.depth = Some(length(p, &mut at, 1.0)?),
                "bbox" => {
                    let mut bbox = [0.0; 4];
                    for value in &mut bbox {
                        *value = number(p, &mut at)?;
                    }
                    out.bbox = Some(bbox);
                }
                // The transformation's keys come last.
                _ => {
                    out.matrix = Some(dimtrns(&p[start..])?);
                    break;
                }
            }
        }
        Some(out)
    }

    /// The matrix that shows a form of this width and height at (x, y).
    /// (xdvipdfmx divides a wanted size by one that can depend on where on
    /// its page the form was made.)
    pub fn placing(&self, [width, height]: [f64; 2], x: f64, y: f64) -> [f64; 6] {
        let scale = |wanted: Option<f64>, size: f64| wanted.map(|wanted| if size == 0.0 { 1.0 } else { wanted / size });
        let (across, up) = (scale(self.width, width), scale(self.vertical(), height));
        let (sx, sy) = (across.or(up).unwrap_or(1.0), up.or(across).unwrap_or(1.0));
        let m = self.matrix.unwrap_or([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
        let depth = self.depth.unwrap_or(0.0);
        [sx * m[0], sx * m[1], sy * m[2], sy * m[3], m[4] + x - depth * m[2], m[5] + y - depth * m[3]]
    }

    fn vertical(&self) -> Option<f64> {
        (self.height.is_some() || self.depth.is_some()).then(|| self.height.unwrap_or(0.0) + self.depth.unwrap_or(0.0))
    }
}

/// The colors, the coordinates and `merged` of what a form is in.
pub(crate) type OuterState = (Vec<(Color, Color)>, Vec<(f64, f64)>, std::collections::HashSet<(Vec<u8>, u32)>);

/// Adds the entries whose names `target` does not have.
fn merge_missing(target: &mut Dict, entries: Dict) {
    if entries.0.len() < 16 {
        for (name, value) in entries.0 {
            if target.0.iter().all(|(known, _)| *known != name) {
                target.0.push((name, value));
            }
        }
        return;
    }
    let mut names: std::collections::HashSet<Vec<u8>> = target.0.iter().map(|(name, _)| name.to_vec()).collect();
    for (name, value) in entries.0 {
        if names.insert(name.to_vec()) {
            target.0.push((name, value));
        }
    }
}

impl Default for Specials {
    fn default() -> Self {
        Self { colors: vec![(BLACK, BLACK)], coords: Vec::new(), names: Default::default(), objects: Vec::new(), streams: Vec::new(), job: None, dicts: Default::default(), merged: Default::default() }
    }
}

fn skip_white(p: &[u8], at: &mut usize) {
    while *at < p.len() && (p[*at].is_ascii_whitespace() || p[*at] == 0) {
        *at += 1;
    }
}

fn is_ident(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// parse_c_ident.
fn c_ident(p: &[u8], at: &mut usize) -> Option<String> {
    if *at >= p.len() || !(p[*at].is_ascii_alphabetic() || p[*at] == b'_') {
        return None;
    }
    let start = *at;
    while *at < p.len() && is_ident(p[*at]) {
        *at += 1;
    }
    Some(String::from_utf8_lossy(&p[start..*at]).into_owned())
}

/// parse_opt_ident: `@name`.
fn opt_ident(p: &[u8], at: &mut usize) -> Option<String> {
    if *at < p.len() && p[*at] == b'@' {
        *at += 1;
        let start = *at;
        while *at < p.len() && !p[*at].is_ascii_whitespace() && !b"()/<>[]{}%".contains(&p[*at]) {
            *at += 1;
        }
        return Some(String::from_utf8_lossy(&p[start..*at]).into_owned());
    }
    None
}

fn number(p: &[u8], at: &mut usize) -> Option<f64> {
    skip_white(p, at);
    let start = *at;
    if *at < p.len() && (p[*at] == b'-' || p[*at] == b'+') {
        *at += 1;
    }
    while *at < p.len() && (p[*at].is_ascii_digit() || p[*at] == b'.') {
        *at += 1;
    }
    std::str::from_utf8(&p[start..*at]).ok()?.parse().ok()
}

/// dpx_util_read_length, in bp.
fn length(p: &[u8], at: &mut usize, mag: f64) -> Option<f64> {
    let value = number(p, at)?;
    skip_white(p, at);
    let mut unit = 1.0;
    if let Some(mut word) = c_ident(p, at) {
        if let Some(rest) = word.strip_prefix("true") {
            unit /= if mag != 0.0 { mag } else { 1.0 };
            word = rest.to_owned();
            if word.is_empty() {
                skip_white(p, at);
                word = c_ident(p, at)?;
            }
        }
        unit *= match word.as_str() {
            "pt" => 72.0 / 72.27,
            "in" => 72.0,
            "cm" => 72.0 / 2.54,
            "mm" => 72.0 / 25.4,
            "bp" => 1.0,
            "pc" => 12.0 * 72.0 / 72.27,
            "dd" => 1238.0 / 1157.0 * 72.0 / 72.27,
            "cc" => 12.0 * 1238.0 / 1157.0 * 72.0 / 72.27,
            "sp" => 72.0 / (72.27 * 65536.0),
            _ => return None,
        };
    }
    Some(value * unit)
}

/// What one special does to the paper, as in xdvipdfmx: the
/// page's `size`, the job's `default` (a `papersize` sets both; on the
/// job's first page the two are one), and the offsets. `mag` is m, \mag /
/// 1000: `pdf:pagesize` lengths (paper and origin, §3.9) are magnified
/// unless `true`, `papersize` never.
pub(crate) fn scan_pagesize(
    text: &[u8],
    size: &mut (f64, f64),
    offsets: &mut (f64, f64),
    default: &mut (f64, f64),
    first: bool,
    mag: f64,
) {
    scan_one(text, size, offsets, default, mag);
    if first {
        *default = *size;
    }
}

fn scan_one(text: &[u8], size: &mut (f64, f64), offsets: &mut (f64, f64), default: &mut (f64, f64), mag: f64) {
    let mut at = 0;
    skip_white(text, &mut at);
    let Some(mut word) = c_ident(text, &mut at) else { return };
    let mut ns_pdf = false;
    if word == "pdf" {
        skip_white(text, &mut at);
        if at < text.len() && text[at] == b':' {
            at += 1;
            skip_white(text, &mut at);
            match c_ident(text, &mut at) {
                Some(next) => word = next,
                None => return,
            }
            ns_pdf = true;
        }
    }
    skip_white(text, &mut at);
    if ns_pdf && word == "pagesize" {
        while at < text.len() {
            let Some(key) = c_ident(text, &mut at) else { break };
            skip_white(text, &mut at);
            match key.as_str() {
                "width" => match length(text, &mut at, mag) {
                    Some(v) => size.0 = v * mag,
                    None => break,
                },
                "height" => match length(text, &mut at, mag) {
                    Some(v) => size.1 = v * mag,
                    None => break,
                },
                "xoffset" => match length(text, &mut at, mag) {
                    Some(v) => offsets.0 = v * mag,
                    None => break,
                },
                "yoffset" => match length(text, &mut at, mag) {
                    Some(v) => offsets.1 = v * mag,
                    None => break,
                },
                "default" => {
                    *size = *default;
                    *offsets = (72.0, 72.0);
                }
                _ => {}
            }
            skip_white(text, &mut at);
        }
    } else if word == "papersize" {
        // papersize=<w>,<h>
        if at < text.len() && text[at] == b'=' {
            at += 1;
        }
        skip_white(text, &mut at);
        let quote = if at < text.len() && (text[at] == b'\'' || text[at] == b'"') {
            at += 1;
            true
        } else {
            false
        };
        let _ = quote;
        if let Some(w) = length(text, &mut at, 1.0) {
            skip_white(text, &mut at);
            if at < text.len() && text[at] == b',' {
                at += 1;
                skip_white(text, &mut at);
            }
            if let Some(h) = length(text, &mut at, 1.0) {
                *size = (w, h);
                *default = (w, h);
            }
        }
    }
}

/// The deepest array or dictionary in a special's object; a deeper one is
/// no object.
const MAX_DEPTH: usize = 128;

/// What the objects in a special can name.
struct Known<'a> {
    names: &'a std::collections::HashMap<String, u32>,
    /// NTPF 1.7: `n 0 R` is the job's object n, up to this number.
    objects: Option<usize>,
}

impl Known<'_> {
    fn name(&self, name: &str) -> Option<Obj> {
        self.names.get(name).map(|&id| Obj::User(id))
    }
}

/// `n g R` at the start of `p`: its number, generation and length.
fn reference(p: &[u8]) -> Option<(usize, usize, usize)> {
    let mut at = 0;
    let mut number = || {
        let start = at;
        while p.get(at).is_some_and(u8::is_ascii_digit) {
            at += 1;
        }
        let digits = p[start..at].iter().fold(0usize, |value, digit| value.saturating_mul(10).saturating_add(usize::from(digit - b'0')));
        let end = at;
        skip_white(p, &mut at);
        (end > start && at > end).then_some(digits)
    };
    let (object, generation) = (number()?, number()?);
    let ends = p.get(at + 1).is_none_or(|&next| next.is_ascii_whitespace() || b"\0()/<>[]{}%".contains(&next));
    (p.get(at) == Some(&b'R') && ends).then_some((object, generation, at + 1))
}

/// The object numbers `text`, PDF source, names as `n 0 R`.
pub(crate) fn references(text: &[u8], found: &mut dyn FnMut(usize)) {
    let mut at = 0;
    while at < text.len() {
        if !text[at].is_ascii_digit() {
            // Digits inside a name, keyword or real number are no object's.
            let word = text[at] == b'/' || !(text[at].is_ascii_whitespace() || b"\0()<>[]{}%".contains(&text[at]));
            at += 1;
            while word && text.get(at).is_some_and(|&next| !next.is_ascii_whitespace() && !b"\0()/<>[]{}%".contains(&next)) {
                at += 1;
            }
            continue;
        }
        // No writer puts more white space than this into one.
        if let Some((object, 0, length)) = reference(&text[at..text.len().min(at + 64)]) {
            found(object);
            at += length;
            continue;
        }
        while text.get(at).is_some_and(u8::is_ascii_digit) {
            at += 1;
        }
    }
}

/// The references in `value`, as `references` finds them in its source.
pub(crate) fn object_references(value: &Obj, found: &mut dyn FnMut(usize)) {
    match value {
        Obj::Ref(number) => found(*number as usize),
        Obj::Array(items) => items.iter().for_each(|item| object_references(item, found)),
        Obj::Dict(dict) => dict.0.iter().for_each(|(_, item)| object_references(item, found)),
        _ => {}
    }
}

/// A PDF object in a special (parse_pdf_object_extended with @names).
fn object(p: &[u8], at: &mut usize, known: &Known<'_>) -> Option<Obj> {
    object_at(p, at, known, 0)
}

fn object_at(p: &[u8], at: &mut usize, known: &Known<'_>, depth: usize) -> Option<Obj> {
    if depth > MAX_DEPTH {
        return None;
    }
    skip_white(p, at);
    let byte = *p.get(*at)?;
    match byte {
        b'<' if p.get(*at + 1) == Some(&b'<') => {
            *at += 2;
            let mut dict = Dict::new();
            loop {
                skip_white(p, at);
                if p.get(*at) == Some(&b'>') && p.get(*at + 1) == Some(&b'>') {
                    *at += 2;
                    return Some(Obj::Dict(dict));
                }
                let Obj::Name(key) = object_at(p, at, known, depth + 1)? else { return None };
                let value = object_at(p, at, known, depth + 1)?;
                dict.set_bytes(&key, value);
            }
        }
        b'<' => {
            *at += 1;
            let mut digits = Vec::new();
            while *at < p.len() && p[*at] != b'>' {
                if p[*at].is_ascii_hexdigit() {
                    digits.push(p[*at]);
                }
                *at += 1;
            }
            *at += 1;
            if digits.len() % 2 == 1 {
                digits.push(b'0');
            }
            let bytes = digits.chunks(2).map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap_or("0"), 16).unwrap_or(0)).collect();
            Some(Obj::Str(bytes))
        }
        b'[' => {
            *at += 1;
            let mut items = Vec::new();
            loop {
                skip_white(p, at);
                if p.get(*at) == Some(&b']') {
                    *at += 1;
                    return Some(Obj::Array(items));
                }
                items.push(object_at(p, at, known, depth + 1)?);
            }
        }
        b'(' => {
            *at += 1;
            let mut depth = 0;
            let mut out = Vec::new();
            while *at < p.len() {
                let c = p[*at];
                *at += 1;
                match c {
                    b'\\' => {
                        let Some(&next) = p.get(*at) else { break };
                        *at += 1;
                        match next {
                            b'n' => out.push(b'\n'),
                            b'r' => out.push(b'\r'),
                            b't' => out.push(b'\t'),
                            b'b' => out.push(8),
                            b'f' => out.push(12),
                            b'0'..=b'7' => {
                                let mut value = u32::from(next - b'0');
                                for _ in 0..2 {
                                    match p.get(*at) {
                                        Some(&d @ b'0'..=b'7') => {
                                            value = value * 8 + u32::from(d - b'0');
                                            *at += 1;
                                        }
                                        _ => break,
                                    }
                                }
                                out.push(value as u8);
                            }
                            b'\r' => {
                                if p.get(*at) == Some(&b'\n') {
                                    *at += 1;
                                }
                            }
                            b'\n' => {}
                            other => out.push(other),
                        }
                    }
                    b'(' => {
                        depth += 1;
                        out.push(c);
                    }
                    b')' => {
                        if depth == 0 {
                            return Some(Obj::Str(out));
                        }
                        depth -= 1;
                        out.push(c);
                    }
                    _ => out.push(c),
                }
            }
            None
        }
        b'/' => {
            *at += 1;
            let mut name = Vec::new();
            while *at < p.len() && !p[*at].is_ascii_whitespace() && !b"()/<>[]{}%".contains(&p[*at]) {
                if p[*at] == b'#' && *at + 2 < p.len() {
                    if let Ok(value) = u8::from_str_radix(std::str::from_utf8(&p[*at + 1..*at + 3]).unwrap_or("zz"), 16) {
                        name.push(value);
                        *at += 3;
                        continue;
                    }
                }
                name.push(p[*at]);
                *at += 1;
            }
            Some(Obj::Name(name))
        }
        b'@' => {
            let ident = opt_ident(p, at)?;
            known.name(&ident)
        }
        b't' if p[*at..].starts_with(b"true") => {
            *at += 4;
            Some(Obj::Bool(true))
        }
        b'f' if p[*at..].starts_with(b"false") => {
            *at += 5;
            Some(Obj::Bool(false))
        }
        b'n' if p[*at..].starts_with(b"null") => {
            *at += 4;
            Some(Obj::Null)
        }
        b'0'..=b'9' if known.objects.is_some() && reference(&p[*at..]).is_some() => {
            let (number, generation, length) = reference(&p[*at..])?;
            *at += length;
            let sent = generation == 0 && number > 0 && known.objects.is_some_and(|count| number <= count);
            Some(if sent { Obj::Ref(number as u32) } else { Obj::Null })
        }
        b'0'..=b'9' | b'-' | b'+' | b'.' => Some(Obj::Num(number(p, at)?)),
        _ => None,
    }
}

/// spc_util_read_colorspec for "gray g", "rgb r g b", "cmyk c m y k".
fn colorspec(p: &[u8], at: &mut usize) -> Option<Color> {
    skip_white(p, at);
    let word = c_ident(p, at)?;
    let mut values = Vec::new();
    loop {
        let save = *at;
        match number(p, at) {
            Some(v) => values.push(v),
            None => {
                *at = save;
                break;
            }
        }
    }
    match (word.as_str(), values.as_slice()) {
        ("gray", [g]) => Some(Color::Gray(*g)),
        ("rgb", [r, g, b]) => Some(Color::Rgb([*r, *g, *b])),
        ("cmyk", [c, m, y, k]) => Some(Color::Cmyk([*c, *m, *y, *k])),
        _ => None,
    }
}

/// spc_util_read_pdfcolor: `[g]`, `[r g b]`, `[c m y k]` or numbers.
fn pdfcolor(p: &[u8], at: &mut usize) -> Option<Color> {
    skip_white(p, at);
    let mut values = Vec::new();
    if p.get(*at) == Some(&b'[') {
        *at += 1;
        while let Some(v) = number(p, at) {
            values.push(v);
        }
        skip_white(p, at);
        if p.get(*at) == Some(&b']') {
            *at += 1;
        }
    } else {
        while let Some(v) = number(p, at) {
            values.push(v);
            let save = *at;
            skip_white(p, at);
            if !matches!(p.get(*at), Some(b'0'..=b'9' | b'.' | b'-')) {
                *at = save;
                break;
            }
        }
    }
    match values.as_slice() {
        [g] => Some(Color::Gray(*g)),
        [r, g, b] => Some(Color::Rgb([*r, *g, *b])),
        [c, m, y, k] => Some(Color::Cmyk([*c, *m, *y, *k])),
        _ => None,
    }
}

impl Specials {
    /// pdf_dev_reset_color.
    pub fn reset_color(&self, dev: &mut Device) {
        let (stroke, fill) = self.colors.last().cloned().unwrap_or((BLACK, BLACK));
        dev.graphics_mode();
        dev.raw(stroke.operator(false).as_bytes());
        dev.raw(fill.operator(true).as_bytes());
    }

    /// The bop color operators.
    pub fn color_ops(&self) -> Vec<u8> {
        let (stroke, fill) = self.colors.last().cloned().unwrap_or((BLACK, BLACK));
        let mut out = stroke.operator(false).into_bytes();
        out.extend(fill.operator(true).into_bytes());
        out
    }

    fn push_color(&mut self, dev: &mut Device, stroke: Color, fill: Color) {
        if self.colors.len() < 127 {
            self.colors.push((stroke, fill));
            self.reset_color(dev);
        }
    }

    fn pop_color(&mut self, dev: &mut Device) {
        if self.colors.len() > 1 {
            self.colors.pop();
            self.reset_color(dev);
        }
    }

    fn known(&self) -> Known<'_> {
        Known { names: &self.names, objects: self.job.as_ref().map(|job| job.objects.len()) }
    }

    /// The entries of a dictionary's source, given without its `<< >>`.
    pub fn entries(&self, source: &[u8]) -> Option<Dict> {
        let text = [b"<<", source, b"\n>>"].concat();
        let mut at = 0;
        match object(&text, &mut at, &self.known()) {
            Some(Obj::Dict(dict)) if at == text.len() => Some(dict),
            _ => None,
        }
    }

    /// The job's object `number`, when it is a dictionary.
    fn job_dict(&mut self, number: u32) -> Option<Dict> {
        if let Some(dict) = self.dicts.get(&number) {
            return dict.clone();
        }
        let dict = match self.job.as_ref().and_then(|job| job.object(number as i32)) {
            Some(crate::expand::pdf::PdfObject::Raw { data: Some(data), stream: false, .. }) => {
                match object(data, &mut 0, &Known { names: &Default::default(), ..self.known() }) {
                    Some(Obj::Dict(dict)) => Some(dict),
                    _ => None,
                }
            }
            _ => None,
        };
        self.dicts.insert(number, dict.clone());
        dict
    }

    /// NTPF 1.7: a resource category's entries, wherever they are.
    pub fn category(&mut self, value: &Obj) -> Dict {
        match value {
            Obj::Dict(dict) => dict.clone(),
            Obj::User(id) => self.objects.get(*id as usize).and_then(Obj::as_dict).cloned().unwrap_or_default(),
            Obj::Ref(number) => self.job_dict(*number).unwrap_or_default(),
            _ => Dict::new(),
        }
    }

    /// A form's content starts in black, without the colors and
    /// coordinates around it; `leave_form` gets them back.
    pub fn enter_form(&mut self) -> OuterState {
        (std::mem::replace(&mut self.colors, vec![(BLACK, BLACK)]), std::mem::take(&mut self.coords), std::mem::take(&mut self.merged))
    }

    /// A page's resources start empty.
    pub fn start_page(&mut self) {
        self.merged.clear();
    }

    /// The form of a pdf:bxobj keeps the colors.
    pub fn enter_special_form(&mut self) -> OuterState {
        (self.colors.clone(), std::mem::take(&mut self.coords), std::mem::take(&mut self.merged))
    }

    pub fn leave_form(&mut self, (colors, coords, merged): OuterState) {
        self.merged = merged;
        self.colors = colors;
        self.coords = coords;
    }

    /// The origin of the current coordinates (pdf:bcontent).
    pub fn origin(&self) -> (f64, f64) {
        self.coords.last().copied().unwrap_or((0.0, 0.0))
    }

    /// The object a name stands for now.
    pub fn named(&self, name: &str) -> Option<u32> {
        self.names.get(name).copied()
    }

    /// A dictionary in a special, or an empty one.
    pub fn dictionary(&self, text: &[u8]) -> Dict {
        match object(text, &mut 0, &self.known()) {
            Some(Obj::Dict(dict)) => dict,
            _ => Dict::new(),
        }
    }

    pub fn define(&mut self, name: &str, value: Obj, stream: Option<Vec<u8>>) {
        let id = self.objects.len() as u32;
        self.objects.push(value);
        self.streams.push(stream);
        self.names.insert(name.to_owned(), id);
    }

    /// dvi_do_special: every special leaves text mode first.
    pub fn exec(&mut self, dev: &mut Device, h: i32, v: i32, text: &[u8], resources: &mut Dict) {
        dev.graphics_mode();
        let x_user = f64::from(h) * dev.dvi2pts;
        let y_user = -f64::from(v) * dev.dvi2pts;
        let mut at = 0;
        skip_white(text, &mut at);
        let Some(prefix) = c_ident(text, &mut at) else { return };
        match prefix.as_str() {
            "color" => {
                skip_white(text, &mut at);
                let Some(command) = c_ident(text, &mut at) else { return };
                match command.as_str() {
                    "push" => {
                        if let Some(color) = colorspec(text, &mut at) {
                            self.push_color(dev, color.clone(), color);
                        }
                    }
                    "pop" => self.pop_color(dev),
                    _ => {
                        // color <spec>: the default color.
                        let mut at = 5;
                        if let Some(color) = colorspec(text, &mut at) {
                            self.colors.truncate(1);
                            self.colors[0] = (color.clone(), color);
                            self.reset_color(dev);
                        }
                    }
                }
            }
            "pdf" => {
                skip_white(text, &mut at);
                if text.get(at) != Some(&b':') {
                    return;
                }
                at += 1;
                skip_white(text, &mut at);
                let Some(command) = c_ident(text, &mut at) else { return };
                skip_white(text, &mut at);
                let rest = &text[at..];
                match command.as_str() {
                    "code" => {
                        if !rest.is_empty() {
                            dev.raw(b" ");
                            dev.raw(rest);
                        }
                    }
                    "literal" => {
                        let mut direct = false;
                        let mut at = 0;
                        loop {
                            if rest[at..].starts_with(b"reverse") {
                                at += 7;
                            } else if rest[at..].starts_with(b"direct") {
                                at += 6;
                                direct = true;
                            } else {
                                break;
                            }
                            skip_white(rest, &mut at);
                        }
                        let body = &rest[at..];
                        if !body.is_empty() {
                            let (ox, oy) = self.coords.last().copied().unwrap_or((0.0, 0.0));
                            let (cx, cy) = (x_user - ox, y_user - oy);
                            if !direct {
                                dev.concat(&[1.0, 0.0, 0.0, 1.0, cx, cy]);
                            }
                            dev.raw(b" ");
                            dev.raw(body);
                            if !direct {
                                dev.concat(&[1.0, 0.0, 0.0, 1.0, -cx, -cy]);
                            }
                        }
                    }
                    // NTPF 1.7 (ignored before).
                    "content" if self.job.is_some() => {
                        let (ox, oy) = self.origin();
                        dev.gsave();
                        dev.concat(&[1.0, 0.0, 0.0, 1.0, x_user - ox, y_user - oy]);
                        dev.raw(b" ");
                        dev.raw(rest);
                        dev.grestore();
                    }
                    "bcolor" | "begincolor" | "bc" | "bgray" | "begingray" | "bg" => {
                        let (cur_stroke, cur_fill) = self.colors.last().cloned().unwrap_or((BLACK, BLACK));
                        let mut at = 0;
                        let (mut stroke, mut fill) = (cur_stroke, cur_fill);
                        if matches!(rest.first(), Some(b'f' | b's')) {
                            while at < rest.len() {
                                if rest[at..].starts_with(b"fill") {
                                    at += 4;
                                    match pdfcolor(rest, &mut at) {
                                        Some(c) => fill = c,
                                        None => return,
                                    }
                                } else if rest[at..].starts_with(b"stroke") {
                                    at += 6;
                                    match pdfcolor(rest, &mut at) {
                                        Some(c) => stroke = c,
                                        None => return,
                                    }
                                } else {
                                    break;
                                }
                                skip_white(rest, &mut at);
                            }
                        } else {
                            let Some(f) = pdfcolor(rest, &mut at) else { return };
                            skip_white(rest, &mut at);
                            stroke = if at < rest.len() {
                                match pdfcolor(rest, &mut at) {
                                    Some(s) => s,
                                    None => return,
                                }
                            } else {
                                f.clone()
                            };
                            fill = f;
                        }
                        self.push_color(dev, stroke, fill);
                    }
                    "ecolor" | "endcolor" | "ec" | "egray" | "endgray" | "eg" => self.pop_color(dev),
                    "btrans" | "begintransform" | "begintrans" | "bt" => {
                        let Some(m) = dimtrns(rest) else { return };
                        let (ox, oy) = self.coords.last().copied().unwrap_or((0.0, 0.0));
                        let (cx, cy) = (x_user - ox, y_user - oy);
                        let mut m = m;
                        m[4] += (1.0 - m[0]) * cx - m[2] * cy;
                        m[5] += (1.0 - m[3]) * cy - m[1] * cx;
                        dev.gsave();
                        dev.concat(&m);
                    }
                    "etrans" | "endtransform" | "endtrans" | "et" => {
                        dev.grestore();
                        self.reset_color(dev);
                    }
                    "bcontent" => {
                        dev.gsave();
                        let (ox, oy) = self.coords.last().copied().unwrap_or((0.0, 0.0));
                        dev.concat(&[1.0, 0.0, 0.0, 1.0, x_user - ox, y_user - oy]);
                        self.coords.push((x_user, y_user));
                    }
                    "econtent" => {
                        self.coords.pop();
                        dev.grestore();
                        self.reset_color(dev);
                    }
                    "obj" | "object" => {
                        let mut at = 0;
                        let Some(name) = opt_ident(rest, &mut at) else { return };
                        let known = self.known();
                        let Some(value) = object(rest, &mut at, &known) else { return };
                        self.define(&name, value, None);
                    }
                    "stream" => {
                        let mut at = 0;
                        let Some(name) = opt_ident(rest, &mut at) else { return };
                        let known = self.known();
                        let Some(Obj::Str(data)) = object(rest, &mut at, &known) else { return };
                        skip_white(rest, &mut at);
                        let mut dict = Dict::new();
                        if rest.get(at) == Some(&b'<') {
                            if let Some(Obj::Dict(mut extra)) = object(rest, &mut at, &known) {
                                if extra.get("Length").is_some() {
                                    extra.remove("Length");
                                } else if extra.get("Filter").is_some() {
                                    extra.remove("Filter");
                                }
                                dict.merge(&extra);
                            }
                        }
                        self.define(&name, Obj::Dict(dict), Some(data));
                    }
                    "put" => {
                        let mut at = 0;
                        let Some(name) = opt_ident(rest, &mut at) else { return };
                        let known = self.known();
                        let Some(value) = object(rest, &mut at, &known) else { return };
                        if name == "resources" {
                            let Obj::Dict(entries) = value else { return };
                            for (key, value) in entries.0 {
                                self.put_resource(resources, &key, value);
                            }
                        } else if let Some(&id) = self.names.get(&name) {
                            match (&mut self.objects[id as usize], value) {
                                (Obj::Dict(target), Obj::Dict(extra)) => target.merge(&extra),
                                (Obj::Array(target), item) => target.push(item),
                                _ => {}
                            }
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    /// safeputresdict.
    pub fn put_resource(&mut self, resources: &mut Dict, key: &[u8], mut value: Obj) {
        let existing = resources.0.iter().position(|(k, _)| k == key);
        // NTPF 1.7: a category that is an object of the job stays one as
        // long as nothing else is put into it.
        if let Obj::Ref(number) = value {
            let Some(index) = existing else {
                resources.set_bytes(key, value);
                return;
            };
            if resources.0[index].1 == value || !self.merged.insert((key.to_vec(), number)) {
                return;
            }
            let Some(dict) = self.job_dict(number) else { return };
            value = Obj::Dict(dict);
        }
        if let Some((index, Obj::Ref(number))) = existing.map(|index| (index, resources.0[index].1.clone())) {
            let Some(dict) = self.job_dict(number) else { return };
            resources.0[index].1 = Obj::Dict(dict);
        }
        match value {
            Obj::User(id) => {
                if let Some(index) = existing {
                    if resources.0[index].1 == Obj::User(id) {
                        return;
                    }
                    if let Obj::Dict(old) = resources.0[index].1.clone() {
                        if let Obj::Dict(target) = &mut self.objects[id as usize] {
                            merge_missing(target, old);
                        }
                    }
                }
                // What was merged can be gone with the old value.
                self.merged.retain(|(category, _)| category != key);
                resources.set_bytes(key, Obj::User(id));
            }
            Obj::Dict(entries) => match existing {
                Some(index) => {
                    let target = match &mut resources.0[index].1 {
                        Obj::Dict(dict) => dict,
                        Obj::User(id) => match &mut self.objects[*id as usize] {
                            Obj::Dict(dict) => dict,
                            _ => return,
                        },
                        _ => return,
                    };
                    merge_missing(target, entries);
                }
                None => resources.set_bytes(key, Obj::Dict(entries)),
            },
            _ => {}
        }
    }
}

/// spc_util_read_dimtrns for "matrix a b c d e f" (and scale/rotate).
fn dimtrns(p: &[u8]) -> Option<[f64; 6]> {
    let mut at = 0;
    let mut m = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    let (mut xscale, mut yscale, mut rotate) = (1.0, 1.0, 0.0);
    let mut has_matrix = false;
    while at < p.len() {
        skip_white(p, &mut at);
        let Some(key) = c_ident(p, &mut at) else { break };
        match key.as_str() {
            "matrix" => {
                for slot in &mut m {
                    *slot = number(p, &mut at)?;
                }
                has_matrix = true;
            }
            "scale" => {
                xscale = number(p, &mut at)?;
                yscale = xscale;
            }
            "xscale" => xscale = number(p, &mut at)?,
            "yscale" => yscale = number(p, &mut at)?,
            "rotate" => rotate = number(p, &mut at)?.to_radians(),
            _ => return None,
        }
    }
    if !has_matrix {
        let (c, s) = (rotate.cos(), rotate.sin());
        m = [xscale * c, xscale * s, -yscale * s, yscale * c, 0.0, 0.0];
    }
    Some(m)
}

/// A XeTeX page's frame in bp: its height and the offsets of the DVI
/// origin, from its pagesize specials (xetex.web starts every page with
/// one); None for a page without one, or with pdfTeX's page parameters.
pub(crate) fn xetex_frame(page: &crate::layout::Page<'_>) -> Option<(f64, f64, f64)> {
    if page.pdf.is_some() {
        return None;
    }
    let mut found = false;
    let paper = (super::doc::A4.width, super::doc::A4.height);
    let (mut size, mut offsets) = (paper, (72.0, 72.0));
    for mark in page.marks() {
        if let crate::layout::Mark::Special { text, .. } = mark {
            let before = (size, offsets);
            scan_pagesize(text, &mut size, &mut offsets, &mut paper.clone(), false, 1.0);
            found |= before != (size, offsets) || text.starts_with(b"pdf:pagesize");
        }
    }
    found.then_some((size.1, offsets.0, offsets.1))
}
