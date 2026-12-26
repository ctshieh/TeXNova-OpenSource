// SPDX-License-Identifier: GPL-2.0-or-later
//
// Ported to Rust from parts of these files, and changed:
//   pdfTeX, pdftex.web, writepng.c:
//     Copyright 1996-2026 Han The Thanh, <thanh@pdftex.org>
//   pdfTeX, writeimg.c:
//     Copyright 1996-2021 Han The Thanh, <thanh@pdftex.org>
//   pdfTeX, writejpg.c:
//     Copyright 1996-2025 Han The Thanh, <thanh@pdftex.org>
//   pdfTeX, pdftoepdf.cc:
//     Copyright 1996-2024 Han The Thanh, <thanh@pdftex.org>
// Changed by TeXNova between 2026-12-16 and 2026-12-26.
//! Images for \pdfximage: reading (writeimg.c read_image, writepng.c
//! read_png_info, writejpg.c read_jpg_info, pdftoepdf.cc read_pdf_info)
//! and writing them as XObjects (write_png, write_jpg, write_epdf).

use std::collections::HashMap;
use std::sync::Arc;

use super::inflate;
use super::packed::Packer;
use super::reader::{self, Dict, Files, Obj, PdfFile};
use super::{Pdf, PdfError, PdfObject};

/// pdftex.web's pdf_box_spec_media … pdf_box_spec_art.
pub const BOX_MEDIA: u8 = 1;
pub const BOX_CROP: u8 = 2;
pub const BOX_BLEED: u8 = 3;
pub const BOX_TRIM: u8 = 4;
pub const BOX_ART: u8 = 5;

#[derive(Clone, Debug)]
pub(crate) struct Image {
    pub(crate) data: Arc<[u8]>,
    pub(crate) kind: ImageKind,
    /// Pixels for bitmaps; scaled points for a PDF page (bp2int).
    pub(crate) width: i32,
    pub(crate) height: i32,
    pub(crate) x_res: i32,
    pub(crate) y_res: i32,
    pub(crate) rotate: i32,
    pub(crate) pages: i32,
    pub(crate) colordepth: i32,
    /// The `colorspace` object number, 0 for none.
    pub(crate) colorspace: i32,
    /// NTPF 1.4: the alpha group's number (a PNG with an alpha channel),
    /// else 0.
    pub(crate) alpha_group: usize,
    /// NTPF 1.4: \pdfsuppressptexinfo & 14 when the image is written; none
    /// before 1.4 (no /PTEX keys).
    pub(crate) suppress: Option<u8>,
    /// NTPF 1.5: the resource name is /Fm⟨index⟩, not /Im⟨index⟩.
    pub(crate) form_name: bool,
    /// NTPF 1.5: a PDF page's form has a /Matrix also without /Rotate.
    pub(crate) always_matrix: bool,
    /// The file name OBJECT 3 gives, for errors.
    pub(crate) path: Vec<u8>,
}

impl PartialEq for Image {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.data, &other.data)
            && self.width == other.width
            && self.height == other.height
            && self.colorspace == other.colorspace
            && match (&self.kind, &other.kind) {
                (ImageKind::Pdf(a), ImageKind::Pdf(b)) => a.page == b.page && a.page_box == b.page_box,
                (a, b) => std::mem::discriminant(a) == std::mem::discriminant(b),
            }
    }
}

impl Eq for Image {}

#[derive(Clone, Debug)]
pub(crate) enum ImageKind {
    Png(PngInfo),
    Jpeg { bits: u8, components: u8 },
    Pdf(PdfImage),
}

pub(crate) type ReplacedFontRef = super::epdf_font::ReplacedFont;

#[derive(Clone, Debug)]
pub(crate) struct PdfImage {
    pub(crate) file: Arc<PdfFile>,
    /// 1-based selected page.
    pub(crate) page: usize,
    pub(crate) page_box: u8,
    pub(crate) orig_x: i32,
    pub(crate) orig_y: i32,
    /// The page's Type 1 fonts that pdfTeX replaces by map fonts.
    pub(crate) fonts: Vec<super::epdf_font::ReplacedFont>,
    /// NTPF 1.4: the file name OBJECT 3 gives, for /PTEX.FileName.
    pub(crate) name: Vec<u8>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct PngInfo {
    width: u32,
    height: u32,
    bit_depth: u8,
    pub(crate) color_type: u8,
    interlace: u8,
    palette: Vec<u8>,
    transparency: Option<Vec<u8>>,
    gamma: Option<u32>,
    /// cHRM, iCCP, sBIT, sRGB, bKGD, hIST or sPLT present (writepng.c's
    /// copy test).
    blocks_copy: bool,
    idat: Vec<(usize, usize)>,
    /// Where the IEND chunk is, if there is one.
    end: Option<usize>,
}

impl ImageKind {
    pub(crate) fn is_pdf(&self) -> bool {
        matches!(self, ImageKind::Pdf(_))
    }
}

/// bp2int (writeimg.c): epdf_* are C floats.
fn bp2int(value: f64) -> i32 {
    let single = value as f32;
    (f64::from(single) * (6_578_176.0 / 100.0)).round() as i32
}

/// readimage: the file's type by its header, else by its extension.
pub(crate) fn read_image(
    name: &[u8],
    data: Arc<[u8]>,
    page: i32,
    page_name: Option<&[u8]>,
    colorspace: i32,
    page_box: u8,
    font_lookup: &dyn Fn(&[u8]) -> Option<Arc<super::epdf_font::MapFont>>,
    files: &Files,
) -> Result<Image, String> {
    let lower = name.to_ascii_lowercase();
    let kind = if data.starts_with(&[0xFF, 0xD8, 0xFF]) {
        b'j'
    } else if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        b'p'
    } else if data.starts_with(b"%PDF-1.") || data.starts_with(b"%PDF-2.") {
        b'f'
    } else if lower.ends_with(b".png") {
        b'p'
    } else if lower.ends_with(b".jpg") || lower.ends_with(b".jpeg") {
        b'j'
    } else if lower.ends_with(b".pdf") {
        b'f'
    } else {
        return Err("unknown type of image".to_owned());
    };
    let image = match kind {
        b'p' => read_png(data, colorspace),
        b'j' => read_jpeg(data, colorspace),
        _ => read_pdf(data, page, page_name, colorspace, page_box, font_lookup, files),
    };
    image.map(|image| Image { path: name.to_vec(), ..image })
}

/// The text of an image's error: which file it is, and the object's number.
pub(crate) fn located(text: &str, path: &[u8], object: usize) -> String {
    let path: String = String::from_utf8_lossy(path).chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    format!("{text}: {path} (image object {object})")
}

