// SPDX-License-Identifier: GPL-2.0-or-later
//
// Ported to Rust from parts of these files, and changed:
//   dvipdfmx, dvi.c:
//     Copyright (C) 2002-2021 by Jin-Hwan Cho and Shunsaku Hirata, the dvipdfmx project team.
//     Copyright (C) 2012-2015 by Khaled Hosny <khaledhosny@eglug.org>
//     Copyright (C) 1998, 1999 by Mark A. Wicks <mwicks@kettering.edu>
//   dvipdfmx, pdfdoc.c, pdfencoding.c:
//     Copyright (C) 2002-2021 by Jin-Hwan Cho, Matthias Franz, and Shunsaku Hirata, the dvipdfmx project team.
//     Copyright (C) 1998, 1999 by Mark A. Wicks <mwicks@kettering.edu>
//   dvipdfmx, pkfont.c:
//     Copyright (C) 2002-2021 by Jin-Hwan Cho and Shunsaku Hirata, the dvipdfmx project team.
//     Copyright (C) 1998, 1999 by Mark A. Wicks <mwicks@kettering.edu>
//   dvipdfmx, type1.c:
//     Copyright (C) 2002-2020 by Jin-Hwan Cho, Matthias Franz, and Shunsaku Hirata, the dvipdfmx project team.
//     Copyright (C) 1998, 1999 by Mark A. Wicks <mwicks@kettering.edu>
// Changed by TeXNova between 2026-12-17 and 2026-12-24.
//! dvi.c and pdfdoc.c: pages of XDV operations to a PDF document.

use std::collections::HashMap;
use std::sync::Arc;

use crate::undrawn::{self, Reason};

use super::specials::FormSpecial;
use super::dev::{sqxfw, DevFont, Device};
use super::obj::{Dict, Obj, Writer};
use super::sfnt::{u16_at, Sfnt};
use super::UsedGlyphs;

/// A TFM font as the XDV defines it, with its map-file record.
#[derive(Clone, Debug)]
pub(crate) struct TfmFace {
    /// Which font it is, for `undrawn`.
    pub key: usize,
    /// The TFM name, the font's identifier in the map.
    pub name: String,
    /// The scaled size in DVI units.
    pub size: i32,
    /// Character widths as TFM fix_words (0 for missing characters).
    pub fix_widths: Arc<[i32; 256]>,
    /// The Type 1 program and map options; None draws nothing.
    pub map: Option<MapRecord>,
    /// NTPF 1.6: its bitmaps, in place of a map record.
    pub bitmap: Option<Arc<crate::pdf::bitmap::BitmapFont>>,
}

#[derive(Clone, Debug)]
pub(crate) struct MapRecord {
    pub pfb: Arc<[u8]>,
    /// The map file's encoding vector, None for the font's own.
    pub encoding: Option<Arc<Vec<Option<String>>>>,
    /// The encoding vector's PostScript name, for its ToUnicode CMap.
    pub enc_name: String,
    pub extend: f64,
    pub slant: f64,
}

/// An XDV native font definition.
#[derive(Clone, Debug)]
pub(crate) struct NativeFace {
    pub path: String,
    pub index: u32,
    pub data: Arc<[u8]>,
    pub size: i32,
    pub vertical: bool,
    pub rgba: Option<u32>,
    pub extend: i32,
    pub slant: i32,
    pub embolden: i32,
}

/// One XDV drawing operation at an absolute DVI position (v downwards).
#[derive(Clone, Debug)]
pub(crate) enum Op<'a> {
    Char { h: i32, v: i32, font: usize, code: u8 },
    Glyphs { h: i32, v: i32, font: usize, glyphs: Vec<(i32, i32, u16)>, text: Box<[u16]> },
    Rule { h: i32, v: i32, width: i32, height: i32 },
    Special { h: i32, v: i32, text: &'a [u8] },
    /// NTPF's image mark (no XDV form): `text` places the job's image
    /// `object` with the page's origin at TeX's (0, 0).
    Image { object: i32, text: Vec<u8> },
    /// NTPF's tag 4, as the pdfTeX-mode writer: a literal in `mode` at
    /// (h, v), or at the page's lower left corner for None.
    Literal { at: Option<(i32, i32)>, mode: u8, text: Vec<u8> },
    /// \pdfsetmatrix's a b c d at (h, v).
    Transform { h: i32, v: i32, m: [f64; 4] },
    /// \pdfsave and \pdfrestore.
    Save,
    Restore,
    /// NTPF 1.7's tag 6: the job's form with its origin at (h, v).
    Form { h: i32, v: i32, object: i32 },
}

/// NTPF 1.7: an OBJECT 4, its marks as operations around its origin.
pub(crate) struct Form<'a> {
    pub ops: Vec<Op<'a>>,
    pub index: i32,
    pub size: [i32; 3],
    pub attr: &'a [u8],
    pub resources: &'a [u8],
}

pub(crate) type Forms<'a> = std::collections::BTreeMap<i32, Form<'a>>;

/// What content shows: resources its specials put, and the job's images
/// and forms, in the order first shown.
#[derive(Clone, Debug, Default)]
pub(crate) struct Shown {
    pub resources: Dict,
    pub images: Vec<i32>,
    pub forms: Vec<i32>,
    /// The forms of specials; `name_special` makes them resources.
    special: std::collections::BTreeSet<u32>,
}

/// A form between pdf:bxobj and pdf:exobj: what is around it.
struct Capture {
    name: String,
    bbox: [f64; 4],
    /// Its origin on the page, in bp.
    at: (f64, f64),
    dev: super::dev::Outer,
    state: super::specials::OuterState,
    shown: Shown,
}

/// The form of a pdf:bxobj.
pub(crate) struct SpecialForm {
    pub content: Vec<u8>,
    pub fonts: Vec<usize>,
    pub shown: Shown,
    /// Its bounding box's width and height.
    size: [f64; 2],
}

/// How deep forms of specials nest, as those of OBJECT 4.
const MAX_CAPTURES: usize = 32;

/// A form's content, ready to be written.
#[derive(Clone, Debug)]
pub(crate) struct FormOut {
    pub content: Vec<u8>,
    pub fonts: Vec<usize>,
    pub shown: Shown,
    pub index: i32,
    /// Its dictionary but for /Resources.
    pub dict: Dict,
}

#[derive(Clone, Debug)]
pub(crate) enum FontKind {
    Type1 { pfb: Arc<[u8]>, encoding: Option<Arc<Vec<Option<String>>>>, enc_name: String, used: Box<[bool; 256]> },
    /// pkfont.c's Type 3 font, one for each size (in scaled points).
    Bitmap { bitmap: Arc<crate::pdf::bitmap::BitmapFont>, size: i32, fix_widths: Arc<[i32; 256]>, used: Box<[bool; 256]> },
    Cid { data: Arc<[u8]>, index: u32, truetype: bool, vertical: bool, used: UsedGlyphs, gid_to_cid: Option<Arc<Vec<u16>>> },
}

/// A PDF font (pdf_font) and its resource name.
#[derive(Clone, Debug)]
pub(crate) struct PdfFont {
    /// Those of the TfmFaces it is for.
    pub keys: Vec<usize>,
    pub ident: String,
    pub resource: String,
    pub kind: FontKind,
}

struct LoadedNative {
    dev_font: usize,
    advances: Vec<i32>,
    rgba: Option<u32>,
}

/// A written page: its content and the fonts it names.
#[derive(Clone, Debug)]
pub(crate) struct PageOut {
    pub content: Vec<u8>,
    pub fonts: Vec<usize>,
    pub media_box: [f64; 4],
    pub shown: Shown,
    /// TeX's origin from the top left, in bp.
    pub origin: (f64, f64),
}

/// What a XeTeX-mode NTPF job writes before its fonts and pages, as the
/// pdfTeX-mode writer writes it: the job's objects, the pages' annotations,
/// destinations and images, the outlines and the name tree.
pub(crate) struct Prelude {
    /// HEADER, then those objects.
    pub data: Vec<u8>,
    /// Each object's offset in `data` by number from 1; none for a number
    /// written later (a page) or free.
    pub offsets: Vec<Option<usize>>,
    /// The pages of the range: each one's number, /Annots and images
    /// (resource name, object).
    pub pages: Vec<PreludePage>,
    /// NTPF 1.7: the forms to write.
    pub forms: Vec<PreludeForm>,
    /// The images of `Interp::special_forms`.
    pub special_images: std::collections::BTreeMap<u32, Vec<(String, u32)>>,
    /// The catalog's entries after /Pages.
    pub catalog: Vec<u8>,
    /// \pdfinfo's text, and \pdfinfoomitdate.
    pub info: Vec<u8>,
    pub info_omit_date: bool,
    /// SETTINGS' producer, for /Producer in place of the backend's name.
    pub producer: Option<Vec<u8>>,
    /// \pdfpagesattr's text.
    pub pages_attr: Vec<u8>,
}

