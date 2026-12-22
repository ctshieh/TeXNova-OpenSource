//! The specials xelatex documents use: spc_color.c, spc_pdfm.c (code,
//! literal, colors, transforms, content, objects, put, stream), and the
//! page size scan of dvi.c.

use super::dev::{Device, FormScope};
use super::obj::{Dict, Obj};

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Color {
    Gray(f64),
    Rgb([f64; 3]),
    Cmyk([f64; 4]),
}

const BLACK: Color = Color::Gray(0.0);
const MAX_FORM_DEPTH: usize = 64;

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
    pub names: Vec<(String, u32)>,
    /// Named objects' values by User number.
    pub objects: Vec<Obj>,
    /// Stream data of named objects that are streams.
    pub streams: Vec<Option<Vec<u8>>>,
    captures: Vec<Capture>,
    skipped_forms: usize,
    pub forms: std::collections::HashMap<u32, FormResources>,
}

struct Capture {
    name: String,
    bbox: [f64; 4],
    scope: FormScope,
    resources: Dict,
    coords: Vec<(f64, f64)>,
    colors: Vec<(Color, Color)>,
    images: Vec<i32>,
}

pub(crate) struct FormResources {
    pub fonts: Vec<usize>,
    pub images: Vec<i32>,
}

impl Default for Specials {
    fn default() -> Self {
        Self { colors: vec![(BLACK, BLACK)], coords: Vec::new(), names: Vec::new(), objects: Vec::new(), streams: Vec::new(), captures: Vec::new(), skipped_forms: 0, forms: Default::default() }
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

fn form_box(p: &[u8], at: &mut usize) -> Option<[f64; 4]> {
    let (mut width, mut height, mut depth) = (0.0, 0.0, 0.0);
    let mut bbox = None;
    while *at < p.len() {
        skip_white(p, at);
        if *at == p.len() { break; }
        match c_ident(p, at)?.as_str() {
            "width" => width = length(p, at, 1.0)?,
            "height" => height = length(p, at, 1.0)?,
            "depth" => depth = length(p, at, 1.0)?,
            "bbox" => {
                let mut bounds = [0.0; 4];
                for value in &mut bounds { *value = number(p, at)?; }
                bbox = Some(bounds);
            }
            _ => return None,
        }
    }
    let bounds = bbox.unwrap_or([0.0, -depth, width, height]);
    (bounds.iter().all(|n| n.is_finite()) && bounds[2] >= bounds[0] && bounds[3] >= bounds[1]).then_some(bounds)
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

/// A PDF object in a special (parse_pdf_object_extended with @names).
fn object(p: &[u8], at: &mut usize, names: &mut dyn FnMut(&str) -> Option<Obj>) -> Option<Obj> {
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
                let Obj::Name(key) = object(p, at, names)? else { return None };
                let value = object(p, at, names)?;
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
                items.push(object(p, at, names)?);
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
            names(&ident)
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

    fn lookup(&mut self, name: &str, resources: &mut Dict) -> Option<Obj> {
        let _ = resources;
        self.names.iter().find(|(n, _)| n == name).map(|&(_, id)| Obj::User(id))
    }

    fn define(&mut self, name: &str, value: Obj, stream: Option<Vec<u8>>) {
        let id = self.objects.len() as u32;
        self.objects.push(value);
        self.streams.push(stream);
        match self.names.iter_mut().find(|(n, _)| n == name) {
            Some(entry) => entry.1 = id,
            None => self.names.push((name.to_owned(), id)),
        }
    }

    pub fn record_image(&mut self, image: i32) -> bool {
        let Some(capture) = self.captures.last_mut() else { return false };
        if !capture.images.contains(&image) { capture.images.push(image); }
        true
    }

    pub fn skipping_form(&self) -> bool { self.skipped_forms != 0 }

    pub fn close_forms(&mut self, dev: &mut Device, resources: &mut Dict) {
        self.skipped_forms = 0;
        while let Some(capture) = self.captures.pop() {
            dev.end_form(capture.scope);
            *resources = capture.resources;
            self.coords = capture.coords;
            self.colors = capture.colors;
        }
    }

    fn resource_dict(&self, value: &Obj) -> Option<Dict> {
        match value {
            Obj::Dict(dict) => Some(dict.clone()),
            Obj::User(id) => self.objects.get(*id as usize)?.as_dict().cloned(),
            _ => None,
        }
    }

    /// The exobj dictionary may itself provide resources. Keep the captured
    /// entries, which were used by the content stream, and add missing entries
    /// from the optional resource dictionary without modifying a shared object.
    fn merge_form_resources(&self, mut captured: Dict, extra: Option<&Obj>) -> Dict {
        let Some(extra) = extra.and_then(|value| self.resource_dict(value)) else { return captured };
        for (key, value) in extra.0 {
            if let Some(existing) = captured.get_mut(&key) {
                if let (Some(mut target), Some(additions)) = (self.resource_dict(existing), self.resource_dict(&value)) {
                    for (name, entry) in additions.0 {
                        if target.get_mut(&name).is_none() { target.set_bytes(&name, entry); }
                    }
                    *existing = Obj::Dict(target);
                }
            } else {
                captured.set_bytes(&key, value);
            }
        }
        captured
    }

    /// dvi_do_special: every special leaves text mode first.
    pub fn exec(&mut self, dev: &mut Device, h: i32, v: i32, text: &[u8], resources: &mut Dict) {
        dev.graphics_mode();
        let (x, y) = dev.local_point(h, -v);
        let x_user = f64::from(x) * dev.dvi2pts;
        let y_user = f64::from(y) * dev.dvi2pts;
        let mut at = 0;
        skip_white(text, &mut at);
        let Some(prefix) = c_ident(text, &mut at) else { return };
        if self.skipping_form() && prefix != "pdf" { return; }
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
                if self.skipping_form() {
                    match command.as_str() {
                        "bxobj" => self.skipped_forms = self.skipped_forms.saturating_add(1),
                        "exobj" => self.skipped_forms -= 1,
                        _ => {}
                    }
                    return;
                }
                match command.as_str() {
                    "bxobj" => {
                        let mut at = 0;
                        if self.captures.len() >= MAX_FORM_DEPTH {
                            self.skipped_forms = 1;
                            return;
                        }
                        let Some(name) = opt_ident(rest, &mut at) else { self.skipped_forms = 1; return };
                        let Some(bbox) = form_box(rest, &mut at) else { self.skipped_forms = 1; return };
                        self.captures.push(Capture {
                            name, bbox,
                            scope: dev.begin_form(h, -v),
                            resources: std::mem::take(resources),
                            coords: std::mem::take(&mut self.coords),
                            colors: std::mem::replace(&mut self.colors, vec![(BLACK, BLACK)]),
                            images: Vec::new(),
                        });
                    }
                    "exobj" => {
                        let Some(capture) = self.captures.pop() else { return };
                        let mut at = 0;
                        let mut lookup = |n: &str| self.names.iter().find(|(m, _)| m == n).map(|&(_, id)| Obj::User(id));
                        let mut dict = match object(rest, &mut at, &mut lookup) {
                            Some(Obj::Dict(extra)) => extra,
                            _ => Dict::new(),
                        };
                        let (content, font_devs) = dev.end_form(capture.scope);
                        let mut fonts = Vec::new();
                        for dev_id in font_devs {
                            let font = dev.fonts[dev_id].font_id;
                            if !fonts.contains(&font) { fonts.push(font); }
                        }
                        dict.set("Type", Obj::name("XObject"));
                        dict.set("Subtype", Obj::name("Form"));
                        dict.set("FormType", Obj::Num(1.0));
                        dict.set("BBox", Obj::Array(capture.bbox.iter().copied().map(Obj::Num).collect()));
                        let captured = std::mem::replace(resources, capture.resources);
                        let merged = self.merge_form_resources(captured, dict.get("Resources"));
                        dict.set("Resources", Obj::Dict(merged));
                        dict.remove("Length");
                        dict.remove("Filter");
                        self.coords = capture.coords;
                        self.colors = capture.colors;
                        let id = self.objects.len() as u32;
                        self.define(&capture.name, Obj::Dict(dict), Some(content));
                        self.forms.insert(id, FormResources { fonts, images: capture.images });
                    }
                    "uxobj" => {
                        let mut at = 0;
                        let Some(name) = opt_ident(rest, &mut at) else { return };
                        let Some(Obj::User(id)) = self.lookup(&name, resources) else { return };
                        if !self.forms.contains_key(&id) { return; }
                        let Some(mut m) = dimtrns(&rest[at..]) else { return };
                        let label = format!("NTXDVForm{id}");
                        let mut entries = Dict::new();
                        entries.set(&label, Obj::User(id));
                        self.put_resource(resources, b"XObject", Obj::Dict(entries));
                        let (ox, oy) = self.coords.last().copied().unwrap_or((0.0, 0.0));
                        m[4] += x_user - ox;
                        m[5] += y_user - oy;
                        dev.gsave();
                        dev.concat(&m);
                        dev.raw(format!(" /{label} Do").as_bytes());
                        dev.grestore();
                    }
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
                        let mut lookup = |n: &str| self.names.iter().find(|(m, _)| m == n).map(|&(_, id)| Obj::User(id));
                        let Some(value) = object(rest, &mut at, &mut lookup) else { return };
                        self.define(&name, value, None);
                    }
                    "stream" => {
                        let mut at = 0;
                        let Some(name) = opt_ident(rest, &mut at) else { return };
                        let mut lookup = |n: &str| self.names.iter().find(|(m, _)| m == n).map(|&(_, id)| Obj::User(id));
                        let Some(Obj::Str(data)) = object(rest, &mut at, &mut lookup) else { return };
                        skip_white(rest, &mut at);
                        let mut dict = Dict::new();
                        if rest.get(at) == Some(&b'<') {
                            if let Some(Obj::Dict(mut extra)) = object(rest, &mut at, &mut lookup) {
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
                        let mut lookup = |n: &str| self.names.iter().find(|(m, _)| m == n).map(|&(_, id)| Obj::User(id));
                        let Some(value) = object(rest, &mut at, &mut lookup) else { return };
                        if name == "resources" {
                            let Obj::Dict(entries) = value else { return };
                            for (key, value) in entries.0 {
                                self.put_resource(resources, &key, value);
                            }
                        } else if let Some(&(_, id)) = self.names.iter().find(|(n, _)| *n == name) {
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
    fn put_resource(&mut self, resources: &mut Dict, key: &[u8], value: Obj) {
        let existing = resources.0.iter().position(|(k, _)| k == key);
        match value {
            Obj::User(id) => {
                if let Some(index) = existing {
                    if resources.0[index].1 == Obj::User(id) {
                        return;
                    }
                    if let Obj::Dict(old) = resources.0[index].1.clone() {
                        if let Obj::Dict(target) = &mut self.objects[id as usize] {
                            for (k, v) in old.0 {
                                if target.0.iter().all(|(t, _)| *t != k) {
                                    target.0.push((k, v));
                                }
                            }
                        }
                    }
                }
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
                    for (k, v) in entries.0 {
                        if target.0.iter().all(|(t, _)| *t != k) {
                            target.0.push((k, v));
                        }
                    }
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