/// The error of a replaced font's program, written after the pictures: it
/// names the first one that has the font.
pub(crate) fn font_error(text: &str, font: &Arc<MapFont>, objects: &[PdfObject]) -> PdfError {
    let picture = objects.iter().enumerate().find_map(|(at, object)| match object {
        PdfObject::Image { image, .. } => match &image.kind {
            ImageKind::Pdf(included) if included.fonts.iter().any(|other| Arc::ptr_eq(&other.font, font)) => Some((image, at + 1)),
            _ => None,
        },
        _ => None,
    });
    PdfError::Image(picture.map_or_else(|| text.to_owned(), |(image, number)| located(text, &image.path, number)))
}

/// `located` for an error in writing the image.
pub(crate) fn write_error(error: PdfError, image: &Image, object: usize) -> PdfError {
    match error {
        PdfError::Image(text) => PdfError::Image(located(&text, &image.path, object)),
        error => error,
    }
}

fn read_png(data: Arc<[u8]>, colorspace: i32) -> Result<Image, String> {
    let fail = || "libpng: internal error".to_owned();
    let mut info = PngInfo::default();
    let mut x_res = 0;
    let mut y_res = 0;
    let mut at = 8;
    while at + 8 <= data.len() {
        let length = u32::from_be_bytes(data[at..at + 4].try_into().unwrap()) as usize;
        let kind = &data[at + 4..at + 8];
        let body = data.get(at + 8..at + 8 + length).ok_or_else(fail)?;
        match kind {
            b"IHDR" if length >= 13 => {
                info.width = u32::from_be_bytes(body[0..4].try_into().unwrap());
                info.height = u32::from_be_bytes(body[4..8].try_into().unwrap());
                info.bit_depth = body[8];
                info.color_type = body[9];
                info.interlace = body[12];
            }
            b"PLTE" => info.palette = body.to_vec(),
            b"tRNS" => info.transparency = Some(body.to_vec()),
            b"gAMA" if length >= 4 => info.gamma = Some(u32::from_be_bytes(body[0..4].try_into().unwrap())),
            b"cHRM" | b"iCCP" | b"sBIT" | b"sRGB" | b"bKGD" | b"hIST" | b"sPLT" => info.blocks_copy = true,
            b"pHYs" if length >= 9 && body[8] == 1 => {
                // round(0.0254 * pixels per meter).
                let x = u32::from_be_bytes(body[0..4].try_into().unwrap());
                let y = u32::from_be_bytes(body[4..8].try_into().unwrap());
                x_res = (0.0254 * f64::from(x)).round() as i32;
                y_res = (0.0254 * f64::from(y)).round() as i32;
            }
            b"IDAT" => info.idat.push((at + 8, length)),
            b"IEND" => {
                info.end = Some(at);
                break;
            }
            _ => {}
        }
        at += 12 + length;
    }
    // png_check_IHDR, with libpng's limit of a million pixels a side.
    const MAX_SIDE: u32 = 1_000_000;
    let depths: &[u8] = match info.color_type {
        0 => &[1, 2, 4, 8, 16],
        3 => &[1, 2, 4, 8],
        2 | 4 | 6 => &[8, 16],
        _ => &[],
    };
    if !(1..=MAX_SIDE).contains(&info.width)
        || !(1..=MAX_SIDE).contains(&info.height)
        || !depths.contains(&info.bit_depth)
        || info.interlace > 1
        || (info.color_type == 3 && info.palette.len() < 3)
        // png_read_info stops at the first.
        || info.idat.is_empty()
    {
        return Err(fail());
    }
    Ok(Image {
        width: info.width as i32,
        height: info.height as i32,
        x_res,
        y_res,
        rotate: 0,
        pages: 1,
        colordepth: i32::from(info.bit_depth),
        colorspace,
        alpha_group: 0,
        suppress: None,
        form_name: false,
        always_matrix: false,
        path: Vec::new(),
        kind: ImageKind::Png(info),
        data,
    })
}

fn read_jpeg(data: Arc<[u8]>, colorspace: i32) -> Result<Image, String> {
    let two = |at: usize| -> Option<u16> { Some(u16::from_be_bytes([*data.get(at)?, *data.get(at + 1)?])) };
    if two(0) != Some(0xFFD8) {
        return Err("reading JPEG image failed (no JPEG header found)".to_owned());
    }
    let mut x_res: f64 = 0.0;
    let mut y_res: f64 = 0.0;
    if two(2) == Some(0xFFE0) && data.get(6..11) == Some(b"JFIF\0") {
        let units = data.get(13).copied().unwrap_or(0);
        x_res = f64::from(two(14).unwrap_or(0));
        y_res = f64::from(two(16).unwrap_or(0));
        // img_xres is an integer: *= 2.54 truncates.
        match units {
            1 => {}
            2 => {
                x_res = (x_res * 2.54).trunc();
                y_res = (y_res * 2.54).trunc();
            }
            _ => {
                x_res = 0.0;
                y_res = 0.0;
            }
        }
        if x_res == 0.0 && y_res != 0.0 {
            x_res = y_res;
        }
        if y_res == 0.0 && x_res != 0.0 {
            y_res = x_res;
        }
    } else if two(2) == Some(0xFFE1) {
        let length = usize::from(two(4).unwrap_or(0));
        if length > 7 && data.get(6..11) == Some(b"Exif\0") {
            if let Some((x, y)) = exif_resolution(&data[6..(4 + length).min(data.len())]) {
                x_res = f64::from(x);
                y_res = f64::from(y);
            }
        }
    }
    let mut at = 0;
    loop {
        if data.get(at) != Some(&0xFF) {
            return Err("reading JPEG image failed (no marker found)".to_owned());
        }
        let marker = *data.get(at + 1).ok_or("reading JPEG image failed (premature file end)")?;
        at += 2;
        match marker {
            0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => {
                return Err("unsupported type of compression".to_owned());
            }
            0xC0..=0xC3 => {
                let bits = *data.get(at + 2).ok_or("reading JPEG image failed (premature file end)")?;
                let height = two(at + 3).unwrap_or(0);
                let width = two(at + 5).unwrap_or(0);
                let components = data.get(at + 7).copied().unwrap_or(0);
                if !matches!(components, 1 | 3 | 4) {
                    return Err(format!("Unsupported color space {components}"));
                }
                return Ok(Image {
                    width: i32::from(width),
                    height: i32::from(height),
                    x_res: x_res as i32,
                    y_res: y_res as i32,
                    rotate: 0,
                    pages: 1,
                    colordepth: i32::from(bits),
                    colorspace,
                    alpha_group: 0,
                    suppress: None,
                    form_name: false,
                    always_matrix: false,
                    path: Vec::new(),
                    kind: ImageKind::Jpeg { bits, components },
                    data,
                });
            }
            0xD8 | 0xD9 | 0x01 | 0xD0..=0xD7 => {}
            _ => at += usize::from(two(at).ok_or("reading JPEG image failed (premature file end)")?),
        }
    }
}