pub(crate) struct PreludeForm {
    pub object: i32,
    pub images: Vec<(String, u32)>,
    /// The job's number for its /Resources.
    pub resources: Option<u32>,
}

pub(crate) struct PreludePage {
    pub object: u32,
    pub annots: Vec<u32>,
    pub images: Vec<(String, u32)>,
}

/// The paper: width and height in bp.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Paper {
    pub width: f64,
    pub height: f64,
}

/// A4, dvipdfmx's default paper in TeX Live.
pub(crate) const A4: Paper = Paper { width: 595.276, height: 841.89 };

/// dvi.c's interpreter state over a document.
pub(crate) struct Interp {
    pub dev: Device,
    pub fonts: Vec<PdfFont>,
    font_ids: usize,
    tfm_loaded: HashMap<usize, usize>,
    native_loaded: HashMap<usize, LoadedNative>,
    tfm_dev: HashMap<(String, i32), usize>,
    native_dev: HashMap<(String, i32), usize>,
    pub pages: Vec<PageOut>,
    /// The job's default paper D; `first_paper` is page 1's (/Pages').
    pub paper: Paper,
    pub first_paper: Option<Paper>,
    /// m, \mag / 1000.
    mag: f64,
    pub specials: super::specials::Specials,
    /// The forms made so far, by object.
    pub forms: std::collections::BTreeMap<i32, FormOut>,
    /// What is wrong with a form.
    pub error: Option<String>,
    /// The forms of pdf:bxobj, by the number of their named object, which
    /// has their dictionary.
    pub special_forms: std::collections::BTreeMap<u32, SpecialForm>,
    /// NTPF 1.7: the forms to write, and the images something names.
    pub written_forms: Vec<i32>,
    pub written_images: Vec<i32>,
}

impl Interp {
    /// dvi2pts for TeX's num/den at magnification `mag` (1000: none).
    pub fn new(num: u32, den: u32, mag: u32, paper: Paper) -> Self {
        let mag = f64::from(mag) / 1000.0;
        let dvi2pts = f64::from(num) / f64::from(den) * (72.0 / 254000.0) * mag;
        Self {
            dev: Device::new(dvi2pts, 3),
            fonts: Vec::new(),
            font_ids: 0,
            tfm_loaded: HashMap::new(),
            native_loaded: HashMap::new(),
            tfm_dev: HashMap::new(),
            native_dev: HashMap::new(),
            pages: Vec::new(),
            paper,
            first_paper: None,
            mag,
            specials: super::specials::Specials::default(),
            forms: Default::default(),
            error: None,
            special_forms: Default::default(),
            written_forms: Vec::new(),
            written_images: Vec::new(),
        }
    }

    /// pdf_dev_locate_font for a TFM font (dvi_locate_font).
    fn locate_tfm(&mut self, tfm: &[TfmFace], index: usize) -> Option<usize> {
        if let Some(&dev) = self.tfm_loaded.get(&index) {
            return Some(dev);
        }
        let face = &tfm[index];
        if face.map.is_none() && face.bitmap.is_none() {
            return None;
        }
        let key = (face.name.clone(), face.size);
        let dev = match self.tfm_dev.get(&key) {
            Some(&dev) => dev,
            None => {
                let font_id = match self.fonts.iter().position(|font| font.ident == face.name) {
                    Some(font) => font,
                    None => {
                        let id = self.font_ids;
                        self.font_ids += 1;
                        self.fonts.push(PdfFont {
                            keys: Vec::new(),
                            ident: face.name.clone(),
                            resource: format!("F{id}"),
                            kind: match (&face.bitmap, &face.map) {
                                (Some(bitmap), _) => FontKind::Bitmap {
                                    bitmap: bitmap.clone(),
                                    size: face.size,
                                    fix_widths: face.fix_widths.clone(),
                                    used: Box::new([false; 256]),
                                },
                                (None, map) => {
                                    let map = map.as_ref()?;
                                    FontKind::Type1 {
                                        pfb: map.pfb.clone(),
                                        encoding: map.encoding.clone(),
                                        enc_name: map.enc_name.clone(),
                                        used: Box::new([false; 256]),
                                    }
                                }
                            },
                        });
                        self.fonts.len() - 1
                    }
                };
                self.dev.fonts.push(DevFont {
                    short_name: self.fonts[font_id].resource.clone(),
                    font_id,
                    sptsize: face.size,
                    composite: false,
                    wmode: false,
                    extend: face.map.as_ref().map_or(1.0, |map| map.extend),
                    slant: face.map.as_ref().map_or(0.0, |map| map.slant),
                    bold: 0.0,
                    used_on_this_page: false,
                });
                let dev = self.dev.fonts.len() - 1;
                self.tfm_dev.insert(key, dev);
                dev
            }
        };
        self.fonts[self.dev.fonts[dev].font_id].keys.push(face.key);
        self.tfm_loaded.insert(index, dev);
        Some(dev)
    }

    /// dvi_locate_native_font.
    fn locate_native(&mut self, native: &[NativeFace], index: usize) -> Option<&LoadedNative> {
        if !self.native_loaded.contains_key(&index) {
            let face = &native[index];
            let sfnt = Sfnt::open(&face.data, face.index)?;
            let metrics = sfnt.metrics()?;
            let key = format!(
                "{}/{}/{}/{}/{}/{}",
                face.path,
                face.index,
                if face.vertical { 'V' } else { 'H' },
                face.extend,
                face.slant,
                face.embolden
            );
            let extend = f64::from(face.extend) / 65536.0;
            // Advances from hmtx (vmtx for vertical layout, if present).
            let upem = f64::from(metrics.units_per_em);
            let num_glyphs = metrics.num_glyphs;
            let long = if face.vertical && sfnt.find(b"vmtx").is_some() {
                let vhea = sfnt.table(b"vhea")?;
                sfnt.long_metrics(b"vmtx", num_glyphs, u16_at(vhea, 34)?)?
            } else {
                sfnt.long_metrics(b"hmtx", num_glyphs, metrics.long_hor_metrics)?
            };
            let size = f64::from(face.size);
            let advances = long.iter().map(|&(advance, _)| (size * (f64::from(advance) / upem) * extend) as i32).collect();
            let dev_key = (key.clone(), face.size);
            let dev = match self.native_dev.get(&dev_key) {
                Some(&dev) => dev,
                None => {
                    let font_id = match self.fonts.iter().position(|font| font.ident == key) {
                        Some(font) => font,
                        None => {
                            // An alias and the Type0 font: two font ids.
                            let id = self.font_ids + 1;
                            self.font_ids += 2;
                            let truetype = sfnt.find(b"CFF ").is_none();
                            let gid_to_cid = if truetype {
                                None
                            } else {
                                super::cidtype0::gid_to_cid_map(&face.data, face.index).and_then(|map| {
                                    (!map.iter().enumerate().all(|(gid, &cid)| gid == usize::from(cid))).then(|| Arc::new(map))
                                })
                            };
                            self.fonts.push(PdfFont {
                                keys: Vec::new(),
                                ident: key.clone(),
                                resource: format!("F{id}"),
                                kind: FontKind::Cid {
                                    data: face.data.clone(),
                                    index: face.index,
                                    truetype,
                                    vertical: face.vertical,
                                    used: UsedGlyphs::new(),
                                    gid_to_cid,
                                },
                            });
                            self.fonts.len() - 1
                        }
                    };
                    self.dev.fonts.push(DevFont {
                        short_name: self.fonts[font_id].resource.clone(),
                        font_id,
                        sptsize: face.size,
                        composite: true,
                        wmode: face.vertical,
                        extend,
                        slant: f64::from(face.slant) / 65536.0,
                        bold: f64::from(face.embolden) / 65536.0,
                        used_on_this_page: false,
                    });
                    let dev = self.dev.fonts.len() - 1;
                    self.native_dev.insert(dev_key, dev);
                    dev
                }
            };
            self.native_loaded.insert(index, LoadedNative { dev_font: dev, advances, rgba: face.rgba });
        }
        self.native_loaded.get(&index)
    }

    /// One page: bop, the operations, eop.
    pub fn page(&mut self, ops: &[Op<'_>], tfm: &[TfmFace], native: &[NativeFace], forms: &Forms<'_>) {
        // As xdvipdfmx: the page starts at D; its specials, in
        // order, change it (and D: a papersize, or anything on page 1).
        let first = self.first_paper.is_none();
        let mut default = (self.paper.width, self.paper.height);
        let mut size = default;
        // §3.9: every page's origin starts at 1 true inch.
        let mut offsets = (72.0, 72.0);
        for op in ops {
            if let Op::Special { text, .. } = op {
                super::specials::scan_pagesize(text, &mut size, &mut offsets, &mut default, first, self.mag);
            }
        }
        self.paper = Paper { width: default.0, height: default.1 };
        if first {
            self.first_paper = Some(self.paper);
        }
        // dvi_do_page: the origin at the offsets from the top left.
        let m = [1.0, 0.0, 0.0, 1.0, offsets.0, size.1 - offsets.1];
        let colors = self.specials.color_ops();
        self.dev.bop(&m, &colors);
        let mut shown = Shown::default();
        self.specials.start_page();
        self.run(ops, tfm, native, forms, &mut shown, (-offsets.0, offsets.1 - size.1));
        self.dev.eop();
        self.dev.raw(b"\n");
        let page_fonts = std::mem::take(&mut self.dev.page_fonts);
        let fonts = self.pdf_fonts(&page_fonts);
        self.pages.push(PageOut {
            content: std::mem::take(&mut self.dev.content),
            fonts,
            media_box: [0.0, 0.0, size.0, size.1],
            shown,
            origin: offsets,
        });
    }

    /// The PDF fonts of these device fonts, each once.
    fn pdf_fonts(&self, page_fonts: &[usize]) -> Vec<usize> {
        let mut fonts = Vec::new();
        for &dev in page_fonts {
            let font = self.dev.fonts[dev].font_id;
            if !fonts.contains(&font) {
                fonts.push(font);
            }
        }
        fonts
    }

    /// NTPF 1.7: a form's content, made once, where it is first shown. The
    /// server has checked that forms do not nest without end.
    pub fn form(&mut self, object: i32, tfm: &[TfmFace], native: &[NativeFace], forms: &Forms<'_>) {
        let Some(form) = forms.get(&object).filter(|_| !self.forms.contains_key(&object)) else { return };
        let outer = self.dev.begin_form();
        let state = self.specials.enter_form();
        let colors = self.specials.color_ops();
        self.dev.raw(&colors);
        let mut shown = Shown::default();
        let mut attr = self.entries(form.attr, object, "attr");
        for (key, value) in self.entries(form.resources, object, "resources").0 {
            self.specials.put_resource(&mut shown.resources, &key, value);
        }
        self.take_resources(&mut attr, &mut shown);
        self.run(&form.ops, tfm, native, forms, &mut shown, (0.0, 0.0));
        let (content, dev_fonts) = self.dev.end_form(outer);
        self.specials.leave_form(state);
        let fonts = self.pdf_fonts(&dev_fonts);
        let bp = |sp: i32| f64::from(sp) * self.dev.dvi2pts;
        let [width, height, depth] = form.size;
        let dict = Self::form_dict([0.0, bp(depth.saturating_neg()), bp(width), bp(height)], &attr);
        self.forms.insert(object, FormOut { content, fonts, shown, index: form.index, dict });
    }

    /// Moves the /Resources of a form's own entries to what it shows, and
    /// drops what the writer says itself.
    fn take_resources(&mut self, attr: &mut Dict, shown: &mut Shown) {
        if let Some(value) = attr.get("Resources").cloned() {
            for (key, value) in self.specials.category(&value).0 {
                self.specials.put_resource(&mut shown.resources, &key, value);
            }
        }
        for key in ["Resources", "Length", "Filter", "DecodeParms", "Type", "Subtype"] {
            attr.remove(key);
        }
    }

    /// A form's dictionary but for /Resources.
    fn form_dict(bbox: [f64; 4], attr: &Dict) -> Dict {
        let mut dict = Dict::new();
        dict.set("Type", Obj::name("XObject"));
        dict.set("Subtype", Obj::name("Form"));
        dict.set("FormType", Obj::Num(1.0));
        dict.set("BBox", Obj::Array(bbox.map(|value| Obj::Num(super::sfnt::round_to(value, 0.001))).to_vec()));
        dict.set("Matrix", Obj::Array([1.0, 0.0, 0.0, 1.0, 0.0, 0.0].map(Obj::Num).to_vec()));
        dict.merge(attr);
        dict
    }

    /// pdf:bxobj: what follows is the form's, up to its pdf:exobj.
    fn begin_capture(&mut self, name: String, bbox: [f64; 4], at: (f64, f64), shown: &mut Shown) -> Capture {
        let dev = self.dev.begin_form();
        let state = self.specials.enter_special_form();
        let colors = self.specials.color_ops();
        self.dev.raw(&colors);
        Capture { name, bbox, at, dev, state, shown: std::mem::take(shown) }
    }

    /// pdf:exobj, with the special's dictionary; None at the end of a page
    /// or form without one: the form is lost.
    fn end_capture(&mut self, capture: Capture, attr: Option<&[u8]>, shown: &mut Shown) {
        let mut own = std::mem::replace(shown, capture.shown);
        self.name_special(&mut own);
        let mut attr = attr.map(|text| self.specials.dictionary(text));
        if let Some(attr) = &mut attr {
            self.take_resources(attr, &mut own);
        }
        let (content, dev_fonts) = self.dev.end_form(capture.dev);
        self.specials.leave_form(capture.state);
        // xdvipdfmx: "Object @name already defined."
        let Some(attr) = attr.filter(|_| self.specials.named(&capture.name).is_none()) else { return };
        let fonts = self.pdf_fonts(&dev_fonts);
        let id = self.specials.objects.len() as u32;
        // As xdvipdfmx: the content keeps the page's coordinates, for what
        // direct literals say; the matrix brings the origin to (0, 0).
        let ([left, down, right, up], (x, y)) = (capture.bbox, capture.at);
        let round = |value: f64| super::sfnt::round_to(value, 0.001);
        let mut dict = Self::form_dict([left + x, down + y, right + x, up + y], &Dict::new());
        dict.set("Matrix", Obj::Array([1.0, 0.0, 0.0, 1.0, round(-x), round(-y)].map(Obj::Num).to_vec()));
        dict.merge(&attr);
        self.specials.define(&capture.name, Obj::Dict(dict), Some(Vec::new()));
        self.special_forms.insert(id, SpecialForm { content, fonts, shown: own, size: [right - left, up - down] });
    }

    /// The /XObject entries of the forms pdf:uxobj showed.
    fn name_special(&mut self, shown: &mut Shown) {
        let entries: Vec<_> = std::mem::take(&mut shown.special).into_iter().map(|id| (format!("Fx{id}").into_bytes(), Obj::User(id))).collect();
        if !entries.is_empty() {
            self.specials.put_resource(&mut shown.resources, b"XObject", Obj::Dict(Dict(entries)));
        }
    }

    /// pdf:uxobj of a form made before.
    fn use_form(&mut self, name: &str, size: &super::specials::Dimensions, at: (i32, i32), shown: &mut Shown) {
        let Some(id) = self.specials.named(name) else { return };
        let Some(form) = self.special_forms.get(&id) else { return };
        let (ox, oy) = self.specials.origin();
        let m = size.placing(form.size, f64::from(at.0) * self.dev.dvi2pts - ox, -f64::from(at.1) * self.dev.dvi2pts - oy);
        shown.special.insert(id);
        self.dev.graphics_mode();
        self.dev.gsave();
        self.dev.concat(&m);
        self.dev.raw(format!(" /Fx{id} Do").as_bytes());
        self.dev.grestore();
    }

    fn entries(&mut self, source: &[u8], object: i32, field: &str) -> Dict {
        self.specials.entries(source).unwrap_or_else(|| {
            self.error.get_or_insert_with(|| format!("form {object}: {field} is not a dictionary's entries"));
            Dict::new()
        })
    }

    /// The operations of a page or form; `corner` is where a literal
    /// without a position goes.
    fn run(&mut self, ops: &[Op<'_>], tfm: &[TfmFace], native: &[NativeFace], forms: &Forms<'_>, shown: &mut Shown, corner: (f64, f64)) {
        // The forms of specials that are open, and how many more were
        // opened beyond the limit: those show nothing.
        let mut captures: Vec<Capture> = Vec::new();
        let mut skipped = 0usize;
        for op in ops {
            if let &Op::Special { h, v, text } = op {
                match super::specials::form_special(text) {
                    Some(FormSpecial::Begin(..)) if skipped > 0 || captures.len() == MAX_CAPTURES => skipped += 1,
                    Some(FormSpecial::End(_)) if skipped > 0 => skipped -= 1,
                    _ if skipped > 0 => {}
                    Some(FormSpecial::Begin(name, bbox)) => {
                        let at = (f64::from(h) * self.dev.dvi2pts, -f64::from(v) * self.dev.dvi2pts);
                        captures.push(self.begin_capture(name, bbox, at, shown));
                    }
                    Some(FormSpecial::End(attr)) => {
                        let Some(capture) = captures.pop() else { continue };
                        self.end_capture(capture, Some(attr), shown);
                    }
                    Some(FormSpecial::Use(name, size)) => self.use_form(&name, &size, (h, v), shown),
                    None => self.specials.exec(&mut self.dev, h, v, text, &mut shown.resources),
                }
                continue;
            }
            if skipped > 0 {
                continue;
            }
            match op {
                &Op::Char { h, v, font, code } => {
                    let Some(dev) = self.locate_tfm(tfm, font) else { continue };
                    let width = sqxfw(tfm[font].size, tfm[font].fix_widths[usize::from(code)]);
                    let font_id = self.dev.fonts[dev].font_id;
                    if let FontKind::Type1 { used, .. } | FontKind::Bitmap { used, .. } = &mut self.fonts[font_id].kind {
                        used[usize::from(code)] = true;
                    }
                    self.dev.set_string(h, v.saturating_neg(), &[code], width, dev);
                }
                Op::Glyphs { h, v, font, glyphs, text } => {
                    let face = &native[*font];
                    let loaded = self.locate_native(native, *font).map(|loaded| (loaded.dev_font, loaded.advances.clone()));
                    // The glyphs the font does not have; all of them when it
                    // cannot be read.
                    let count = loaded.as_ref().map_or(0, |(_, advances)| advances.len());
                    if glyphs.iter().any(|glyph| usize::from(glyph.2) >= count) {
                        undrawn::native_lacks(&face.path, face.index, glyphs.iter().map(|glyph| glyph.2).filter(|&glyph| usize::from(glyph) >= count));
                    }
                    let Some((dev, advances)) = loaded else { continue };
                    let font_id = self.dev.fonts[dev].font_id;
                    if !text.is_empty() {
                        self.dev.graphics_mode();
                        self.dev.raw(b"\n/Span << /ActualText (");
                        super::obj::escape_string(&text_string(text), &mut self.dev.content);
                        self.dev.raw(b") >> BDC");
                    }
                    for &(x, y, gid) in glyphs {
                        let advance = advances.get(usize::from(gid)).copied().unwrap_or(0);
                        let code = match &mut self.fonts[font_id].kind {
                            FontKind::Cid { used, gid_to_cid, .. } => {
                                let cid = gid_to_cid.as_ref().map_or(gid, |map| map.get(usize::from(gid)).copied().unwrap_or(0));
                                used.insert(cid);
                                cid
                            }
                            FontKind::Type1 { .. } | FontKind::Bitmap { .. } => gid,
                        };
                        self.dev.set_string(h.saturating_add(x), v.saturating_neg().saturating_sub(y), &code.to_be_bytes(), advance, dev);
                    }
                    if !text.is_empty() {
                        self.dev.graphics_mode();
                        self.dev.raw(b" EMC");
                    }
                }
                &Op::Rule { h, v, width, height } => {
                    if width > 0 && height > 0 {
                        self.dev.set_rule(h, v.saturating_neg(), width, height);
                    }
                }
                Op::Special { .. } => {}
                Op::Literal { at, mode, text } => {
                    // pdf:literal: a literal set at the current point is
                    // written between translations to it and back.
                    let (x, y) = match *at {
                        Some((h, v)) => (f64::from(h) * self.dev.dvi2pts, -f64::from(v) * self.dev.dvi2pts),
                        None => corner,
                    };
                    let mut moved = false;
                    match *mode {
                        crate::layout::SET_ORIGIN => {
                            self.dev.graphics_mode();
                            moved = super::sfnt::round_to(x, 0.001) != 0.0 || super::sfnt::round_to(y, 0.001) != 0.0;
                            if moved {
                                self.dev.concat(&[1.0, 0.0, 0.0, 1.0, x, y]);
                            }
                        }
                        crate::layout::DIRECT_ALWAYS => self.dev.end_string(),
                        _ => self.dev.graphics_mode(),
                    }
                    self.dev.raw(b" ");
                    self.dev.raw(text);
                    self.dev.raw(b"\n");
                    if moved {
                        self.dev.concat(&[1.0, 0.0, 0.0, 1.0, -x, -y]);
                    }
                }
                &Op::Transform { h, v, m } => {
                    // pdf_out_setmatrix at (x, y): T(x, y) M T(-x, -y).
                    self.dev.graphics_mode();
                    let (x, y) = (f64::from(h) * self.dev.dvi2pts, -f64::from(v) * self.dev.dvi2pts);
                    self.dev.concat(&[m[0], m[1], m[2], m[3], x - m[0] * x - m[2] * y, y - m[1] * x - m[3] * y]);
                }
                Op::Save => {
                    self.dev.graphics_mode();
                    self.dev.gsave();
                }
                Op::Restore => {
                    self.dev.graphics_mode();
                    self.dev.grestore();
                }
                Op::Image { object, text } => {
                    self.dev.graphics_mode();
                    self.dev.raw(b"\n");
                    self.dev.raw(text);
                    if !shown.images.contains(object) {
                        shown.images.push(*object);
                    }
                }
                &Op::Form { h, v, object } => {
                    let Some(form) = forms.get(&object) else { continue };
                    self.form(object, tfm, native, forms);
                    let (ox, oy) = self.specials.origin();
                    let mut text = b" q 1 0 0 1 ".to_vec();
                    super::obj::dtoa(f64::from(h) * self.dev.dvi2pts - ox, 3, &mut text);
                    text.push(b' ');
                    super::obj::dtoa(-f64::from(v) * self.dev.dvi2pts - oy, 3, &mut text);
                    text.extend_from_slice(format!(" cm /Fm{} Do Q", form.index).as_bytes());
                    self.dev.graphics_mode();
                    self.dev.raw(&text);
                    if !shown.forms.contains(&object) {
                        shown.forms.push(object);
                    }
                }
            }
        }
        while let Some(capture) = captures.pop() {
            self.end_capture(capture, None, shown);
        }
        self.name_special(shown);
    }
}

/// A subset tag from the font and its glyphs, stable across runs (where
/// xdvipdfmx draws random letters).
pub(crate) fn subset_tag(name: &str, used: &[u8]) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &byte in name.as_bytes().iter().chain(used) {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    (0..6)
        .map(|_| {
            let letter = (b'A' + (hash % 26) as u8) as char;
            hash /= 26;
            letter
        })
        .collect()
}

/// Writes the fonts' objects; returns each font's reference.
pub(crate) fn write_fonts(pdf: &mut Writer, fonts: &[PdfFont], agl: &super::agl::GlyphList) -> Vec<Option<u32>> {
    fonts.iter().map(|font| write_cached_font(pdf, font, agl)).collect()
}

/// The subset cache: a font's objects by font program and glyph set, so a
/// document written again (a keystroke's preview) subsets and compresses
/// only fonts whose glyphs changed.
/// With them, the characters it could not draw.
type FontCache = std::collections::HashMap<Vec<u8>, (Arc<super::obj::Recording>, Option<u32>, Arc<Vec<(u16, Reason)>>)>;

static FONT_CACHE: std::sync::OnceLock<std::sync::Mutex<(FontCache, usize)>> = std::sync::OnceLock::new();

/// At most this many bytes of compressed font objects are kept.
const FONT_CACHE_BYTES: usize = 256 << 20;

fn font_key(font: &PdfFont) -> Vec<u8> {
    let mut key = font.ident.clone().into_bytes();
    key.push(0);
    match &font.kind {
        FontKind::Cid { data, index, truetype, vertical, used, .. } => {
            key.extend((data.as_ptr() as usize).to_le_bytes());
            key.extend(data.len().to_le_bytes());
            key.extend(index.to_le_bytes());
            key.extend([u8::from(*truetype), u8::from(*vertical)]);
            for cid in used.iter() {
                key.extend(cid.to_le_bytes());
            }
        }
        FontKind::Type1 { pfb, encoding, enc_name, used } => {
            // The program's content: each writing copies it anew.
            use std::hash::{Hash as _, Hasher as _};
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            pfb.hash(&mut hasher);
            key.extend(hasher.finish().to_le_bytes());
            key.extend(pfb.len().to_le_bytes());
            key.extend(enc_name.as_bytes());
            key.push(u8::from(encoding.is_some()));
            if let Some(encoding) = encoding {
                for name in encoding.iter() {
                    key.extend(name.as_deref().unwrap_or("").as_bytes());
                    key.push(0);
                }
            }
            key.extend(used.iter().map(|&on| u8::from(on)));
        }
        // Never cached (write_cached_font).
        FontKind::Bitmap { .. } => {}
    }
    key
}

/// Why `write_font` gave up on `font`.
fn unembeddable(font: &PdfFont) -> &'static str {
    match &font.kind {
        FontKind::Cid { data, index, .. } => {
            if Sfnt::open(data, *index).is_some_and(|sfnt| sfnt.find(b"CFF2").is_some()) {
                "it is a variable font with CFF2 outlines, which xdvipdfmx cannot embed either; use a static (non-variable) version of the font"
            } else {
                "its TrueType or CFF outlines could not be read"
            }
        }
        FontKind::Type1 { .. } => "its Type 1 program could not be read",
        FontKind::Bitmap { .. } => "its size is 0",
    }
}

fn write_cached_font(pdf: &mut Writer, font: &PdfFont, agl: &super::agl::GlyphList) -> Option<u32> {
    let mut dropped = Vec::new();
    // Quick to write, and its name says nothing about its bitmaps.
    if matches!(font.kind, FontKind::Bitmap { .. }) {
        let root = write_font(pdf, font, agl, &mut dropped);
        note_undrawn(font, &dropped);
        return root;
    }
    let cache = FONT_CACHE.get_or_init(Default::default);
    let key = font_key(font);
    let found = cache.lock().ok().and_then(|cache| cache.0.get(&key).cloned());
    let (recording, root, dropped) = match found {
        Some(found) => found,
        None => {
            let mut recording = super::obj::Recording::default();
            let root = write_font(&mut recording, font, agl, &mut dropped);
            let (recording, dropped) = (Arc::new(recording), Arc::new(dropped));
            if let Ok(mut cache) = cache.lock() {
                let size = recording.size() + dropped.len() * std::mem::size_of::<(u16, Reason)>();
                if cache.1 + size > FONT_CACHE_BYTES {
                    *cache = Default::default();
                }
                cache.1 += size;
                cache.0.insert(key, (recording.clone(), root, dropped.clone()));
            }
            (recording, root, dropped)
        }
    };
    note_undrawn(font, &dropped);
    let labels = recording.replay(pdf);
    root.map(|root| labels[root as usize])
}

/// The characters `write_font` left out.
fn note_undrawn(font: &PdfFont, dropped: &[(u16, Reason)]) {
    if dropped.is_empty() {
        return;
    }
    match &font.kind {
        FontKind::Cid { index, gid_to_cid, .. } => {
            // The glyph numbers of the CIDs. The identity of a native font is
            // its file, then face, direction, size and variations.
            let file = font.ident.rsplitn(6, '/').last().unwrap_or(&font.ident);
            match gid_to_cid {
                None => undrawn::native_lacks(file, *index, dropped.iter().map(|&(cid, _)| cid)),
                Some(map) => {
                    let cids: std::collections::HashSet<u16> = dropped.iter().map(|&(cid, _)| cid).collect();
                    undrawn::native_lacks(file, *index, (0..=u16::MAX).zip(map.iter()).filter(|(_, cid)| cids.contains(cid)).map(|(gid, _)| gid));
                }
            }
        }
        FontKind::Type1 { .. } | FontKind::Bitmap { .. } => {
            for (&key, &(code, reason)) in font.keys.iter().flat_map(|key| dropped.iter().map(move |dropped| (key, dropped))) {
                undrawn::lacks(key, code as u8, reason);
            }
        }
    }
}

fn write_font(pdf: &mut dyn super::obj::Sink, font: &PdfFont, agl: &super::agl::GlyphList, dropped: &mut Vec<(u16, Reason)>) -> Option<u32> {
    match &font.kind {
        FontKind::Cid { data, index, truetype, vertical, used, .. } => {
            let sfnt = Sfnt::open(data, *index)?;
            let mut used_bytes = Vec::new();
            for cid in used.iter() {
                used_bytes.extend(cid.to_be_bytes());
            }
            let ps_name = sfnt.ps_name()?;
            let tag = subset_tag(&ps_name, &used_bytes);
            let mut fontname = format!("{tag}+{ps_name}");
            let cmap_name = if *vertical { "Identity-V" } else { "Identity-H" };
            let type0 = pdf.alloc();
            let cidfont = pdf.alloc();
            let mut cid_dict = Dict::new();
            cid_dict.set("Type", Obj::name("Font"));
            let mut descriptor;
            let fontfile = pdf.alloc();
            let cidset;
            let type0_name;
            let mut descriptor_at = None;
            if *truetype {
                let subset = super::truetype::subset(&sfnt, used)?;
                cid_dict.set("Subtype", Obj::name("CIDFontType2"));
                cid_dict.set("BaseFont", Obj::Name(fontname.clone().into_bytes()));
                descriptor = super::truetype::font_descriptor(&sfnt)?;
                cid_dict.set("CIDSystemInfo", cid_system_info());
                cid_dict.set("DW", Obj::Num(subset.dw));
                if let Some(w) = subset.w {
                    let w_ref = pdf.alloc();
                    pdf.object(w_ref, &w);
                    cid_dict.set("W", Obj::Ref(w_ref));
                }
                cid_dict.set("CIDToGIDMap", Obj::name("Identity"));
                let mut dict = Dict::new();
                dict.set("Length1", Obj::Num(subset.font_file.len() as f64));
                pdf.stream(fontfile, dict, &subset.font_file, true);
                descriptor.set("FontFile2", Obj::Ref(fontfile));
                cidset = subset.cid_set;
                type0_name = fontname.clone();
            } else {
                {
                    let subset = super::cidtype0::subset(data, *index, used, &tag, *vertical)?;
                    dropped.extend(subset.missing.iter().map(|&cid| (cid, Reason::NoGlyph)));
                    descriptor_at = Some(3 + subset.descriptor_at);
                    // The CFF's own name (a TTC's faces can share one CFF).
                    fontname = format!("{tag}+{}", subset.base_font);
                    cid_dict.set("Subtype", Obj::name("CIDFontType0"));
                    cid_dict.set("BaseFont", Obj::Name(format!("{tag}+{}", subset.base_font).into_bytes()));
                    for (key, value) in subset.cid_font.0 {
                        let value = match value {
                            array @ Obj::Array(_) if key == b"W" || key == b"W2" => {
                                let w_ref = pdf.alloc();
                                pdf.object(w_ref, &array);
                                Obj::Ref(w_ref)
                            }
                            other => other,
                        };
                        cid_dict.set_bytes(&key, value);
                    }
                    descriptor = subset.descriptor;
                    let mut dict = Dict::new();
                    dict.set("Subtype", Obj::name("CIDFontType0C"));
                    pdf.stream(fontfile, dict, &subset.font_file, true);
                    descriptor.set("FontFile3", Obj::Ref(fontfile));
                    cidset = subset.cid_set.unwrap_or_default();
                    type0_name = format!("{tag}+{}-{cmap_name}", subset.base_font);
                }
            }
            descriptor.set("Type", Obj::name("FontDescriptor"));
            descriptor.set("FontName", Obj::Name(fontname.clone().into_bytes()));
            if !cidset.is_empty() {
                let cidset_ref = pdf.alloc();
                pdf.stream(cidset_ref, Dict::new(), &cidset, true);
                descriptor.set("CIDSet", Obj::Ref(cidset_ref));
            }
            let descriptor_ref = pdf.alloc();
            pdf.object(descriptor_ref, &Obj::Dict(move_type_first(descriptor)));
            match descriptor_at {
                Some(at) if at <= cid_dict.0.len() => cid_dict.0.insert(at, (b"FontDescriptor".to_vec(), Obj::Ref(descriptor_ref))),
                _ => cid_dict.set("FontDescriptor", Obj::Ref(descriptor_ref)),
            }
            pdf.object(cidfont, &Obj::Dict(cid_dict));
            let mut dict = Dict::new();
            dict.set("Type", Obj::name("Font"));
            dict.set("Subtype", Obj::name("Type0"));
            dict.set("BaseFont", Obj::Name(type0_name.into_bytes()));
            dict.set("Encoding", Obj::name(cmap_name));
            dict.set("DescendantFonts", Obj::Array(vec![Obj::Ref(cidfont)]));
            let gid_to_cid: Vec<u16>;
            let names = if *truetype { None } else { super::cidtype0::glyph_info(data, *index) };
            gid_to_cid = names.as_ref().map(|(map, _)| map.clone()).unwrap_or_default();
            let glyph_names = names.and_then(|(_, names)| names);
            let name_of = |gid: u16| glyph_names.as_ref().and_then(|names| names.get(usize::from(gid)).cloned());
            let info = super::tounicode::GlyphInfo { gid_to_cid, cff_name: Some(&name_of) };
            if let Some(cmap) = super::tounicode::native(&sfnt, &fontname, used, &info, Some(agl)) {
                let tounicode = pdf.alloc();
                pdf.stream(tounicode, Dict::new(), &cmap, true);
                dict.set("ToUnicode", Obj::Ref(tounicode));
            }
            pdf.object(type0, &Obj::Dict(dict));
            Some(type0)
        }
        FontKind::Bitmap { bitmap, size, fix_widths, used } => {
            dropped.extend((0..=255u8).filter(|&code| used[usize::from(code)] && !bitmap.has(code)).map(|code| (code.into(), Reason::NoGlyph)));
            write_bitmap_font(pdf, bitmap, *size, fix_widths, used)
        }
        FontKind::Type1 { pfb, encoding, enc_name, used } => {
            let mut used_bytes = Vec::new();
            for (code, &on) in used.iter().enumerate() {
                if on {
                    used_bytes.push(code as u8);
                }
            }
            let name = super::t1::font_name(pfb)?;
            let tag = subset_tag(&name, &used_bytes);
            let encoding_vec = encoding.as_ref().map(|vector| vector.as_slice());
            let font = super::t1::load(pfb, encoding_vec, used, &tag).ok()?;
            for code in (0..256).filter(|&code| used[code] && !font.used[code]) {
                let named = font.encoding[code].as_deref().is_some_and(|name| name != ".notdef");
                dropped.push((code as u16, if named { Reason::NoGlyph } else { Reason::NoName }));
            }
            let fullname = format!("{tag}+{}", font.font_name);
            let reference = pdf.alloc();
            let mut dict = Dict::new();
            dict.set("Type", Obj::name("Font"));
            dict.set("Subtype", Obj::name("Type1"));
            // type1.c: the font's own encoding, before unused glyphs drop.
            if encoding.is_none() {
                if let Some(cmap) = simple_tounicode(&fullname, &font.encoding, used, agl) {
                    let tounicode = pdf.alloc();
                    pdf.stream(tounicode, Dict::new(), &cmap, true);
                    dict.set("ToUnicode", Obj::Ref(tounicode));
                }
            }
            let widths = pdf.alloc();
            pdf.object(widths, &Obj::Array(font.widths.iter().map(|&w| Obj::Num(w)).collect()));
            dict.set("Widths", Obj::Ref(widths));
            dict.set("FirstChar", Obj::Num(f64::from(font.first_char)));
            dict.set("LastChar", Obj::Num(f64::from(font.last_char)));
            if let Some(vector) = encoding {
                // pdfencoding.c: Differences over WinAnsiEncoding when the
                // vector is similar, and a ToUnicode CMap of the used codes.
                let win = win_ansi();
                fn notdef(name: &Option<String>) -> Option<&str> {
                    name.as_deref().filter(|name| *name != ".notdef")
                }
                let similar = (0..256)
                    .filter(|&code| notdef(&vector[code]).is_none_or(|name| name == win[code]))
                    .count()
                    >= 64;
                let mut differences = Vec::new();
                let mut skipping = true;
                for code in 0..256 {
                    match notdef(&vector[code]) {
                        Some(name) if font.used[code] && !(similar && win[code] == name) => {
                            if skipping {
                                differences.push(Obj::Num(code as f64));
                            }
                            differences.push(Obj::Name(name.as_bytes().to_vec()));
                            skipping = false;
                        }
                        _ => skipping = true,
                    }
                }
                if !differences.is_empty() {
                    let mut resource = Dict::new();
                    if similar {
                        resource.set("BaseEncoding", Obj::name("WinAnsiEncoding"));
                    }
                    resource.set("Differences", Obj::Array(differences));
                    let encoding_ref = pdf.alloc();
                    pdf.object(encoding_ref, &Obj::Dict(resource));
                    dict.set("Encoding", Obj::Ref(encoding_ref));
                } else if similar {
                    dict.set("Encoding", Obj::name("WinAnsiEncoding"));
                }
                let names: Vec<Option<String>> = vector.iter().map(|name| notdef(name).map(str::to_owned)).collect();
                if let Some(cmap) = simple_tounicode(enc_name, &names, &font.used, agl) {
                    let tounicode = pdf.alloc();
                    pdf.stream(tounicode, Dict::new(), &cmap, true);
                    dict.set("ToUnicode", Obj::Ref(tounicode));
                }
            }
            dict.set("BaseFont", Obj::Name(fullname.clone().into_bytes()));
            let fontfile = pdf.alloc();
            let mut stream = Dict::new();
            stream.set("Subtype", Obj::name("Type1C"));
            pdf.stream(fontfile, stream, &font.font_file, true);
            let mut descriptor = Dict::new();
            descriptor.set("Type", Obj::name("FontDescriptor"));
            for (key, value) in &font.descriptor.0 {
                if key == b"CharSet" {
                    descriptor.set("FontFile3", Obj::Ref(fontfile));
                }
                descriptor.set_bytes(key, value.clone());
            }
            if descriptor.get("FontFile3").is_none() {
                descriptor.set("FontFile3", Obj::Ref(fontfile));
            }
            descriptor.set("FontName", Obj::Name(fullname.into_bytes()));
            let descriptor_ref = pdf.alloc();
            pdf.object(descriptor_ref, &Obj::Dict(descriptor));
            dict.set("FontDescriptor", Obj::Ref(descriptor_ref));
            pdf.object(reference, &Obj::Dict(dict));
            Some(reference)
        }
    }
}

/// pkfont.c: a Type 3 font of the bitmaps used, each a one-bit image mask
/// in pixels, 0 for ink.
fn write_bitmap_font(
    pdf: &mut dyn super::obj::Sink,
    bitmap: &crate::pdf::bitmap::BitmapFont,
    size: i32,
    fix_widths: &[i32; 256],
    used: &[bool; 256],
) -> Option<u32> {
    if size <= 0 {
        return None;
    }
    let first = used.iter().position(|&on| on)?;
    let last = used.iter().rposition(|&on| on)?;
    let pixel = bitmap.pixel(size);
    let width = |code: usize| super::sfnt::round_to(f64::from(fix_widths[code]) / 1_048_576.0 / pixel, 0.1);
    let mut bbox: Option<[i32; 4]> = None;
    let mut procs = Dict::new();
    for (code, glyph) in bitmap.used(used) {
        let mut content = Vec::new();
        super::obj::dtoa(width(usize::from(code)), 1, &mut content);
        match glyph {
            Some(glyph) => {
                let (w, h) = (glyph.width, glyph.height);
                let (x, y) = (glyph.left, glyph.top - h);
                let [x2, y2] = [x + w, y + h];
                bbox = Some(bbox.map_or([x, y, x2, y2], |[a, b, c, d]| [a.min(x), b.min(y), c.max(x2), d.max(y2)]));
                content.extend_from_slice(format!(" 0 {x} {y} {x2} {y2} d1\nq\n{w} 0 0 {h} {x} {y} cm\nBI\n/W {w}\n/H {h}\n/IM true\n/BPC 1\nID ").as_bytes());
                content.extend_from_slice(&bitmap.rows(&glyph, true));
                content.extend_from_slice(b"\nEI\nQ");
            }
            None => content.extend_from_slice(b" 0 0 0 0 0 d1\n"),
        }
        let stream = pdf.alloc();
        pdf.stream(stream, Dict::new(), &content, true);
        procs.set(&format!("x{code:02X}"), Obj::Ref(stream));
    }
    let mut differences = Vec::new();
    for code in first..=last {
        if used[code] {
            if code == first || !used[code - 1] {
                differences.push(Obj::Num(code as f64));
            }
            differences.push(Obj::Name(format!("x{code:02X}").into_bytes()));
        }
    }
    let char_procs = pdf.alloc();
    pdf.object(char_procs, &Obj::Dict(procs));
    let mut encoding = Dict::new();
    encoding.set("Type", Obj::name("Encoding"));
    encoding.set("Differences", Obj::Array(differences));
    let encoding_ref = pdf.alloc();
    pdf.object(encoding_ref, &Obj::Dict(encoding));
    let widths = pdf.alloc();
    pdf.object(widths, &Obj::Array((first..=last).map(|code| Obj::Num(if used[code] { width(code) } else { 0.0 })).collect()));
    let mut resources = Dict::new();
    resources.set("ProcSet", Obj::Array(vec![Obj::name("PDF"), Obj::name("ImageB")]));
    let mut dict = Dict::new();
    dict.set("Type", Obj::name("Font"));
    dict.set("Subtype", Obj::name("Type3"));
    dict.set("CharProcs", Obj::Ref(char_procs));
    dict.set("Resources", Obj::Dict(resources));
    dict.set("Encoding", Obj::Ref(encoding_ref));
    dict.set("FontBBox", Obj::Array(bbox.unwrap_or_default().iter().map(|&value| Obj::Num(f64::from(value))).collect()));
    dict.set("Widths", Obj::Ref(widths));
    dict.set("FontMatrix", Obj::Array([pixel, 0.0, 0.0, pixel, 0.0, 0.0].iter().map(|&value| Obj::Num(value)).collect()));
    dict.set("FirstChar", Obj::Num(first as f64));
    dict.set("LastChar", Obj::Num(last as f64));
    let reference = pdf.alloc();
    pdf.object(reference, &Obj::Dict(dict));
    Some(reference)
}

/// pdfencoding.c's WinAnsiEncoding.
fn win_ansi() -> &'static [&'static str; 256] {
    static TABLE: std::sync::OnceLock<[&'static str; 256]> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        let mut table = [".notdef"; 256];
        for (slot, name) in table[32..].iter_mut().zip("space exclam quotedbl numbersign dollar percent ampersand quotesingle parenleft parenright asterisk plus comma hyphen period slash zero one two three four five six seven eight nine colon semicolon less equal greater question at A B C D E F G H I J K L M N O P Q R S T U V W X Y Z bracketleft backslash bracketright asciicircum underscore grave a b c d e f g h i j k l m n o p q r s t u v w x y z braceleft bar braceright asciitilde bullet Euro bullet quotesinglbase florin quotedblbase ellipsis dagger daggerdbl circumflex perthousand Scaron guilsinglleft OE bullet Zcaron bullet bullet quoteleft quoteright quotedblleft quotedblright bullet endash emdash tilde trademark scaron guilsinglright oe bullet zcaron Ydieresis space exclamdown cent sterling currency yen brokenbar section dieresis copyright ordfeminine guillemotleft logicalnot hyphen registered macron degree plusminus twosuperior threesuperior acute mu paragraph periodcentered cedilla onesuperior ordmasculine guillemotright onequarter onehalf threequarters questiondown Agrave Aacute Acircumflex Atilde Adieresis Aring AE Ccedilla Egrave Eacute Ecircumflex Edieresis Igrave Iacute Icircumflex Idieresis Eth Ntilde Ograve Oacute Ocircumflex Otilde Odieresis multiply Oslash Ugrave Uacute Ucircumflex Udieresis Yacute Thorn germandbls agrave aacute acircumflex atilde adieresis aring ae ccedilla egrave eacute ecircumflex edieresis igrave iacute icircumflex idieresis eth ntilde ograve oacute ocircumflex otilde odieresis divide oslash ugrave uacute ucircumflex udieresis yacute thorn ydieresis".split(' ')) {
            *slot = name;
        }
        table
    })
}