/// writejpg.c read_APP1_Exif: XResolution and YResolution of IFD0, in
/// dots per inch when ResolutionUnit is 2 (or missing) and per cm when 3.
fn exif_resolution(app: &[u8]) -> Option<(i32, i32)> {
    let tiff = app.get(6..)?;
    let little = match tiff.get(0..2)? {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let u16_at = |at: usize| -> Option<u32> {
        let bytes = [*tiff.get(at)?, *tiff.get(at + 1)?];
        Some(u32::from(if little { u16::from_le_bytes(bytes) } else { u16::from_be_bytes(bytes) }))
    };
    let u32_at = |at: usize| -> Option<u32> {
        let bytes: [u8; 4] = tiff.get(at..at + 4)?.try_into().ok()?;
        Some(if little { u32::from_le_bytes(bytes) } else { u32::from_be_bytes(bytes) })
    };
    let ifd = u32_at(4)? as usize;
    let count = u16_at(ifd)? as usize;
    let (mut x, mut y, mut unit) = (0.0, 0.0, 2);
    for index in 0..count {
        let entry = ifd + 2 + index * 12;
        let tag = u16_at(entry)?;
        let rational = || -> Option<f64> {
            let offset = u32_at(entry + 8)? as usize;
            let denominator = u32_at(offset + 4)?;
            (denominator != 0).then(|| f64::from(u32_at(offset).unwrap_or(0)) / f64::from(denominator))
        };
        match tag {
            0x11A => x = rational().unwrap_or(0.0),
            0x11B => y = rational().unwrap_or(0.0),
            0x128 => unit = u16_at(entry + 8)?,
            _ => {}
        }
    }
    let factor = match unit {
        3 => 2.54,
        2 => 1.0,
        _ => 0.0,
    };
    Some(((x * factor) as i32, (y * factor) as i32))
}

fn read_pdf(
    data: Arc<[u8]>,
    page: i32,
    page_name: Option<&[u8]>,
    colorspace: i32,
    page_box: u8,
    font_lookup: &dyn Fn(&[u8]) -> Option<Arc<super::epdf_font::MapFont>>,
    files: &Files,
) -> Result<Image, String> {
    let file = files.read(&data).map_err(|error| format!("PDF inclusion: {}", error.0))?;
    let pages = file.pages().map_err(|error| format!("PDF inclusion: {}", file.within_limits().err().unwrap_or(error).0))?;
    let count = pages.len();
    let index = match page_name {
        Some(name) => {
            let reference = file
                .find_dest_page(name)
                .ok_or_else(|| match file.within_limits() {
                    Err(error) => format!("PDF inclusion: {}", error.0),
                    Ok(()) => format!("PDF inclusion: invalid destination <{}>", String::from_utf8_lossy(name)),
                })?;
            pages.iter().position(|page| page.reference == reference).ok_or_else(|| {
                format!("PDF inclusion: destination is not a page <{}>", String::from_utf8_lossy(name))
            })?
        }
        None => {
            if page <= 0 || page as usize > count {
                return Err(format!("PDF inclusion: required page does not exist <{count}>"));
            }
            page as usize - 1
        }
    };
    let selected = &pages[index];
    let rect = page_rect(selected, page_box);
    let (orig_x, width) = (rect[0], rect[2] - rect[0]);
    let (orig_y, height) = (rect[1], rect[3] - rect[1]);
    let mut rotate = selected.rotate % 360;
    if rotate < 0 {
        rotate += 360;
    }
    // copyFontResources: the font references of the page's /Font.
    let mut fonts: Vec<super::epdf_font::ReplacedFont> = Vec::new();
    if let Some(Ok(Obj::Dict(resources))) = selected.resources.as_ref().map(|resources| file.resolve(resources)) {
        if let Some(Ok(Obj::Dict(entries))) = resources.get(b"Font").map(|fonts| file.resolve(fonts)) {
            let mut seen = std::collections::HashSet::new();
            for (_, value) in &entries.0 {
                let &Obj::Ref(number, _) = value else { continue };
                if !seen.insert(number) {
                    continue;
                }
                if let Some(font) = super::epdf_font::replaced_font(&file, number, font_lookup) {
                    fonts.push(font);
                }
                // Not the other fonts of a file that is refused anyway.
                if file.within_limits().is_err() {
                    break;
                }
            }
        }
    }
    file.within_limits().map_err(|error| format!("PDF inclusion: {}", error.0))?;
    Ok(Image {
        width: bp2int(width),
        height: bp2int(height),
        x_res: 0,
        y_res: 0,
        rotate: rotate as i32,
        pages: count as i32,
        colordepth: 0,
        colorspace,
        alpha_group: 0,
        suppress: None,
        form_name: false,
        always_matrix: false,
        path: Vec::new(),
        kind: ImageKind::Pdf(PdfImage {
            file: Arc::new(file),
            page: index + 1,
            page_box,
            orig_x: bp2int(orig_x),
            orig_y: bp2int(orig_y),
            fonts,
            name: Vec::new(),
        }),
        data,
    })
}

fn page_rect(page: &reader::PdfPage, page_box: u8) -> [f64; 4] {
    match page_box {
        BOX_MEDIA => page.media_box,
        BOX_BLEED => page.bleed_box,
        BOX_TRIM => page.trim_box,
        BOX_ART => page.art_box,
        _ => page.crop_box,
    }
}

pub(crate) use super::epdf_font::{font_map, strip_subset_tag, MapFont};

/// Image parameters pdfTeX fixes when PDF output starts.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct ImageOptions {
    pub(crate) hicolor: bool,
    pub(crate) apply_gamma: bool,
    pub(crate) gamma: i32,
    pub(crate) image_gamma: i32,
    /// XeTeX mode: samples the writer decoded are Flate-compressed, as
    /// the XDV driver writes them.
    pub(crate) compress: bool,
}

/// Objects copied from included PDF files: each file's object numbers
/// map to the output's (pdftoepdf.cc's inObjList, kept per document).
#[derive(Default)]
pub(crate) struct Imports {
    documents: HashMap<usize, HashMap<u32, usize>>,
    pending: Vec<(Arc<PdfFile>, u32, usize)>,
    /// NTPF 1.4: included pages' groups to write, each under its number.
    groups: Vec<(Arc<PdfFile>, Obj, usize)>,
    /// Font dictionaries pdfTeX rewrites (objFont), by document and number.
    replaced: HashMap<(usize, u32), super::epdf_font::ReplacedFont>,
    pub(crate) fonts: super::epdf_font::EpdfFonts,
}

impl Imports {
    fn refer(&mut self, pdf: &mut Pdf, file: &Arc<PdfFile>, number: u32) -> usize {
        let key = Arc::as_ptr(file) as *const u8 as usize;
        let map = self.documents.entry(key).or_default();
        if let Some(&new) = map.get(&number) {
            // The job lists an object copied before under its number
            // again: that place in its list is taken.
            if pdf.preset.front() == Some(&new) {
                pdf.preset.pop_front();
            }
            return new;
        }
        // NTPF 1.3: a replaced font's dictionary takes the job's number.
        let new = match self.replaced.get(&(key, number)).and_then(|font| font.numbers) {
            Some(numbers) => numbers.dict,
            None => pdf.reserve(),
        };
        map.insert(number, new);
        self.pending.push((file.clone(), number, new));
        new
    }