fn move_type_first(dict: Dict) -> Dict {
    let mut out = Dict::new();
    if let Some(value) = dict.get("Type") {
        out.set("Type", value.clone());
    }
    for (key, value) in dict.0 {
        if key != b"Type" {
            out.set_bytes(&key, value);
        }
    }
    out
}

fn cid_system_info() -> Obj {
    let mut csi = Dict::new();
    csi.set("Registry", Obj::Str(b"Adobe".to_vec()));
    csi.set("Ordering", Obj::Str(b"Identity".to_vec()));
    csi.set("Supplement", Obj::Num(0.0));
    Obj::Dict(csi)
}

/// pdf_create_ToUnicode_CMap: none when any used glyph name fails.
pub(crate) fn simple_tounicode(fullname: &str, encoding: &[Option<String>], used: &[bool; 256], agl: &super::agl::GlyphList) -> Option<Vec<u8>> {
    let mut mappings = Vec::new();
    let mut total_fail = 0;
    for code in 0..256 {
        if !used[code] {
            continue;
        }
        if let Some(Some(name)) = encoding.get(code) {
            let (text, fail) = agl.utf16(name);
            if text.is_empty() && fail > 0 {
                total_fail += 1;
            } else {
                mappings.push((code as u32, text));
            }
        }
    }
    (total_fail == 0 && !mappings.is_empty()).then(|| super::tounicode::cmap_stream(&format!("{fullname}-UTF16"), 1, mappings))
}

/// pdfdoc.c's page tree, catalog and info, after the fonts.
/// The PDF of pages `range`, or the font that cannot be embedded and why:
/// a page must not show text in a font missing from its resources.
pub(crate) fn write_document(
    interp: &mut Interp,
    agl: &super::agl::GlyphList,
    range: std::ops::Range<usize>,
    clock: Option<&crate::clock::JobClock>,
    prelude: Option<&Prelude>,
    page_attrs: &[super::pageattr::PageAttr],
) -> Result<Vec<u8>, (String, &'static str)> {
    let mut pdf = match prelude {
        Some(prelude) => Writer::with_prefix(prelude.data.clone(), &prelude.offsets),
        None => Writer::new(),
    };
    let catalog = pdf.alloc();
    let info = pdf.alloc();
    let pages_ref = pdf.alloc();
    // Only the fonts the written pages show.
    let mut shown = vec![false; interp.fonts.len()];
    for page in &interp.pages[range.clone()] {
        for &font in &page.fonts {
            shown[font] = true;
        }
    }
    let forms = interp.written_forms.iter().filter_map(|object| interp.forms.get(object)).map(|form| &form.fonts);
    for &font in forms.chain(interp.special_forms.values().map(|form| &form.fonts)).flatten() {
        shown[font] = true;
    }
    let mut refs = vec![None; interp.fonts.len()];
    for (index, font) in interp.fonts.iter().enumerate() {
        if shown[index] {
            refs[index] = write_cached_font(&mut pdf, font, agl);
            if refs[index].is_none() {
                // A native font's identity is its file, then face, direction,
                // size and variations: the error names the file.
                let file = match font.kind {
                    FontKind::Cid { .. } => font.ident.rsplitn(6, '/').last().unwrap_or(&font.ident),
                    FontKind::Type1 { .. } | FontKind::Bitmap { .. } => &font.ident,
                };
                return Err((file.to_owned(), unembeddable(font)));
            }
        }
    }
    // Each form's n of /Fm⟨n⟩.
    let indices: HashMap<i32, i32> = interp.forms.iter().map(|(&object, form)| (object, form.index)).collect();
    // The specials' named objects, numbered now.
    let user: Vec<u32> = interp.specials.objects.iter().map(|_| pdf.alloc()).collect();
    for index in 0..user.len() {
        let mut value = resolve_user(&interp.specials.objects[index], &user);
        if let (Some(form), Obj::Dict(dict)) = (interp.special_forms.remove(&(index as u32)), &mut value) {
            let images = prelude.and_then(|prelude| prelude.special_images.get(&(index as u32))).map_or(&[][..], Vec::as_slice);
            let resources = resources_dict(interp, &form.shown, &form.fonts, images, &refs, &user, &indices);
            dict.set("Resources", Obj::Dict(resources));
            pdf.stream(user[index], std::mem::take(dict), &form.content, true);
            continue;
        }
        match &interp.specials.streams[index] {
            Some(data) => {
                let Obj::Dict(dict) = value else { continue };
                pdf.stream(user[index], dict, data, true);
            }
            None => pdf.object(user[index], &value),
        }
    }
    for written in prelude.map_or(&[][..], |prelude| &prelude.forms) {
        let Some(form) = interp.forms.remove(&written.object) else { continue };
        let resources = Obj::Dict(resources_dict(interp, &form.shown, &form.fonts, &written.images, &refs, &user, &indices));
        let mut dict = resolved(&form.dict, &user);
        match written.resources {
            Some(number) => {
                pdf.object(number, &resources);
                dict.set("Resources", Obj::Ref(number));
            }
            None => dict.set("Resources", resources),
        }
        pdf.stream(written.object as u32, dict, &form.content, true);
    }
    let mut kids = Vec::new();
    let paper = interp.first_paper.unwrap_or(interp.paper);
    let media = [0.0, 0.0, paper.width, paper.height];
    for (index, page) in std::mem::take(&mut interp.pages)[range].iter().enumerate() {
        let written = prelude.and_then(|prelude| prelude.pages.get(index));
        let content = pdf.alloc();
        pdf.stream(content, Dict::new(), &page.content, true);
        let images = written.map_or(&[][..], |written| &written.images);
        let resources = resources_dict(interp, &page.shown, &page.fonts, images, &refs, &user, &indices);
        let resources_ref = pdf.alloc();
        pdf.object(resources_ref, &Obj::Dict(resources));
        let mut dict = Dict::new();
        dict.set("Type", Obj::name("Page"));
        dict.set("Parent", Obj::Ref(pages_ref));
        let attr = page_attrs.get(index);
        if page.media_box != media && !attr.is_some_and(|attr| attr.media_box) {
            dict.set("MediaBox", media_box(&page.media_box));
        }
        dict.set("Resources", Obj::Ref(resources_ref));
        dict.set("Contents", Obj::Array(vec![Obj::Ref(content)]));
        if let Some(written) = written.filter(|written| !written.annots.is_empty()) {
            dict.set("Annots", Obj::Array(written.annots.iter().map(|&annot| Obj::Ref(annot)).collect()));
        }
        let page_ref = written.map_or_else(|| pdf.alloc(), |written| written.object);
        write_with(&mut pdf, page_ref, &Obj::Dict(dict), attr.map_or(&[], |attr| &attr.text));
        kids.push(Obj::Ref(page_ref));
    }
    let mut pages = Dict::new();
    pages.set("Type", Obj::name("Pages"));
    pages.set("Count", Obj::Num(kids.len() as f64));
    pages.set("Kids", Obj::Array(kids));
    pages.set("MediaBox", media_box(&media));
    write_with(&mut pdf, pages_ref, &Obj::Dict(pages), prelude.map_or(&[], |prelude| &prelude.pages_attr));
    let mut root = Dict::new();
    root.set("Type", Obj::name("Catalog"));
    root.set("Pages", Obj::Ref(pages_ref));
    write_with(&mut pdf, catalog, &Obj::Dict(root), prelude.map_or(&[], |prelude| &prelude.catalog));
    let mut info_dict = Dict::new();
    // \pdfinfo's entries replace xdvipdfmx's defaults it names (pdfTeX's
    // test: the key with its slash anywhere in the text).
    let given = |key: &[u8]| prelude.is_some_and(|prelude| prelude.info.windows(key.len()).any(|window| window == key));
    // xdvipdfmx's docinfo: /Creator from the XDV preamble's comment
    // (\year..\time, §617), and its own start as /CreationDate.
    if let Some(clock) = clock.filter(|_| !given(b"/Creator")) {
        info_dict.set("Creator", Obj::Str(clock.dvi_comment("XeTeX").into_bytes()));
    }
    if !given(b"/Producer") {
        let producer = prelude.and_then(|prelude| prelude.producer.clone());
        info_dict.set("Producer", Obj::Str(producer.unwrap_or_else(|| b"NovaTeX".to_vec())));
    }
    let omit_date = prelude.is_some_and(|prelude| prelude.info_omit_date);
    if let Some(clock) = clock.filter(|_| !given(b"/CreationDate") && !omit_date) {
        info_dict.set("CreationDate", Obj::Str(clock.xdvipdfmx_date().into_bytes()));
    }
    write_with(&mut pdf, info, &Obj::Dict(info_dict), prelude.map_or(&[], |prelude| &prelude.info));
    Ok(pdf.finish(catalog, Some(info), [0; 16]))
}