    /// writeRefs: every object an included page referred to, and the
    /// ones those refer to.
    pub(crate) fn flush(&mut self, pdf: &mut Pdf) -> Result<(), PdfError> {
        for (file, group, new) in std::mem::take(&mut self.groups) {
            if pdf.is_written(new) {
                continue;
            }
            let group = file.resolve(&group).unwrap_or(Obj::Null);
            let mut refs = Vec::new();
            reader::write_object(&group, &mut Vec::new(), &mut |number, _| {
                refs.push(number);
                0
            });
            let numbers: HashMap<u32, usize> = refs.into_iter().map(|number| (number, self.refer(pdf, &file, number))).collect();
            let mut out = Vec::new();
            reader::write_object(&group, &mut out, &mut |number, _| numbers[&number]);
            pdf.object_bytes(new, &out)?;
        }
        while let Some((file, number, new)) = self.pending.pop() {
            let object = file.object(number).unwrap_or(Obj::Null);
            file.within_limits().map_err(|error| PdfError::Image(format!("PDF inclusion: {}", error.0)))?;
            let key = Arc::as_ptr(&file) as *const u8 as usize;
            if let (Some(font), Obj::Dict(dict)) = (self.replaced.get(&(key, number)).cloned(), &object) {
                let mut out = Vec::new();
                let mut fonts = std::mem::take(&mut self.fonts);
                fonts.font_dict(pdf, dict, &font, &mut out, &mut |value, out, pdf| {
                    let mut refs = Vec::new();
                    reader::write_object(value, &mut Vec::new(), &mut |number, _| {
                        refs.push(number);
                        0
                    });
                    let numbers: HashMap<u32, usize> =
                        refs.into_iter().map(|number| (number, self.refer(pdf, &file, number))).collect();
                    reader::write_object(value, out, &mut |number, _| numbers[&number]);
                })?;
                self.fonts = fonts;
                pdf.object_bytes(new, &out)?;
                continue;
            }
            let mut out = Vec::new();
            let mut refs = Vec::new();
            reader::write_object(&object, &mut out, &mut |number, _| {
                refs.push(number);
                0
            });
            // Allocate the referenced objects, then write with their numbers.
            let mut numbers = HashMap::new();
            for number in refs {
                let target = self.refer(pdf, &file, number);
                numbers.insert(number, target);
            }
            out.clear();
            reader::write_object(&object, &mut out, &mut |number, _| numbers[&number]);
            match &object {
                // The dictionary's /Length may be a reference or wrong:
                // write the real one.
                Obj::Stream(dict, raw) => pdf.object_bytes(new, &with_length(dict, &raw.data().map_err(|error| PdfError::Image(format!("PDF inclusion: {}", error.0)))?, &numbers))?,
                _ => pdf.object_bytes(new, &out)?,
            }
        }
        Ok(())
    }
}

/// A stream object's dictionary with its data's /Length, then the data.
fn with_length(dict: &Dict, data: &[u8], numbers: &HashMap<u32, usize>) -> Vec<u8> {
    let mut entries: Vec<(Arc<[u8]>, Obj)> =
        dict.0.iter().filter(|(key, _)| key.as_ref() != b"Length").cloned().collect();
    entries.push((b"Length".as_slice().into(), Obj::Int(data.len() as i64)));
    let mut out = Vec::new();
    reader::write_dict(&Dict(entries), &mut out, &mut |number, _| numbers[&number]);
    out.extend_from_slice(b"\nstream\n");
    out.extend_from_slice(data);
    out.extend_from_slice(b"\nendstream");
    out
}

/// pdf_write_image: the image's XObject at `number`, its attr first.
pub(crate) fn write_image(
    pdf: &mut Pdf,
    imports: &mut Imports,
    number: usize,
    image: &Image,
    attr: &[u8],
    options: ImageOptions,
) -> Result<(), PdfError> {
    let mut head = Vec::new();
    if !attr.is_empty() {
        head.extend_from_slice(attr);
        head.push(b'\n');
    }
    match &image.kind {
        ImageKind::Jpeg { bits, components } => {
            head.extend_from_slice(
                format!(
                    "/Type /XObject\n/Subtype /Image\n/Width {}\n/Height {}\n/BitsPerComponent {bits}\n/ColorSpace ",
                    image.width,
                    image.height,
                )
                .as_bytes(),
            );
            if image.colorspace != 0 {
                head.extend_from_slice(format!("{} 0 R\n", image.colorspace).as_bytes());
            } else {
                head.extend_from_slice(match components {
                    1 => b"/DeviceGray\n".as_slice(),
                    3 => b"/DeviceRGB\n",
                    _ => b"/DeviceCMYK\n/Decode [1 0 1 0 1 0 1 0]\n",
                });
            }
            head.extend_from_slice(b"/Filter /DCTDecode\n");
            pdf.raw_stream(number, &head, &image.data)
        }
        ImageKind::Png(info) => write_png(pdf, number, head, image, info, options),
        ImageKind::Pdf(included) => write_pdf_page(pdf, imports, number, head, image, included, attr),
    }
}

/// The level of a picture's samples at most: 9, pdfTeX's default, takes three
/// times as long as 6 for a screenshot and saves less than 1 %.
const MOST_LEVEL: u8 = 6;