/// UTF-16 as a PDF text string: in PDFDocEncoding where that has every
/// character at its Unicode number and the string looks like no other
/// encoding's, else UTF-16BE.
fn text_string(text: &[u16]) -> Vec<u8> {
    let same = |&unit: &u16| matches!(unit, 1..=0x17 | 0x20..=0x7E | 0xA1..=0xAC | 0xAE..=0xFF);
    let marked = text.starts_with(&[0xFE, 0xFF]) || text.starts_with(&[0xFF, 0xFE]) || text.starts_with(&[0xEF, 0xBB, 0xBF]);
    if !marked && text.iter().all(same) {
        return text.iter().map(|&unit| unit as u8).collect();
    }
    [0xFEFF].iter().chain(text).flat_map(|unit| unit.to_be_bytes()).collect()
}

/// The /Resources of a page or form.
fn resources_dict(
    interp: &mut Interp,
    shown: &Shown,
    fonts: &[usize],
    images: &[(String, u32)],
    refs: &[Option<u32>],
    user: &[u32],
    indices: &HashMap<i32, i32>,
) -> Dict {
    // NTPF 1.7: what the specials put stays beside the fonts and images.
    let merges = interp.specials.job.is_some();
    let mut own = |key: &str| match shown.resources.get(key) {
        Some(value) if merges => resolved(&interp.specials.category(value), user),
        Some(Obj::Dict(dict)) if key == "XObject" => resolved(dict, user),
        _ => Dict::new(),
    };
    let mut font_dict = own("Font");
    let mut xobjects = own("XObject");
    let mut resources = resolved(&shown.resources, user);
    let written = fonts.iter().filter_map(|&font| Some((font, refs[font]?)));
    let mut any = false;
    for (font, reference) in written {
        font_dict.set(&interp.fonts[font].resource, Obj::Ref(reference));
        any = true;
    }
    if any {
        resources.set("Font", Obj::Dict(font_dict));
    }
    if !images.is_empty() || !shown.forms.is_empty() {
        for object in &shown.forms {
            if let Some(index) = indices.get(object) {
                xobjects.set(&format!("Fm{index}"), Obj::Ref(*object as u32));
            }
        }
        for (name, object) in images {
            xobjects.set(name, Obj::Ref(*object));
        }
        resources.set("XObject", Obj::Dict(xobjects));
    }
    resources.set(
        "ProcSet",
        Obj::Array(["PDF", "Text", "ImageC", "ImageB", "ImageI"].iter().map(|name| Obj::name(name)).collect()),
    );
    resources
}