fn write_png(
    pdf: &mut Pdf,
    number: usize,
    mut head: Vec<u8>,
    image: &Image,
    info: &PngInfo,
    mut options: ImageOptions,
) -> Result<(), PdfError> {
    // NTPF 1.8: 16 bits need PDF 1.5 and an alpha channel 1.4, as in pdfTeX.
    let version = pdf.format.map_or((1, 5), |format| format.version);
    options.hicolor &= version >= (1, 5);
    let with_alpha = version >= (1, 4);
    let bad = |_| Err(PdfError::Image("libpng: internal error".to_owned()));
    // NTPF 1.8, pdfTeX mode: the job's level. Its attr, all `head` has so
    // far, can name a filter.
    let level = pdf.format.map_or(0, |format| format.level);
    let level = if super::names_filter(&head) { 0 } else { level.min(MOST_LEVEL) };
    // A stream of decoded samples, compressed in XeTeX mode.
    let decoded = |pdf: &mut Pdf, number: usize, head: &[u8], body: &[u8]| {
        if options.compress {
            let mut head = head.to_vec();
            head.extend_from_slice(b"/Filter /FlateDecode\n");
            pdf.raw_stream(number, &head, &super::deflate::zlib(body))
        } else {
            pdf.raw_stream(number, head, body)
        }
    };
    head.extend_from_slice(b"/Type /XObject\n/Subtype /Image\n");
    // What the program reads of the file to its end: libpng the last IDAT
    // with its CRC, XeTeX's driver IEND with its own as well. Whether a CRC
    // is right is not looked at.
    let read = if options.compress { info.end.map(|at| at + 12) } else { info.idat.last().map(|&(at, length)| at + length + 4) };
    let whole = read.is_some_and(|end| end <= image.data.len());
    let has_trns = info.transparency.is_some();
    let mut copy = !has_trns;
    if info.bit_depth == 16 && !options.hicolor {
        copy = false;
    }
    if options.apply_gamma {
        copy = false;
    }
    let colorspace = |head: &mut Vec<u8>, name: &str| {
        if image.colorspace != 0 {
            head.extend_from_slice(format!("{} 0 R\n", image.colorspace).as_bytes());
        } else {
            head.extend_from_slice(name.as_bytes());
        }
    };
    if copy
        && info.interlace == 0
        && matches!(info.color_type, 0 | 2)
        && info.gamma.is_none_or(|gamma| gamma == 100_000)
        && !info.blocks_copy
    {
        // copy_png: the IDAT data with a PNG predictor. It reads chunks up to
        // the name of IEND.
        if options.compress && !whole {
            return Err(PdfError::Image("libpng: internal error".to_owned()));
        }
        if info.end.is_none() {
            return Err(PdfError::Image("writepng: reading chunk type failed".to_owned()));
        }
        head.extend_from_slice(
            format!(
                "/Width {}\n/Height {}\n/BitsPerComponent {}\n/ColorSpace ",
                info.width, info.height, info.bit_depth
            )
            .as_bytes(),
        );
        colorspace(&mut head, if info.color_type == 0 { "/DeviceGray\n" } else { "/DeviceRGB\n" });
        head.extend_from_slice(
            format!(
                "/Filter/FlateDecode\n/DecodeParms<</Colors {}/Columns {}/BitsPerComponent {}/Predictor 10>>\n",
                if info.color_type == 2 { 3 } else { 1 },
                info.width,
                info.bit_depth
            )
            .as_bytes(),
        );
        let mut idat = Vec::new();
        for &(start, length) in &info.idat {
            idat.extend_from_slice(&image.data[start..start + length]);
        }
        return pdf.raw_stream(number, &head, &idat);
    }
    // Decode with libpng's transformations: tRNS to alpha, 16 bits to 8
    // without \pdfimagehicolor, interlace handling. Gamma is applied only
    // with \pdfimageapplygamma.
    if !whole {
        return Err(PdfError::Image("libpng: internal error".to_owned()));
    }
    let mut idat = Vec::new();
    for &(start, length) in &info.idat {
        idat.extend_from_slice(&image.data[start..start + length]);
    }
    let (channels, depth) = (usize::from(info.channels()), usize::from(info.bit_depth));
    let (width, height) = (info.width as usize, info.height as usize);
    // What the rows become: the samples written, their depth and kind.
    let (color_type, channels_out, mut depth_out) = match (&info.transparency, info.color_type) {
        // png_set_tRNS_to_alpha: expands palette to RGBA and adds alpha.
        (Some(_), 3) => (6, 4, 8),
        (Some(_), 0) => (4, 2, depth.max(8)),
        (Some(_), 2) => (6, 4, depth),
        (_, kind) => (kind, channels, depth),
    };
    if depth_out == 16 && !options.hicolor {
        depth_out = 8;
    }
    // Refused before it is unpacked: more than an included stream may
    // give, or more than its data can give, however well it is packed.
    let unpacked = info.unpacked();
    let written = (width * channels_out * depth_out).div_ceil(8) as u64 * height as u64;
    if unpacked > idat.len() as u64 * inflate::RATIO as u64 {
        return Err(PdfError::Image(format!("libpng: Not enough image data for {width} by {height} pixels")));
    }
    if unpacked.max(written) > inflate::size_limit(idat.len()) as u64 {
        return Err(PdfError::Image(format!("PNG image of {width} by {height} pixels unpacks to too much data")));
    }
    let color_channels = channels_out - usize::from(matches!(color_type, 4 | 6));
    let color_type = if with_alpha { color_type } else { color_type & !4 };
    // The SMask is 8-bit when the image is 16-bit.
    let alpha_depth = depth_out.min(8);
    let mut palette = 0;
    let mut smask = 0;
    head.extend_from_slice(format!("/Width {width}\n/Height {height}\n/BitsPerComponent {depth_out}\n/ColorSpace ").as_bytes());
    match color_type {
        3 => {
            palette = pdf.reserve();
            if image.colorspace != 0 {
                head.extend_from_slice(format!("{} 0 R\n", image.colorspace).as_bytes());
            } else {
                head.extend_from_slice(
                    format!("[/Indexed /DeviceRGB {} {palette} 0 R]\n", info.palette.len() / 3 - 1).as_bytes(),
                );
            }
        }
        0 | 2 => colorspace(&mut head, if color_type == 0 { "/DeviceGray\n" } else { "/DeviceRGB\n" }),
        _ => {
            colorspace(&mut head, if color_type == 4 { "/DeviceGray\n" } else { "/DeviceRGB\n" });
            smask = pdf.reserve();
            head.extend_from_slice(format!("/SMask {smask} 0 R\n").as_bytes());
        }
    }
    let alpha_size = if with_alpha && color_channels < channels_out { (width * alpha_depth).div_ceil(8) * height } else { 0 };
    let size = (width * color_channels * depth_out).div_ceil(8) * height;
    // An interlaced picture is put together at the file's depth.
    let whole = if info.interlace != 0 { info.row_bytes(width) * height } else { 0 };
    let unpacked = (size + alpha_size).max(whole);
    let first = level > 0 && pdf.unpack_picture(super::packed::picture_key(&image.data, options.hicolor, with_alpha), unpacked)?;
    let key: Vec<u16> = match &info.transparency {
        Some(trns) if info.color_type != 3 => trns.chunks(2).map(|pair| u16::from_be_bytes([pair[0], *pair.get(1).unwrap_or(&0)])).collect(),
        _ => Vec::new(),
    };
    // Gives the rows of the samples and of the alpha channel to `color` and
    // `alpha`.
    let decode = |mut color: Rows<'_>, mut alpha: Rows<'_>| {
        let (mut samples, mut colors, mut alphas) = (Vec::new(), Vec::new(), Vec::new());
        let mut write_row = |row: &[u8]| {
            // One u16 for each channel of each pixel, at the file's depth.
            samples.clear();
            read_samples(row, width * channels, depth, &mut samples);
            if let Some(trns) = &info.transparency {
                samples = match info.color_type {
                    3 => {
                        let mut expanded = Vec::with_capacity(width * 4);
                        for &index in &samples {
                            let index = usize::from(index);
                            for channel in 0..3 {
                                expanded.push(u16::from(info.palette.get(index * 3 + channel).copied().unwrap_or(0)));
                            }
                            expanded.push(u16::from(trns.get(index).copied().unwrap_or(255)));
                        }
                        expanded
                    }
                    0 | 2 => {
                        let mut expanded = Vec::with_capacity(width * (channels + 1));
                        let opaque = if depth == 16 { 65_535 } else { (1 << depth) - 1 };
                        for pixel in samples.chunks(channels) {
                            let transparent = pixel.iter().zip(&key).all(|(a, b)| a == b) && key.len() >= channels;
                            if depth < 8 {
                                // Expanded to 8 bits.
                                for &value in pixel {
                                    expanded.push(value * 255 / opaque);
                                }
                                expanded.push(if transparent { 0 } else { 255 });
                            } else {
                                expanded.extend_from_slice(pixel);
                                expanded.push(if transparent { 0 } else { opaque });
                            }
                        }
                        expanded
                    }
                    _ => std::mem::take(&mut samples),
                };
            }
            if depth == 16 && depth_out == 8 {
                for value in &mut samples {
                    *value >>= 8;
                }
            }
            if color_channels == channels_out {
                color.row(&samples, depth_out);
                return;
            }
            colors.clear();
            alphas.clear();
            for pixel in samples.chunks(channels_out) {
                colors.extend_from_slice(&pixel[..color_channels]);
                alphas.push(if depth_out == 16 { pixel[color_channels] >> 8 } else { pixel[color_channels] });
            }
            color.row(&colors, depth_out);
            alpha.row(&alphas, alpha_depth);
        };
        png_rows(&idat, info, &mut write_row).or_else(bad)
    };
    // The rows are compressed one by one, and kept for the next renders.
    let [packed_color, packed_alpha] = if level > 0 {
        let kept = pdf.packed.as_ref().and_then(|packed| packed.lock().ok()?.picture(&image.data, options.hicolor, with_alpha));
        match kept {
            Some(parts) => parts,
            None => {
                // One that was not kept is unpacked again.
                if !first {
                    pdf.unpack(unpacked)?;
                }
                let left = pdf.left();
                let packer = |size: usize| Packer::new(level, size.saturating_sub(super::FLATE.len() + 1).min(left));
                let (mut color, mut alpha) = (packer(size), packer(alpha_size));
                decode(Rows::Packed(&mut color, Vec::new()), Rows::Packed(&mut alpha, Vec::new()))?;
                let parts = [color.finish(), alpha.finish()];
                // Too long for this PDF, not just no shorter.
                for (part, size) in parts.iter().zip([size, alpha_size]) {
                    pdf.room(part.as_ref().map_or(size, |part| part.len()))?;
                }
                if let Some(mut packed) = pdf.packed.as_ref().and_then(|packed| packed.lock().ok()) {
                    packed.keep_picture(&image.data, options.hicolor, with_alpha, parts.clone());
                }
                parts
            }
        }
    } else {
        [None, None]
    };
    pdf.room(packed_color.as_ref().map_or(size, |part| part.len()) + packed_alpha.as_ref().map_or(alpha_size, |part| part.len()))?;
    // What is not compressed goes into the PDF row by row; only what XeTeX
    // mode compresses, and the alpha channel, waits in memory of its own.
    let mut samples_apart = Vec::new();
    let mut alpha = Vec::new();
    if packed_alpha.is_none() {
        alpha.reserve_exact(alpha_size);
    }
    match &packed_color {
        Some(packed) => {
            head.extend_from_slice(b"/Filter /FlateDecode\n");
            pdf.raw_stream(number, &head, packed)?;
            if packed_alpha.is_none() && alpha_size > 0 {
                decode(Rows::None, Rows::Plain(&mut alpha))?;
            }
        }
        None => {
            let color = if options.compress {
                samples_apart.reserve_exact(size);
                &mut samples_apart
            } else {
                pdf.open_stream(number, &head, size)?
            };
            decode(Rows::Plain(color), if packed_alpha.is_none() && alpha_size > 0 { Rows::Plain(&mut alpha) } else { Rows::None })?;
        }
    }
    drop(idat);
    if options.compress {
        decoded(pdf, number, &head, &samples_apart)?;
        drop(samples_apart);
    } else if packed_color.is_none() {
        pdf.close_stream();
    }
    if palette != 0 {
        if level > 0 {
            pdf.own_raw_stream(palette, Vec::new(), b"", &info.palette)?;
        } else {
            decoded(pdf, palette, b"", &info.palette)?;
        }
    }
    if smask != 0 {
        let mut mask_head = format!(
            "/Type /XObject\n/Subtype /Image\n/Width {width}\n/Height {height}\n/BitsPerComponent {alpha_depth}\n/ColorSpace /DeviceGray\n"
        );
        if let Some(packed) = &packed_alpha {
            mask_head.push_str("/Filter /FlateDecode\n");
            pdf.raw_stream(smask, mask_head.as_bytes(), packed)?;
        } else {
            decoded(pdf, smask, mask_head.as_bytes(), &alpha)?;
        }
        if image.alpha_group != 0 {
            pdf.write_alpha_group()?;
        }
    }
    Ok(())
}