fn resolved(dict: &Dict, user: &[u32]) -> Dict {
    Dict(dict.0.iter().map(|(key, value)| (key.clone(), resolve_user(value, user))).collect())
}

/// A dictionary with `extra`, raw entries, before its closing `>>`.
fn write_with(pdf: &mut Writer, label: u32, dict: &Obj, extra: &[u8]) {
    if extra.iter().all(u8::is_ascii_whitespace) {
        pdf.object(label, dict);
        return;
    }
    let mut text = Vec::new();
    let mut line = 0;
    super::obj::write_obj(&mut text, &mut line, dict);
    text.truncate(text.len() - 2);
    if !extra.first().is_some_and(u8::is_ascii_whitespace) {
        text.push(b' ');
    }
    text.extend_from_slice(extra);
    text.extend_from_slice(b" >>");
    pdf.object_bytes(label, &text);
}

fn media_box(rect: &[f64; 4]) -> Obj {
    Obj::Array(rect.iter().map(|&value| Obj::Num(super::sfnt::round_to(value, 0.01))).collect())
}

fn resolve_user(value: &Obj, user: &[u32]) -> Obj {
    match value {
        Obj::User(id) => user.get(*id as usize).map_or(Obj::Null, |&label| Obj::Ref(label)),
        Obj::Array(items) => Obj::Array(items.iter().map(|item| resolve_user(item, user)).collect()),
        Obj::Dict(dict) => Obj::Dict(Dict(dict.0.iter().map(|(k, v)| (k.clone(), resolve_user(v, user))).collect())),
        other => other.clone(),
    }
}