/// Where the rows of a picture's samples go.
enum Rows<'a> {
    None,
    Plain(&'a mut Vec<u8>),
    /// With a row's bytes.
    Packed(&'a mut Packer, Vec<u8>),
}

impl Rows<'_> {
    fn row(&mut self, samples: &[u16], depth: usize) {
        match self {
            Rows::None => {}
            Rows::Plain(out) => pack(samples, depth, out),
            Rows::Packed(packer, row) => {
                row.clear();
                pack(samples, depth, row);
                packer.write(row);
            }
        }
    }
}

/// `count` samples of a row of `depth` bits each.
fn read_samples(row: &[u8], count: usize, depth: usize, samples: &mut Vec<u16>) {
    match depth {
        16 => samples.extend(row.chunks_exact(2).take(count).map(|pair| u16::from_be_bytes([pair[0], pair[1]]))),
        8 => samples.extend(row.iter().take(count).map(|&value| u16::from(value))),
        _ => samples.extend((0..count).map(|index| {
            let bit = index * depth;
            u16::from((row[bit / 8] >> (8 - depth - bit % 8)) & ((1 << depth) - 1) as u8)
        })),
    }
}

/// Adam7's passes: first column and row, steps between them.
const ADAM7: [(usize, usize, usize, usize); 7] = [(0, 0, 8, 8), (4, 0, 8, 8), (0, 4, 4, 8), (2, 0, 4, 4), (0, 2, 2, 4), (1, 0, 2, 2), (0, 1, 1, 2)];

impl PngInfo {
    fn channels(&self) -> u8 {
        match self.color_type {
            2 => 3,
            4 => 2,
            6 => 4,
            _ => 1,
        }
    }

    /// The passes of the image with pixels in them: where they start,
    /// their steps, columns and rows.
    fn passes(&self) -> impl Iterator<Item = Pass> {
        let (width, height) = (self.width as usize, self.height as usize);
        let passes = if self.interlace != 0 { &ADAM7[..] } else { &[(0, 0, 1, 1)] };
        passes.iter().filter(move |pass| pass.0 < width && pass.1 < height).map(move |&(x0, y0, dx, dy)| {
            ([x0, y0, dx, dy], (width - x0).div_ceil(dx), (height - y0).div_ceil(dy))
        })
    }

    /// The bytes of a row of `columns` pixels, without its filter type.
    fn row_bytes(&self, columns: usize) -> usize {
        (columns * usize::from(self.channels()) * usize::from(self.bit_depth)).div_ceil(8)
    }

    /// The bytes its data unpacks to.
    fn unpacked(&self) -> u64 {
        self.passes().map(|(_, columns, rows)| (self.row_bytes(columns) as u64 + 1) * rows as u64).sum()
    }
}

/// Gives `write` the image's rows without filters and interlacing, at the
/// file's depth; zeros for what the data lacks.
fn png_rows(idat: &[u8], info: &PngInfo, write: &mut dyn FnMut(&[u8])) -> Result<(), inflate::InflateError> {
    let depth = usize::from(info.bit_depth);
    let pixel_bytes = (usize::from(info.channels()) * depth).div_ceil(8);
    let row_bytes = info.row_bytes(info.width as usize);
    let height = info.height as usize;
    if info.interlace == 0 {
        let mut written = 0;
        unfilter_passes(idat, info, &mut |_, _, line| {
            write(line);
            written += 1;
        })?;
        let zeros = vec![0; row_bytes];
        for _ in written..height {
            write(&zeros);
        }
        return Ok(());
    }
    let mut out = vec![0u8; row_bytes * height];
    unfilter_passes(idat, info, &mut |([x0, y0, dx, dy], columns, _), row, line| {
        let target = &mut out[(y0 + row * dy) * row_bytes..][..row_bytes];
        for column in 0..columns {
            let x = x0 + column * dx;
            if depth >= 8 {
                target[x * pixel_bytes..][..pixel_bytes].copy_from_slice(&line[column * pixel_bytes..][..pixel_bytes]);
            } else {
                let (from, to) = (column * depth, x * depth);
                let value = line[from / 8] >> (8 - depth - from % 8) & ((1 << depth) - 1) as u8;
                target[to / 8] |= value << (8 - depth - to % 8);
            }
        }
    })?;
    out.chunks_exact(row_bytes).for_each(write);
    Ok(())
}

/// A pass: where it starts, its steps, columns and rows.
type Pass = ([usize; 4], usize, usize);

/// Unpacks the data and gives `write` each pass's rows, without filters; a
/// last row that ends early goes on with zeros.
fn unfilter_passes(idat: &[u8], info: &PngInfo, write: &mut dyn FnMut(Pass, usize, &[u8])) -> Result<(), inflate::InflateError> {
    let pixel_bytes = (usize::from(info.channels()) * usize::from(info.bit_depth)).div_ceil(8);
    let mut passes = info.passes();
    let mut pass = passes.next();
    // The filter type and the row; the row above.
    let mut line: Vec<u8> = Vec::new();
    let mut above: Vec<u8> = Vec::new();
    let mut row = 0;
    let mut take = |mut part: &[u8]| {
        while let Some(now) = pass.filter(|_| !part.is_empty()) {
            let length = info.row_bytes(now.1) + 1;
            if row == 0 && line.is_empty() {
                above.clear();
                above.resize(length, 0);
            }
            let (own, rest) = part.split_at(part.len().min(length - line.len()));
            line.extend_from_slice(own);
            part = rest;
            if line.len() == length {
                reader::png_unfilter_row(line[0], &mut line[1..], &above[1..], pixel_bytes);
                write(now, row, &line[1..]);
                std::mem::swap(&mut line, &mut above);
                line.clear();
                row += 1;
                if row == now.2 {
                    row = 0;
                    pass = passes.next();
                }
            }
        }
        line.len()
    };
    inflate::inflate_prefix(idat, info.unpacked() as usize, &mut |part| {
        take(part);
    })?;
    while take(&[]) > 0 {
        take(&[0]);
    }
    Ok(())
}

/// A row's samples at `depth` bits, to a whole byte.
fn pack(samples: &[u16], depth: usize, out: &mut Vec<u8>) {
    match depth {
        16 => out.extend(samples.iter().flat_map(|value| value.to_be_bytes())),
        8 => out.extend(samples.iter().map(|&value| value as u8)),
        _ => {
            for part in samples.chunks(8 / depth) {
                out.push(part.iter().enumerate().fold(0, |byte, (index, &value)| byte | (value as u8) << (8 - depth - index * depth)));
            }
        }
    }
}

/// write_epdf: the page as a Form XObject with its resources and
/// contents copied.
/// A PDF literal string: `\`, `(` and `)` escaped, bytes outside
/// printable ASCII as three octal digits.
fn literal(text: &[u8]) -> Vec<u8> {
    let mut out = vec![b'('];
    for &byte in text {
        match byte {
            b'\\' | b'(' | b')' => out.extend_from_slice(&[b'\\', byte]),
            0x20..=0x7e => out.push(byte),
            _ => out.extend_from_slice(format!("\\{byte:03o}").as_bytes()),
        }
    }
    out.push(b')');
    out
}

/// NTPF 1.4: whether an included PDF page has a /Group.
pub(crate) fn has_page_group(image: &Image) -> bool {
    let ImageKind::Pdf(included) = &image.kind else { return false };
    included.file.pages().ok().and_then(|pages| pages.get(included.page.wrapping_sub(1)).map(|page| page.dict.get(b"Group").is_some())).unwrap_or(false)
}

/// NTPF 1.4: a copy of an included page's /Group at `number`, for a page
/// group whose number the image's own writing did not take.
pub(crate) fn write_page_group(pdf: &mut Pdf, imports: &mut Imports, number: usize, image: &Image) -> Result<(), PdfError> {
    let fail = |error: reader::ReadError| PdfError::Image(format!("PDF inclusion: {}", error.0));
    let ImageKind::Pdf(included) = &image.kind else { return Err(PdfError::Image("page group of an image that is not a PDF".into())) };
    let file = &included.file;
    let pages = file.pages().map_err(fail)?;
    let group = pages
        .get(included.page.wrapping_sub(1))
        .and_then(|page| page.dict.get(b"Group"))
        .ok_or_else(|| PdfError::Image("page group of a page without /Group".into()))?;
    let group = file.resolve(group).map_err(fail)?;
    let mut refs = Vec::new();
    reader::write_object(&group, &mut Vec::new(), &mut |number, _| {
        refs.push(number);
        0
    });
    let numbers: HashMap<u32, usize> = refs.into_iter().map(|old| (old, imports.refer(pdf, file, old))).collect();
    let mut out = Vec::new();
    reader::write_object(&group, &mut out, &mut |old, _| numbers[&old]);
    pdf.object_bytes(number, &out)?;
    imports.flush(pdf)
}

fn write_pdf_page(
    pdf: &mut Pdf,
    imports: &mut Imports,
    number: usize,
    mut head: Vec<u8>,
    image: &Image,
    included: &PdfImage,
    attr: &[u8],
) -> Result<(), PdfError> {
    let file = &included.file;
    let key = Arc::as_ptr(file) as *const u8 as usize;
    for font in &included.fonts {
        imports.replaced.entry((key, font.object)).or_insert_with(|| font.clone());
    }
    let fail = |error: reader::ReadError| PdfError::Image(format!("PDF inclusion: {}", error.0));
    let pages = file.pages().map_err(fail)?;
    let page = &pages[included.page - 1];
    head.extend_from_slice(b"/Type /XObject\n/Subtype /Form\n/FormType 1\n");
    // NTPF 1.4: pdfTeX's own keys, as \pdfsuppressptexinfo left them when
    // the image was written; the file's /Info is the first object copied.
    if let Some(suppress) = image.suppress {
        if suppress & 2 == 0 {
            head.extend_from_slice(b"/PTEX.FileName ");
            head.extend_from_slice(&literal(&included.name));
            head.push(b'\n');
        }
        if suppress & 4 == 0 {
            head.extend_from_slice(format!("/PTEX.PageNumber {}\n", included.page).as_bytes());
        }
        if let Some(info) = file.info_ref().filter(|_| suppress & 8 == 0) {
            let number = imports.refer(pdf, file, info);
            head.extend_from_slice(format!("/PTEX.InfoDict {number} 0 R\n").as_bytes());
        }
    }
    let rect = page_rect(page, included.page_box);
    let real = |value: f64| -> String {
        // A number of hundreds of digits in the file.
        if !value.is_finite() {
            return "0".to_owned();
        }
        let text = format!("{value:.8}");
        let text = text.trim_end_matches('0').trim_end_matches('.');
        if text == "-0" { "0".to_owned() } else { text.to_owned() }
    };
    let rotate = page.rotate;
    if (rotate != 0 && rotate % 90 == 0) || image.always_matrix {
        let scale = match ((rotate % 360) + 360) % 360 {
            // NTPF 1.5: the XDV driver's matrix without a rotation.
            0 => Some([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]),
            90 => Some([0.0, -1.0, 1.0, 0.0, rect[0] - rect[1], rect[1] + rect[2]]),
            180 => Some([-1.0, 0.0, 0.0, -1.0, rect[0] + rect[2], rect[1] + rect[3]]),
            270 => Some([0.0, 1.0, -1.0, 0.0, rect[0] + rect[3], rect[1] - rect[0]]),
            _ => None,
        };
        if let Some(scale) = scale {
            head.extend_from_slice(
                format!("/Matrix [{}]\n", scale.iter().map(|value| real(*value)).collect::<Vec<_>>().join(" ")).as_bytes(),
            );
        }
    }
    head.extend_from_slice(
        format!("/BBox [{} {} {} {}]\n", real(rect[0]), real(rect[1]), real(rect[2]), real(rect[3])).as_bytes(),
    );
    let mut refer_numbers: HashMap<u32, usize> = HashMap::new();
    let mut write = |object: &Obj, out: &mut Vec<u8>, pdf: &mut Pdf, imports: &mut Imports| {
        let mut refs = Vec::new();
        reader::write_object(object, &mut Vec::new(), &mut |number, _| {
            refs.push(number);
            0
        });
        for number in refs {
            let new = imports.refer(pdf, file, number);
            refer_numbers.insert(number, new);
        }
        reader::write_object(object, out, &mut |number, _| {
            refer_numbers.get(&number).copied().unwrap_or(0)
        });
    };
    if let Some(group) = page.dict.get(b"Group") {
        head.extend_from_slice(b"/Group ");
        if image.suppress.is_some() {
            // NTPF 1.4: the group is an object of its own, direct or not,
            // under the number the job gives it (not shared with other
            // images of the file); written once.
            let number = pdf.preset.pop_front().unwrap_or_else(|| pdf.reserve());
            head.extend_from_slice(format!("{number} 0 R").as_bytes());
            if !pdf.is_written(number) && imports.groups.iter().all(|(_, _, pending)| *pending != number) {
                imports.groups.push((file.clone(), group.clone(), number));
            }
        } else {
            write(group, &mut head, pdf, imports);
        }
        head.push(b'\n');
    }
    if let Some(resources) = &page.resources {
        head.extend_from_slice(b"/Resources ");
        write(resources, &mut head, pdf, imports);
        head.push(b'\n');
    }
    let contents = page.dict.get(b"Contents").map(|contents| file.resolve(contents)).transpose().map_err(fail)?;
    match contents {
        Some(Obj::Stream(dict, raw)) => {
            // Variant B: the stream copied without recompressing.
            for key in [b"Filter".as_slice(), b"DecodeParms"] {
                if let Some(value) = dict.get(key) {
                    let value = file.resolve(value).map_err(fail)?;
                    head.push(b'/');
                    head.extend_from_slice(key);
                    head.push(b' ');
                    write(&value, &mut head, pdf, imports);
                    head.push(b'\n');
                }
            }
            pdf.raw_stream(number, &head, &raw.data().map_err(fail)?)?;
        }
        Some(Obj::Array(items)) => {
            let mut body = Vec::new();
            let most = inflate::limit(image.data.len());
            let mut stored = 0usize;
            // What is not compressed is written as long as it is.
            let compress = pdf.format.is_some_and(|format| format.level > 0) && !super::names_filter(attr);
            let room = if compress { pdf.left_unpacked() } else { pdf.left() };
            for (index, item) in items.iter().enumerate() {
                if let Ok(Obj::Stream(dict, raw)) = file.resolve(item) {
                    stored = stored.saturating_add(raw.len());
                    let left = room.saturating_sub(body.len());
                    let data = reader::decode_up_to(&dict, &raw, Some(file), left).map_err(|error| match error {
                        reader::TOO_LONG if left < inflate::limit(raw.len()) => PdfError::SizeLimit,
                        error => fail(error),
                    })?;
                    if body.is_empty() {
                        body = data;
                    } else {
                        body.extend_from_slice(&data);
                    }
                }
                if index + 1 < items.len() {
                    body.push(b'\n');
                }
                // An array can name a stream again and again, also one that
                // is long in the file only.
                if body.len().max(stored) > most {
                    return Err(PdfError::Image("PDF inclusion: the page's contents unpack to too much data".to_owned()));
                }
            }
            if compress {
                pdf.unpack(body.len())?;
            }
            // Joined here, so the backend's own, as pdfTeX takes it.
            pdf.own_raw_stream(number, head, attr, &body)?;
        }
        _ => pdf.raw_stream(number, &head, b"")?,
    }
    imports.flush(pdf)
}
