// SPDX-License-Identifier: GPL-2.0-or-later
//! The backend's side of NTPF: keeps the job the engine describes, page by
//! page and object by object, and writes PDF when asked.

use std::collections::{BTreeMap, HashMap};
use std::io::{self, Read, Write};
use std::sync::{Arc, Mutex};

use crate::pdf::reader::Files;
use crate::clock::JobClock;
use crate::expand::pdf::{ColorStackInit, Outline, PdfObject};
use crate::expand::PdfSettings;
use crate::font::{Dimensions, Font};
use crate::layout::{
    Annotation, AnnotationKind, BoxSpan, DestId, DestKind, Destination, Glyph, Mark, NativeGlyph, NativeWord, Page, PdfAction, PdfPage,
    PdfWhatsit, SourceTag,
};
use crate::native_font::{NativeFont, SharedProgram};
use crate::pdf::{self, Document, GlyphUnicode, Paper, PdfError, Type1Font};
use crate::undrawn::{self, FontRef};
use crate::wire::{self, Malformed, Reader, Writer};

/// Error codes of an ERROR reply.
pub mod code {
    pub const INVALID_PAPER_SIZE: u8 = 1;
    pub const MISSING_FONT: u8 = 2;
    pub const INVALID_FONT_SIZE: u8 = 3;
    pub const MISSING_CHARACTER: u8 = 4;
    pub const DUPLICATE_FONT: u8 = 5;
    pub const SIZE_LIMIT: u8 = 6;
    pub const DVI_PAGE: u8 = 7;
    pub const SET_MATRIX_FORMAT: u8 = 8;
    pub const IMAGE: u8 = 9;
    pub const VIRTUAL_FONT: u8 = 10;
    pub const NATIVE_FONT: u8 = 11;
    pub const NATIVE_FONT_FILE: u8 = 12;
    pub const FONT_RESOURCE: u8 = 13;
    pub const PROTOCOL: u8 = 14;
    pub const INTERNAL: u8 = 15;
    /// NTPF 1.3.
    pub const GLYPH_NAMES: u8 = 16;
}

/// RENDER modes.
pub const MODE_DOCUMENT: u8 = 0;
pub const MODE_FIXED_PAPER: u8 = 1;

/// SETTINGS engines.
const ENGINE_PDFTEX: u8 = 0;
const ENGINE_XETEX: u8 = 1;

/// A failed render: an error code and its fields.
#[derive(Debug)]
pub struct Failure {
    pub code: u8,
    pub fields: Vec<String>,
}

impl Failure {
    fn protocol(message: impl Into<String>) -> Self {
        Self { code: code::PROTOCOL, fields: vec![message.into()] }
    }

    fn encode(&self) -> Vec<u8> {
        let mut w = Writer::default();
        w.u8(self.code).u32(self.fields.len() as u32);
        for field in &self.fields {
            w.bytes(field.as_bytes());
        }
        w.out
    }
}

/// The PDF files of a job by their bytes: one for all images of the same.
#[derive(Default)]
struct SameFiles {
    by_place: HashMap<usize, Arc<pdf::reader::PdfFile>>,
    /// The first of each length: only when another has it are bytes hashed.
    by_length: HashMap<usize, (Arc<[u8]>, Arc<pdf::reader::PdfFile>)>,
    by_bytes: HashMap<Arc<[u8]>, Arc<pdf::reader::PdfFile>>,
}

impl SameFiles {
    /// The file to copy from for an image of `data`; the caller keeps `data`.
    fn of(&mut self, data: &Arc<[u8]>, own: &Arc<pdf::reader::PdfFile>) -> Arc<pdf::reader::PdfFile> {
        let place = data.as_ptr() as usize;
        if let Some(file) = self.by_place.get(&place) {
            return file.clone();
        }
        let file = match self.by_length.get(&data.len()) {
            None => {
                self.by_length.insert(data.len(), (data.clone(), own.clone()));
                own.clone()
            }
            Some((first, file)) => {
                self.by_bytes.entry(first.clone()).or_insert_with(|| file.clone());
                self.by_bytes.entry(data.clone()).or_insert_with(|| own.clone()).clone()
            }
        };
        self.by_place.insert(place, file.clone());
        file
    }
}

impl From<Malformed> for Failure {
    fn from(error: Malformed) -> Self {
        Self::protocol(error.0)
    }
}

impl From<PdfError> for Failure {
    fn from(error: PdfError) -> Self {
        let (code, fields) = match error {
            PdfError::InvalidPaperSize => (code::INVALID_PAPER_SIZE, vec![]),
            PdfError::MissingFont => (code::MISSING_FONT, vec![]),
            PdfError::GlyphNamesUnknown(font) => (code::GLYPH_NAMES, vec![font]),
            PdfError::InvalidFontSize => (code::INVALID_FONT_SIZE, vec![]),
            PdfError::MissingCharacter { font, code } => (code::MISSING_CHARACTER, vec![font, code.to_string()]),
            PdfError::DuplicateFont => (code::DUPLICATE_FONT, vec![]),
            PdfError::SizeLimit => (code::SIZE_LIMIT, vec![]),
            PdfError::DviPage => (code::DVI_PAGE, vec![]),
            PdfError::SetMatrixFormat => (code::SET_MATRIX_FORMAT, vec![]),
            PdfError::Image(message) => (code::IMAGE, vec![message]),
            PdfError::VirtualFont(error) => (code::VIRTUAL_FONT, vec![error.to_string()]),
            PdfError::NativeFont => (code::NATIVE_FONT, vec![]),
            PdfError::NativeFontFile { font, reason } => (code::NATIVE_FONT_FILE, vec![font, reason.to_owned()]),
            PdfError::Protocol(message) => (code::PROTOCOL, vec![message]),
        };
        Self { code, fields }
    }
}

/// The largest OBJECT number, and the bound on PAGE indexes: the tables
/// (and the PDF's xref) grow to the number given, so a wild one is
/// refused before it does. 2^20 is far above any real document's count.
const MAX_NUMBER: usize = 1 << 20;

/// The job as the engine described it, kept between renders: messages are
/// decoded when a render needs them.
#[derive(Default)]
struct Job {
    settings: Option<Vec<u8>>,
    fonts: BTreeMap<u32, Vec<u8>>,
    /// NTPF 1.3: expanded fonts by id: base, amount.
    expands: BTreeMap<u32, (u32, i32)>,
    type1: Vec<Vec<u8>>,
    /// NTPF 1.3: fonts named without a program.
    named: Vec<Vec<u8>>,
    /// NTPF 1.6: fonts drawn from bitmaps.
    bitmaps: Vec<Vec<u8>>,
    /// NTPF 1.3: each font file's descriptor and name object numbers.
    font_files: HashMap<Vec<u8>, (usize, usize)>,
    vfs: Vec<Vec<u8>>,
    natives: BTreeMap<u64, Vec<u8>>,
    font_attrs: Vec<(u32, Vec<u8>)>,
    objects: Vec<Option<Vec<u8>>>,
    pages: Vec<Option<Vec<u8>>>,
}

/// One backend process's state.
#[derive(Default)]
pub struct Server {
    blobs: HashMap<u32, Arc<[u8]>>,
    /// What `font_blob` made of a blob, for all the fonts that name it.
    font_blobs: std::cell::RefCell<HashMap<(u32, FontBlob), Arc<[u8]>>>,
    job: Job,
    /// The blob ids of the glyph lists last installed.
    glyph_lists: Option<Vec<u32>>,
    /// The minor version HELLO agreed on: the engine's, at most ours.
    minor: u16,
    /// Type 1 programs parsed by earlier jobs, by their blobs' bytes.
    programs: Programs,
    /// NTPF 1.8: streams compressed for earlier renders.
    packed: Arc<Mutex<pdf::packed::PackedStreams>>,
    /// The most bytes of a PDF, as the caller set it.
    max_pdf: Option<u64>,
}

/// Parsed Type 1 programs (pdf::Type1Program) kept from job to job, by
/// the address of the program's blob and of its encoding's: a live preview
/// sends the same fonts on every keystroke, and parsing them took most of
/// a CJK page's render. The blobs are held, so their addresses name them.
type Programs = HashMap<(usize, usize), (Arc<[u8]>, Option<Arc<[u8]>>, Arc<pdf::Type1Program>)>;

/// What a font's blob is.
#[derive(Clone, Copy, Eq, Hash, PartialEq)]
enum FontBlob {
    Program,
    Encoding,
}

/// What a message asks the caller to do next.
pub enum Step {
    Continue,
    Reply(u8, Vec<u8>),
    Quit,
}

impl Server {
    pub fn new() -> Self {
        Self { minor: 1, ..Self::default() }
    }

    /// A server whose PDFs have at most `max_pdf` bytes, written to a file
    /// or not; a larger one is ERROR 6 before memory is taken for it.
    pub fn with_max_pdf(max_pdf: Option<u64>) -> Self {
        Self { max_pdf, ..Self::new() }
    }

    /// A message or field of minor version `minor` or later.
    fn since(&self, minor: u16, what: &str) -> Result<(), Failure> {
        if self.minor < minor {
            return Err(Failure::protocol(format!("{what} needs NTPF 1.{minor} (HELLO agreed on 1.{})", self.minor)));
        }
        Ok(())
    }

    fn blob(&self, id: u32) -> Result<Arc<[u8]>, Failure> {
        self.blobs.get(&id).cloned().ok_or_else(|| Failure::protocol(format!("unknown blob {id}")))
    }

    /// A font program as one regular .pfb, or an encoding file as UTF-8:
    /// made once for a blob, however many fonts name it.
    fn font_blob(&self, id: u32, kind: FontBlob) -> Result<Arc<[u8]>, Failure> {
        if let Some(made) = self.font_blobs.borrow().get(&(id, kind)) {
            return Ok(made.clone());
        }
        let blob = self.blob(id)?;
        let made = match kind {
            FontBlob::Program => pdf::regular_program(blob),
            FontBlob::Encoding => encoding_text(blob),
        };
        self.font_blobs.borrow_mut().insert((id, kind), made.clone());
        Ok(made)
    }

    /// The blob is another now, or none.
    fn forget_font_blob(&mut self, id: u32) {
        for kind in [FontBlob::Program, FontBlob::Encoding] {
            self.font_blobs.get_mut().remove(&(id, kind));
        }
    }

    /// Handles one message.
    pub fn handle(&mut self, kind: u8, payload: Vec<u8>) -> Step {
        match self.dispatch(kind, payload) {
            Ok(step) => step,
            Err(failure) => Step::Reply(wire::ERROR, failure.encode()),
        }
    }

    fn dispatch(&mut self, kind: u8, payload: Vec<u8>) -> Result<Step, Failure> {
        let mut r = Reader::new(&payload);
        match kind {
            wire::HELLO => {
                if &r.array::<4>()? != wire::MAGIC {
                    return Err(Failure::protocol("not an NTPF stream"));
                }
                let major = r.u16()?;
                let minor = r.u16()?;
                if major != wire::MAJOR {
                    return Err(Failure::protocol(format!("NTPF {major} is not supported (backend speaks {})", wire::MAJOR)));
                }
                self.minor = minor.min(wire::MINOR);
                let mut w = Writer::default();
                w.out.extend_from_slice(wire::MAGIC);
                w.u16(wire::MAJOR).u16(wire::MINOR).bytes(env!("CARGO_PKG_VERSION").as_bytes());
                return Ok(Step::Reply(wire::HELLO_REPLY, w.out));
            }
            wire::BLOB => {
                let id = r.u32()?;
                let data = r.bytes()?;
                self.blobs.insert(id, Arc::from(data));
                self.forget_font_blob(id);
            }
            wire::FORGET => {
                for _ in 0..r.count()? {
                    let id = r.u32()?;
                    self.blobs.remove(&id);
                    self.forget_font_blob(id);
                }
            }
            wire::JOB => {
                self.job = Job::default();
                if let Ok(mut packed) = self.packed.lock() {
                    packed.forget_pictures();
                }
                // Programs whose blobs the caller forgot or replaced.
                self.programs.retain(|_, (program, text, _)| {
                    Arc::strong_count(program) > 1 && text.as_ref().map_or(true, |text| Arc::strong_count(text) > 1)
                });
            }
            wire::SETTINGS => self.job.settings = Some(payload),
            wire::FONT => {
                let id = r.u32()?;
                self.job.expands.remove(&id);
                self.job.fonts.insert(id, payload);
            }
            wire::FONT_EXPAND => {
                self.since(3, "FONT_EXPAND")?;
                let id = r.u32()?;
                let base = r.u32()?;
                let amount = r.i32()?;
                if amount == 0 || !(-1000 < amount && amount <= 1000) {
                    return Err(Failure::protocol(format!("FONT_EXPAND {id}: amount {amount}")));
                }
                self.job.fonts.remove(&id);
                self.job.expands.insert(id, (base, amount));
            }
            wire::TYPE1 => self.job.type1.push(payload),
            wire::FONT_FILE_OBJECTS => {
                self.since(3, "FONT_FILE_OBJECTS")?;
                let file = r.bytes()?.to_vec();
                let descriptor = r.u32()? as usize;
                let name = r.u32()? as usize;
                if descriptor == 0 || name == 0 || descriptor == name {
                    return Err(Failure::protocol(format!("FONT_FILE_OBJECTS {descriptor} {name}")));
                }
                self.job.font_files.insert(file, (descriptor, name));
            }
            wire::TYPE1_NAMED => {
                self.since(3, "TYPE1_NAMED")?;
                self.job.named.push(payload);
            }
            wire::BITMAP_FONT => {
                self.since(6, "BITMAP_FONT")?;
                self.job.bitmaps.push(payload);
            }
            wire::VF => self.job.vfs.push(payload),
            wire::NATIVE => {
                let key = r.u64()?;
                self.job.natives.insert(key, payload);
            }
            wire::FONT_ATTR => {
                let font = r.u32()?;
                let text = r.bytes()?.to_vec();
                self.job.font_attrs.push((font, text));
            }
            wire::OBJECT => {
                let number = r.u32()? as usize;
                if number == 0 {
                    return Err(Failure::protocol("object 0"));
                }
                if number > MAX_NUMBER {
                    return Err(Failure::protocol(format!("object {number} is above {MAX_NUMBER}")));
                }
                if self.job.objects.len() < number {
                    self.job.objects.resize(number, None);
                }
                self.job.objects[number - 1] = Some(payload);
            }
            wire::TRUNCATE => {
                let count = r.u32()? as usize;
                self.job.objects.truncate(count);
            }
            wire::PAGE => {
                let index = r.u32()? as usize;
                if index >= MAX_NUMBER {
                    return Err(Failure::protocol(format!("page {index} is not below {MAX_NUMBER}")));
                }
                if self.job.pages.len() <= index {
                    self.job.pages.resize(index + 1, None);
                }
                self.job.pages[index] = Some(payload);
            }
            wire::DROP => {
                let count = r.u32()? as usize;
                self.job.pages.truncate(count);
            }
            wire::RENDER => {
                if let Ok(mut packed) = self.packed.lock() {
                    packed.forget_pictures();
                }
                let mode = r.u8()?;
                let start = r.u32()? as usize;
                let end = r.u32()? as usize;
                let sink = r.opt(|r| r.str().map(str::to_owned))?;
                // NTPF 1.2: a preview's fonts carry the range's glyphs only.
                let range_glyphs = if r.is_empty() { false } else { r.bool()? };
                // DONE holds a flag, a length and the PDF, and in 1.7 the
                // characters not drawn.
                let more = if self.minor >= 7 { undrawn::MOST_BYTES } else { 0 };
                let most = [self.max_pdf, sink.is_none().then_some(u64::from(u32::MAX) - 5 - more)].into_iter().flatten().min();
                // The caller's ceiling holds for what is parsed of included
                // files too.
                let files = Files::new(self.max_pdf.map_or(usize::MAX, |most| usize::try_from(most).unwrap_or(usize::MAX).max(MIN_PARSED)));
                let rendered = self.render(mode, start..end, range_glyphs, most, &files);
                if files.budget.is_passed() {
                    return Err(PdfError::SizeLimit.into());
                }
                let mut pdf = rendered?;
                // XeTeX mode's cross-reference stream has 32-bit offsets.
                let xetex = self.job.settings.as_ref().is_some_and(|settings| settings.first() == Some(&ENGINE_XETEX));
                let most = if xetex { most.unwrap_or(u64::MAX).min(u64::from(u32::MAX)) } else { most.unwrap_or(u64::MAX) };
                if pdf.len() as u64 > most {
                    return Err(PdfError::SizeLimit.into());
                }
                let mut w = Writer::default();
                match sink {
                    None => {
                        // In the PDF's own memory.
                        w.u8(0).u32(pdf.len() as u32);
                        pdf.splice(0..0, w.out.drain(..));
                        w.out = pdf;
                    }
                    Some(path) => {
                        std::fs::write(&path, &pdf).map_err(|error| Failure::protocol(format!("{path}: {error}")))?;
                        w.u8(1).u64(pdf.len() as u64);
                    }
                }
                if self.minor >= 7 {
                    write_undrawn(&mut w);
                }
                return Ok(Step::Reply(wire::DONE, w.out));
            }
            wire::QUIT => return Ok(Step::Quit),
            _ => return Err(Failure::protocol(format!("unknown message kind {kind:#04x}"))),
        }
        Ok(Step::Continue)
    }

    fn render(&mut self, mode: u8, range: std::ops::Range<usize>, range_glyphs: bool, most: Option<u64>, files: &Files) -> Result<Vec<u8>, Failure> {
        let settings = self.job.settings.as_deref().ok_or_else(|| Failure::protocol("RENDER before SETTINGS"))?;
        let settings = decode_settings(settings, self)?;
        if self.glyph_lists.as_ref() != Some(&settings.glyph_lists) {
            let texts: Vec<Arc<[u8]>> = settings.glyph_lists.iter().map(|id| self.blob(*id)).collect::<Result<_, _>>()?;
            let texts: Vec<&str> = texts.iter().map(|text| std::str::from_utf8(text).unwrap_or("")).collect();
            pdf::set_glyph_lists(&texts);
            self.glyph_lists = Some(settings.glyph_lists.clone());
        }
        let tables = Tables::decode(self)?;
        undrawn::start(tables.addresses());
        if settings.xetex && !(tables.expands.is_empty() && tables.named.is_empty()) {
            return Err(Failure::protocol("FONT_EXPAND and TYPE1_NAMED are for pdfTeX-mode jobs"));
        }
        let (mut pages, page_numbers): (Vec<_>, Vec<_>) = (0..self.job.pages.len())
            .map(|index| {
                let payload = self.job.pages[index].as_deref().ok_or_else(|| Failure::protocol(format!("page {index} was never sent")))?;
                decode_page(payload, &tables, self.minor)
            })
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .unzip();
        if settings.numbering.is_some() {
            if let Some(index) = page_numbers.iter().position(Option::is_none) {
                return Err(Failure::protocol(format!("page {index} lacks the numbers SETTINGS asked for")));
            }
            if page_numbers.first().is_some_and(|own| own.is_some_and(|own| own.node.is_none())) {
                return Err(Failure::protocol("page 0 starts no /Pages node"));
            }
        }
        // NTPF 1.4's page groups, alpha group, banner and /PTEX keys are
        // pdfTeX's document writing: mode 0 in pdfTeX mode only.
        let ptex = self.minor >= 4 && mode == MODE_DOCUMENT && !settings.xetex;
        let mut numbering = settings.numbering.as_ref().map(|(last, id, banner, producer)| pdf::Numbering {
            last: *last,
            id: id.clone(),
            banner: banner.clone().filter(|_| ptex),
            producer: producer.clone().filter(|_| ptex),
            pages: page_numbers
                .into_iter()
                .map(|own| own.map(|own| pdf::PageNumbers { group: own.group.filter(|_| ptex), ..own }))
                .collect(),
            ..pdf::Numbering::default()
        });
        let count = match &numbering {
            Some(numbering) => numbering.last.max(self.job.objects.len()),
            None => self.job.objects.len(),
        };
        let mut same_files = SameFiles::default();
        let mut objects = Vec::with_capacity(count);
        let mut form_marks = Vec::new();
        for index in 0..count {
            let number = index as i32 + 1;
            let object = match (self.job.objects.get(index).and_then(Option::as_deref), &mut numbering) {
                (Some(payload), numbering) => {
                    let (object, numbers, marks) = decode_object(payload, self, files)?;
                    if let Some((immediate, marks)) = marks {
                        form_marks.push((number, immediate, marks));
                    }
                    if numbering.is_none() && replaced_numbers(&object) {
                        return Err(Failure::protocol(format!("object {number} numbers its fonts in a job that numbers nothing")));
                    }
                    if let Some(numbering) = numbering {
                        if let PdfObject::Image { image, .. } = &object {
                            if image.alpha_group != 0 && ptex {
                                if numbering.alpha_group.is_some_and(|group| group != image.alpha_group) {
                                    return Err(Failure::protocol(format!("object {number}: a second alpha group")));
                                }
                                numbering.alpha_group = Some(image.alpha_group);
                            }
                        }
                        match object {
                            PdfObject::Image { .. } if !numbers.is_empty() => {
                                numbering.image_objects.insert(number, numbers);
                            }
                            PdfObject::Form { .. } if !numbers.is_empty() => {
                                numbering.form_resources.insert(number, numbers[0]);
                            }
                            _ => {}
                        }
                    }
                    object
                }
                // A number the job assigned but sent nothing for: free.
                (None, Some(_)) => PdfObject::Raw { data: None, stream: false, attr: Vec::new() },
                (None, None) => return Err(Failure::protocol(format!("object {number} was never sent"))),
            };
            // NTPF 1.4: the images of one PDF file (same name, same bytes)
            // share what is copied from it.
            let object = match object {
                // XeTeX mode and mode 1 ignore the 1.4 fields.
                PdfObject::Image { mut image, attr, index, size } if image.suppress.is_some() && !ptex => {
                    let image_mut = Arc::make_mut(&mut image);
                    image_mut.suppress = None;
                    image_mut.alpha_group = 0;
                    // As the XDV driver does; a font the job replaces would
                    // be replaced on every page or on none.
                    if let (true, pdf::image::ImageKind::Pdf(included)) = (settings.xetex, &mut image_mut.kind) {
                        if included.fonts.is_empty() {
                            included.file = same_files.of(&image_mut.data, &included.file);
                        }
                    }
                    PdfObject::Image { image, attr, index, size }
                }
                PdfObject::Image { mut image, attr, index, size } if image.suppress.is_some() => {
                    let earlier = objects.iter().find_map(|earlier| match earlier {
                        PdfObject::Image { image: other, .. } => match (&other.kind, &image.kind) {
                            (pdf::image::ImageKind::Pdf(a), pdf::image::ImageKind::Pdf(b))
                                if Arc::ptr_eq(&other.data, &image.data) && a.name == b.name =>
                            {
                                Some(a.file.clone())
                            }
                            _ => None,
                        },
                        _ => None,
                    });
                    if let Some(file) = earlier {
                        if let pdf::image::ImageKind::Pdf(included) = &mut Arc::make_mut(&mut image).kind {
                            included.file = file;
                        }
                    }
                    PdfObject::Image { image, attr, index, size }
                }
                object => object,
            };
            objects.push(object);
        }
        // NTPF 1.4: a page group from an image names an included PDF page
        // with a /Group.
        if let Some(numbering) = &numbering {
            for (index, own) in numbering.pages.iter().enumerate() {
                if let Some((_, source)) = own.and_then(|own| own.group).filter(|(_, source)| *source != 0) {
                    let ok = matches!(objects.get(source as usize - 1), Some(PdfObject::Image { image, .. }) if pdf::image::has_page_group(image));
                    if !ok {
                        return Err(Failure::protocol(format!("page {index}: group image {source} is not a PDF page with /Group")));
                    }
                }
            }
        }
        // NTPF 1.3: forms carry their own marks; a form an earlier form
        // or a page refers to takes them from its OBJECT 4.
        let mut resolved = OwnMarks::new();
        let mut immediate = Vec::new();
        // NTPF 1.7: XeTeX mode's forms go with the job, each once.
        let xetex_forms = mode == MODE_DOCUMENT && settings.xetex && self.minor >= 7;
        let mut own_forms = Vec::new();
        for (number, now, payload) in form_marks {
            let marks = decode_marks(&mut Reader::new(payload), &tables)?;
            if xetex_forms {
                own_forms.push(Mark::Form { h: 0, v: 0, object: number, marks: Arc::new(marks) });
                if now {
                    immediate.push(number);
                }
                continue;
            }
            let depth = form_depth(&marks, &resolved)?;
            resolved.insert(number, (Arc::new(with_form_marks(&marks, &resolved)), depth));
            if now {
                immediate.push(number);
            }
        }
        if !resolved.is_empty() {
            for page in &mut pages {
                form_depth(&page.marks, &resolved)?;
                page.marks = Arc::new(with_form_marks(&page.marks, &resolved));
            }
        }
        // Immediate forms no page shows: written after the pages, held by
        // a page that is not written.
        let form_page = xetex_forms || (mode == MODE_DOCUMENT && !settings.xetex && !immediate.is_empty());
        if xetex_forms {
            check_nesting(&own_forms)?;
            check_names(&objects)?;
            if let Some(numbering) = &numbering {
                // What the job numbers without an OBJECT of its own. (An alpha
                // group is of pdfTeX mode only.)
                let mut own: std::collections::HashSet<usize> = numbering.image_objects.values().flatten().copied().collect();
                own.extend(self.job.font_files.values().flat_map(|&(descriptor, name)| [descriptor, name]));
                own.extend(objects.iter().flat_map(|object| included_fonts(object)).filter_map(|font| font.numbers).flat_map(|font| [font.dict, font.encoding, font.descriptor, font.name]));
                for (form, &number) in &numbering.form_resources {
                    let free = number <= objects.len() && self.job.objects.get(number - 1).is_none_or(Option::is_none);
                    if !free || !own.insert(number) {
                        return Err(Failure::protocol(format!("form {form}: resources number {number} is not its own")));
                    }
                }
            }
            pages.push(Page { width: 0, height: 0, marks: Arc::new(own_forms), pdf: None, boxes: Arc::new(Vec::new()) });
        } else if form_page {
            let marks = immediate.iter().map(|&object| Mark::Form { h: 0, v: 0, object, marks: resolved[&object].0.clone() }).collect();
            pages.push(Page { width: 0, height: 0, marks: Arc::new(marks), pdf: None, boxes: Arc::new(Vec::new()) });
        }
        let type1 = tables.type1(&mut self.programs, self.minor, settings.xetex)?;
        let unicode_storage;
        match mode {
            MODE_FIXED_PAPER => {
                let unicode = match &settings.unicode {
                    UnicodeTable::None => GlyphUnicode::default(),
                    UnicodeTable::Tex(id) => {
                        unicode_storage = self.blob(*id)?;
                        let text = std::str::from_utf8(&unicode_storage).map_err(|_| Failure::protocol("glyph-to-Unicode text is not UTF-8"))?;
                        GlyphUnicode::from_tex(text).map_err(|error| Failure { code: code::FONT_RESOURCE, fields: vec![format!("{error:?}")] })?
                    }
                    UnicodeTable::Pairs(pairs) => GlyphUnicode::from_pairs(pairs.iter().map(|(a, b)| (a.as_str(), b.as_str()))),
                };
                let base_lists = tables.base_lists();
                // Before NTPF 1.6 this mode knew no virtual fonts.
                let vfs = if self.minor >= 6 { tables.virtual_resources(&base_lists) } else { Vec::new() };
                let pages = crate::vf::expand_pages(&pages, &vfs).map_err(PdfError::VirtualFont)?;
                Ok(pdf::write_named(&pages, &type1, &unicode, settings.paper, tables.font_names(), settings.format)?)
            }
            MODE_DOCUMENT => {
                let font_attrs = self
                    .job
                    .font_attrs
                    .iter()
                    .filter_map(|(font, text)| Some((pdf::font_address(tables.fonts.get(font)?), text.clone())))
                    .collect();
                let document = Document {
                    settings: Arc::new(PdfSettings {
                        glyph_unicode: settings.glyph_unicode,
                        stacks: settings.color_stacks,
                        objects,
                        first_outline: settings.first_outline,
                        catalog: settings.catalog,
                        open_action: settings.open_action,
                        info: settings.info,
                        names: settings.names,
                        trailer: settings.trailer,
                        clock: settings.clock,
                    }),
                    gen_to_unicode: settings.gen_to_unicode,
                    ptex_cmap: ptex,
                    no_natives: tables.natives.is_empty(),
                    pages_attr: settings.pages_attr,
                    image_options: settings.image_options,
                    font_attrs,
                    xetex: settings.xetex,
                    xetex_producer: settings.producer.filter(|_| settings.xetex),
                    xetex_page_attr: settings.xetex && self.minor >= 6,
                    xetex_version: settings.xetex && self.minor >= 8,
                    info_omit_date: settings.info_omit_date,
                    names: tables.font_names(),
                    form_page,
                    xetex_forms,
                    immediate_forms: if xetex_forms { immediate } else { Vec::new() },
                    most,
                    format: settings.format,
                    packed: settings.format.map(|format| {
                        if self.packed.is_poisoned() {
                            self.packed = Arc::default();
                        }
                        if let Ok(mut packed) = self.packed.lock() {
                            packed.start(format.level);
                        }
                        self.packed.clone()
                    }),
                    shared_descriptors: tables
                        .type1
                        .iter()
                        .filter_map(|record| {
                            let (descriptor, _) = self.job.font_files.get(record.file.as_deref()?)?;
                            Some((pdf::font_address(&tables.fonts[&record.font]), *descriptor))
                        })
                        .collect(),
                    numbering: numbering.map(|mut numbering| {
                        for (id, dict) in &tables.font_dicts {
                            numbering.font_dicts.insert(pdf::font_address(&tables.fonts[id]), *dict);
                        }
                        for record in tables.type1.iter().filter(|record| record.no_tounicode) {
                            numbering.no_tounicode.insert(pdf::font_address(&tables.fonts[&record.font]));
                        }
                        numbering
                    }),
                };
                let base_lists = tables.base_lists();
                let vfs = tables.virtual_resources(&base_lists);
                let written = if range_glyphs {
                    pdf::write_preview_pages_with_virtual_fonts(&pages, range, &document, &type1, &vfs)
                } else {
                    pdf::write_document_pages_with_virtual_fonts(&pages, range, &document, &type1, &vfs)
                };
                written.map_err(|error| if self.minor >= 6 { tables.unembeddable(error) } else { error.into() })
            }
            _ => Err(Failure::protocol(format!("unknown render mode {mode}"))),
        }
    }
}

/// Serves NTPF on a byte stream until QUIT or the end of input.
pub fn serve(input: &mut impl Read, output: &mut impl Write) -> io::Result<()> {
    serve_up_to(input, output, None)
}

/// `serve` with Server::with_max_pdf.
pub fn serve_up_to(input: &mut impl Read, output: &mut impl Write, max_pdf: Option<u64>) -> io::Result<()> {
    let mut server = Server::with_max_pdf(max_pdf);
    while let Some((kind, payload)) = wire::read_message(input)? {
        let step = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| server.handle(kind, payload)))
            .unwrap_or_else(|panic| {
                let message = panic
                    .downcast_ref::<&str>()
                    .map(|s| (*s).to_owned())
                    .or_else(|| panic.downcast_ref::<String>().cloned())
                    .unwrap_or_else(|| "panic".to_owned());
                Step::Reply(wire::ERROR, Failure { code: code::INTERNAL, fields: vec![message] }.encode())
            });
        match step {
            Step::Continue => {}
            Step::Reply(kind, payload) => {
                wire::write_message(output, kind, &payload)?;
                output.flush()?;
            }
            Step::Quit => break,
        }
    }
    Ok(())
}

enum UnicodeTable {
    None,
    Tex(u32),
    Pairs(Vec<(String, String)>),
}

struct Settings {
    xetex: bool,
    paper: Paper,
    unicode: UnicodeTable,
    gen_to_unicode: bool,
    info_omit_date: bool,
    clock: JobClock,
    image_options: pdf::image::ImageOptions,
    pages_attr: Vec<u8>,
    catalog: Vec<u8>,
    info: Vec<u8>,
    names: Vec<u8>,
    trailer: Vec<u8>,
    open_action: Option<i32>,
    first_outline: i32,
    color_stacks: Vec<ColorStackInit>,
    glyph_unicode: BTreeMap<Vec<u8>, Vec<u8>>,
    glyph_lists: Vec<u32>,
    /// NTPF 1.1: the job's last object number and the trailer's /ID.
    numbering: Option<(usize, Option<Vec<u8>>, Option<Vec<u8>>, Option<Vec<u8>>)>,
    /// NTPF 1.4: the /Producer text, also in a job that numbers nothing.
    producer: Option<Vec<u8>>,
    /// NTPF 1.8: how the file is written, in pdfTeX mode.
    format: Option<pdf::FileFormat>,
}

fn decode_settings(payload: &[u8], server: &Server) -> Result<Settings, Failure> {
    let mut r = Reader::new(payload);
    let xetex = match r.u8()? {
        ENGINE_PDFTEX => false,
        ENGINE_XETEX => true,
        other => return Err(Failure::protocol(format!("unknown engine {other}"))),
    };
    let paper = Paper { width: r.i32()?, height: r.i32()?, horizontal_origin: r.i32()?, vertical_origin: r.i32()? };
    let unicode = match r.u8()? {
        0 => UnicodeTable::None,
        1 => UnicodeTable::Tex(r.u32()?),
        2 => {
            let mut pairs = Vec::new();
            for _ in 0..r.count()? {
                pairs.push((r.str()?.to_owned(), r.str()?.to_owned()));
            }
            UnicodeTable::Pairs(pairs)
        }
        _ => return Err(Failure::protocol("unknown glyph-to-Unicode table")),
    };
    let gen_to_unicode = r.bool()?;
    let info_omit_date = r.bool()?;
    let clock = JobClock { pdftex_date: r.str()?.to_owned(), xdvipdfmx_date: r.str()?.to_owned(), xetex_comment: r.str()?.to_owned() };
    let image_options = pdf::image::ImageOptions {
        hicolor: r.bool()?,
        apply_gamma: r.bool()?,
        gamma: r.i32()?,
        image_gamma: r.i32()?,
        compress: xetex,
    };
    let pages_attr = r.bytes()?.to_vec();
    let catalog = r.bytes()?.to_vec();
    let info = r.bytes()?.to_vec();
    let names = r.bytes()?.to_vec();
    let trailer = r.bytes()?.to_vec();
    let open_action = r.opt(Reader::i32)?;
    let first_outline = r.i32()?;
    let mut color_stacks = Vec::new();
    for _ in 0..r.count()? {
        color_stacks.push(ColorStackInit { init: r.bytes()?.to_vec(), literal_mode: literal_mode(&mut r)?, page_start: r.bool()? });
    }
    let mut glyph_unicode = BTreeMap::new();
    for _ in 0..r.count()? {
        glyph_unicode.insert(r.bytes()?.to_vec(), r.bytes()?.to_vec());
    }
    let mut glyph_lists = Vec::new();
    for _ in 0..r.count()? {
        glyph_lists.push(r.u32()?);
    }
    // NTPF 1.1: the job numbers objects as pdfTeX does.
    let mut given_producer = None;
    let numbering = if r.is_empty() && server.minor < 8 {
        None
    } else {
        let last = r.u32()? as usize;
        if last > MAX_NUMBER {
            return Err(Failure::protocol(format!("last number {last} is above {MAX_NUMBER}")));
        }
        let id = r.opt(|r| r.bytes().map(<[u8]>::to_vec))?;
        // NTPF 1.4: /PTEX.Fullbanner's value, absent when suppressed.
        // NTPF 1.4: /PTEX.Fullbanner's text, absent when suppressed; the
        // /Producer text.
        let (banner, producer) = if server.minor >= 4 {
            (r.opt(|r| r.bytes().map(<[u8]>::to_vec))?, Some(r.bytes()?.to_vec()))
        } else {
            (None, None)
        };
        // Written unescaped in parentheses: printable ASCII, no backslash,
        // parentheses that balance.
        for text in banner.iter().chain(&producer) {
            let mut depth = 0i32;
            let ok = text.iter().all(|&byte| {
                depth += match byte {
                    b'(' => 1,
                    b')' => -1,
                    _ => 0,
                };
                (0x20..=0x7e).contains(&byte) && byte != b'\\' && depth >= 0
            }) && depth == 0;
            if !ok {
                return Err(Failure::protocol("a banner or producer that is not printable ASCII with balanced parentheses and no backslash"));
            }
        }
        // `last` 0: the job numbers nothing (a numbering job's pages
        // take numbers, so its `last` is never 0), as in 1.1.
        given_producer.clone_from(&producer);
        (last != 0).then_some((last, id, banner, producer))
    };
    // NTPF 1.8, read and checked in both engines; the XDV driver's rules
    // hold in XeTeX mode.
    let format = if server.minor >= 8 {
        let (level, major, minor) = (r.u8()?, r.u8()?, r.u8()?);
        if level > 9 {
            return Err(Failure::protocol(format!("compress level {level} is not 0 to 9")));
        }
        if !(1..=9).contains(&major) || minor > 9 {
            return Err(Failure::protocol(format!("PDF version {major}.{minor} is not 1.0 to 9.9")));
        }
        (!xetex).then_some(pdf::FileFormat { level, version: (major, minor) })
    } else {
        None
    };
    Ok(Settings {
        producer: given_producer,
        format,
        numbering,
        xetex,
        paper,
        unicode,
        gen_to_unicode,
        info_omit_date,
        clock,
        image_options,
        pages_attr,
        catalog,
        info,
        names,
        trailer,
        open_action,
        first_outline,
        color_stacks,
        glyph_unicode,
        glyph_lists,
    })
}

/// The fonts of a render, owned here so that pages can borrow them.
struct Tables {
    minor: u16,
    fonts: BTreeMap<u32, Box<Font>>,
    /// NTPF 1.1: each font's dictionary number.
    font_dicts: BTreeMap<u32, usize>,
    /// NTPF 1.3: each font's resource name, and the expanded fonts' base
    /// and amount.
    names: BTreeMap<u32, u32>,
    expands: BTreeMap<u32, (u32, i32)>,
    natives: HashMap<u64, Arc<NativeFont>>,
    type1: Vec<Type1Record>,
    named: Vec<NamedRecord>,
    bitmaps: Vec<BitmapRecord>,
    vfs: Vec<(u32, crate::vf::VirtualFont, Vec<Option<u32>>)>,
    /// NTPF 1.6: what the expanded virtual fonts draw with.
    expanded_vfs: ExpandedVfs,
}

/// What a job may parse of included files whatever the caller's ceiling is.
const MIN_PARSED: usize = 1 << 26;

/// NTPF 1.6: the most local fonts a job's expanded virtual fonts get (the
/// entries of their VF messages count). A virtual font whose local fonts no
/// longer fit draws with them unexpanded.
const MAX_LOCAL_FONTS: usize = 1 << 14;

/// NTPF 1.6. pdfTeX sets an expanded virtual font's packets with its local
/// fonts expanded by the same amount, nested virtual fonts included. Each
/// (virtual font, amount) has local fonts of its own.
#[derive(Default)]
struct ExpandedVfs {
    locals: Vec<LocalFont>,
    /// The index in Tables::vfs and the local fonts, as indices of `locals`;
    /// None is the VF message's own fonts, unexpanded.
    fonts: Vec<(usize, Option<Vec<Option<usize>>>)>,
    /// The expanded fonts drawn with entry n of `fonts`.
    sent: Vec<(u32, usize)>,
}

/// A local font: FONT `of`, expanded by `amount`, itself drawn with entry
/// `packets` of ExpandedVfs::fonts when it is a virtual font.
struct LocalFont {
    font: Box<Font>,
    of: u32,
    amount: i32,
    packets: Option<usize>,
}

impl ExpandedVfs {
    /// `limit` is MAX_LOCAL_FONTS. The result depends on the job's records
    /// alone: FONT_EXPANDs are served in the order of their ids.
    fn new(
        fonts: &BTreeMap<u32, Box<Font>>,
        expands: &BTreeMap<u32, (u32, i32)>,
        vfs: &[(u32, crate::vf::VirtualFont, Vec<Option<u32>>)],
        limit: usize,
    ) -> Self {
        let mut virtuals = HashMap::new();
        for (index, (font, _, _)) in vfs.iter().enumerate() {
            virtuals.entry(*font).or_insert(index);
        }
        let mut this = Self::default();
        let mut entries: HashMap<(usize, i32), usize> = HashMap::new();
        let mut dropped = 0;
        let mut entries_used = 0;
        // The entry of a virtual font at an amount; its local fonts are
        // made when its turn comes, so fonts that name each other end.
        let mut entry = |fonts: &mut Vec<(usize, Option<Vec<Option<usize>>>)>, vf: usize, amount: i32| {
            *entries.entry((vf, amount)).or_insert_with(|| {
                fonts.push((vf, None));
                fonts.len() - 1
            })
        };
        let mut next = 0;
        for (&id, &(base, amount)) in expands {
            let Some(&vf) = virtuals.get(&base) else { continue };
            let number = entry(&mut this.fonts, vf, amount);
            this.sent.push((id, number));
            while next < this.fonts.len() {
                let vf = this.fonts[next].0;
                let bases = &vfs[vf].2;
                // Entries not made yet are all of this FONT_EXPAND's amount.
                entries_used += bases.len();
                if entries_used > limit {
                    entries_used -= bases.len();
                    dropped += 1;
                } else {
                    let mut own = Vec::with_capacity(bases.len());
                    for local in bases {
                        own.push(local.map(|of| {
                            let packets = virtuals.get(&of).map(|&vf| entry(&mut this.fonts, vf, amount));
                            this.locals.push(LocalFont { font: Box::new(fonts[&of].expanded(amount)), of, amount, packets });
                            this.locals.len() - 1
                        }));
                    }
                    this.fonts[next].1 = Some(own);
                }
                next += 1;
            }
        }
        if dropped > 0 {
            eprintln!("novatex-pdf: {dropped} expanded virtual fonts are drawn with unexpanded glyphs: the job's expanded local fonts are more than {limit}");
        }
        this
    }
}

/// NTPF 1.6 BITMAP_FONT, its bitmaps shared by the fonts of one name.
struct BitmapRecord {
    font: u32,
    name: String,
    bitmap: Arc<pdf::bitmap::BitmapFont>,
}

/// An encoding file, of which only the names count: a comment in another
/// encoding than UTF-8 is no error, as in pdfTeX.
fn encoding_text(text: Arc<[u8]>) -> Arc<[u8]> {
    if std::str::from_utf8(&text).is_ok() { text } else { text.iter().map(|&byte| if byte.is_ascii() { byte } else { 0 }).collect() }
}

/// NTPF 1.6: the most fonts an ERROR FONT_RESOURCE names.
const MAX_UNREADABLE: usize = 256;

/// NTPF 1.6: the most bytes of bitmaps the names of a job can have.
const MAX_BITMAPS: usize = 1 << 30;

fn decode_bitmaps(
    server: &Server,
    fonts: &BTreeMap<u32, Box<Font>>,
    names: &BTreeMap<u32, u32>,
    dicts: &BTreeMap<u32, usize>,
    outlines: &std::collections::HashSet<u32>,
) -> Result<Vec<BitmapRecord>, Failure> {
    let outline_names: std::collections::HashSet<u32> = outlines.iter().filter_map(|font| names.get(font).copied()).collect();
    let mut records: Vec<BitmapRecord> = Vec::new();
    // Each name's first record; the fonts seen.
    let mut first: HashMap<u32, usize> = HashMap::new();
    let mut seen = std::collections::HashSet::new();
    let mut total = 0usize;
    for payload in &server.job.bitmaps {
        let mut r = Reader::new(payload);
        let font = r.u32()?;
        let dpi = r.u32()?;
        let blob = server.blob(r.u32()?)?;
        let wrong = |what: String| Failure::protocol(format!("BITMAP_FONT {font}: {what}"));
        if !server.job.fonts.contains_key(&font) {
            return Err(wrong("unknown font".to_owned()));
        }
        if outlines.contains(&font) || !seen.insert(font) {
            return Err(PdfError::DuplicateFont.into());
        }
        let name = *names.get(&font).ok_or_else(|| wrong("the font has no name".to_owned()))?;
        if outline_names.contains(&name) {
            return Err(wrong(format!("an outline font has its name F{name}")));
        }
        let bitmap = pdf::bitmap::BitmapFont::parse(blob, dpi).map_err(wrong)?;
        let bitmap = match first.get(&name) {
            Some(&index) => {
                let other = &records[index];
                if fonts[&other.font].size != fonts[&font].size || !other.bitmap.same(&bitmap) || dicts.get(&other.font) != dicts.get(&font) {
                    return Err(wrong(format!("another font of its name F{name} differs")));
                }
                other.bitmap.clone()
            }
            None => {
                total = total.saturating_add(bitmap.len());
                if total > MAX_BITMAPS {
                    return Err(PdfError::SizeLimit.into());
                }
                first.insert(name, records.len());
                Arc::new(bitmap)
            }
        };
        records.push(BitmapRecord { font, name: format!("bitmap font F{name}"), bitmap });
    }
    Ok(records)
}

/// NTPF 1.3 TYPE1_NAMED.
struct NamedRecord {
    font: u32,
    ps_name: String,
    flags: Option<i32>,
    encoding: Option<Arc<[u8]>>,
    tfm_name: Option<String>,
    no_tounicode: bool,
}

struct Type1Record {
    font: u32,
    afm: bool,
    program: Arc<[u8]>,
    text: Option<Arc<[u8]>>,
    tfm_name: Option<String>,
    whole: bool,
    /// NTPF 1.1: \pdfnobuiltintounicode.
    no_tounicode: bool,
    /// NTPF 1.3: the font file as the map names it.
    file: Option<Vec<u8>>,
}

impl Tables {
    fn decode(server: &Server) -> Result<Self, Failure> {
        let mut fonts = BTreeMap::new();
        let mut font_dicts = BTreeMap::new();
        let mut names = BTreeMap::new();
        for (id, payload) in &server.job.fonts {
            let (font, dict, name) = decode_font(payload, server.minor)?;
            fonts.insert(*id, Box::new(font));
            if let Some(dict) = dict {
                font_dicts.insert(*id, dict as usize);
            }
            if let Some(name) = name {
                names.insert(*id, name);
            }
        }
        // NTPF 1.3: an expanded font has its base's metrics times the
        // amount, and its base's name and dictionary.
        let mut expands = BTreeMap::new();
        for (&id, &(base, amount)) in &server.job.expands {
            let original = fonts.get(&base).ok_or_else(|| Failure::protocol(format!("FONT_EXPAND {id}: unknown base font {base}")))?;
            let expanded = Box::new(original.expanded(amount));
            fonts.insert(id, expanded);
            let name = *names.get(&base).ok_or_else(|| Failure::protocol(format!("FONT_EXPAND {id}: base font {base} has no name")))?;
            names.insert(id, name);
            expands.insert(id, (base, amount));
        }
        let mut natives = HashMap::new();
        for (key, payload) in &server.job.natives {
            let mut r = Reader::new(payload);
            r.u64()?;
            let file_name = r.bytes()?.to_vec();
            let face_index = r.u32()?;
            let point_size = r.f32()?;
            let extend = r.f32()?;
            let slant = r.f32()?;
            let embolden = r.f32()?;
            let rgb = r.u32()?;
            let vertical = r.bool()?;
            let colored = r.bool()?;
            let program = server.blob(r.u32()?)?;
            natives.insert(
                *key,
                Arc::new(NativeFont {
                    file_name,
                    face_index,
                    point_size,
                    extend,
                    slant,
                    embolden,
                    rgb,
                    vertical,
                    colored,
                    program: SharedProgram(program),
                }),
            );
        }
        let mut type1 = Vec::new();
        for payload in &server.job.type1 {
            let mut r = Reader::new(payload);
            let font = r.u32()?;
            let afm = r.bool()?;
            let program = server.font_blob(r.u32()?, FontBlob::Program)?;
            let text = r.opt(Reader::u32)?.map(|id| if afm { server.blob(id) } else { server.font_blob(id, FontBlob::Encoding) }).transpose()?;
            let tfm_name = r.opt(|r| r.str().map(str::to_owned))?;
            let whole = r.bool()?;
            let (no_tounicode, file) = if server.minor >= 3 {
                (r.bool()?, r.opt(|r| r.bytes().map(<[u8]>::to_vec))?)
            } else {
                (!r.is_empty() && r.bool()?, None)
            };
            if !fonts.contains_key(&font) {
                return Err(Failure::protocol(format!("Type 1 resource for unknown font {font}")));
            }
            type1.push(Type1Record { font, afm, program, text, tfm_name, whole, no_tounicode, file });
        }
        let mut named = Vec::new();
        for payload in &server.job.named {
            let mut r = Reader::new(payload);
            let font = r.u32()?;
            let ps_name = r.str()?.to_owned();
            let flags = r.opt(Reader::i32)?;
            let encoding = r.opt(Reader::u32)?.map(|id| server.font_blob(id, FontBlob::Encoding)).transpose()?;
            let tfm_name = r.opt(|r| r.str().map(str::to_owned))?;
            let no_tounicode = r.bool()?;
            if !fonts.contains_key(&font) || expands.contains_key(&font) {
                return Err(Failure::protocol(format!("TYPE1_NAMED for unknown font {font}")));
            }
            named.push(NamedRecord { font, ps_name, flags, encoding, tfm_name, no_tounicode });
        }
        let outlines = type1.iter().map(|record| record.font).chain(named.iter().map(|record| record.font)).collect();
        let bitmaps = decode_bitmaps(server, &fonts, &names, &font_dicts, &outlines)?;
        let mut vfs = Vec::new();
        for payload in &server.job.vfs {
            let mut r = Reader::new(payload);
            let font = r.u32()?;
            let vf = crate::vf::VirtualFont::from_vf(&server.blob(r.u32()?)?)
                .map_err(|error| Failure { code: code::VIRTUAL_FONT, fields: vec![error.to_string()] })?;
            let mut bases = Vec::new();
            for _ in 0..r.count()? {
                bases.push(r.opt(Reader::u32)?);
            }
            for id in std::iter::once(font).chain(bases.iter().flatten().copied()) {
                if !fonts.contains_key(&id) {
                    return Err(Failure::protocol(format!("VF resource names unknown font {id}")));
                }
            }
            if let Some((&id, _)) = expands.iter().find(|(_, (base, _))| *base == font && server.minor < 6) {
                return Err(Failure {
                    code: code::VIRTUAL_FONT,
                    fields: vec![format!("FONT_EXPAND {id}: an expanded virtual font (send its glyphs with the base FONT)")],
                });
            }
            vfs.push((font, vf, bases));
        }
        let expanded_vfs = if server.minor >= 6 { ExpandedVfs::new(&fonts, &expands, &vfs, MAX_LOCAL_FONTS) } else { ExpandedVfs::default() };
        Ok(Self { minor: server.minor, fonts, font_dicts, names, expands, natives, type1, named, bitmaps, vfs, expanded_vfs })
    }

    fn font(&self, id: u32) -> Result<&Font, Failure> {
        self.fonts.get(&id).map(Box::as_ref).ok_or_else(|| Failure::protocol(format!("unknown font {id}")))
    }

    /// NTPF 1.6: ERROR FONT_RESOURCE names the fonts that failed: after
    /// the first one's reason, each one's FONT id, name and reason.
    fn unreadable(&self, failed: &[(u32, String)]) -> Failure {
        let mut fields = vec![failed[0].1.clone()];
        for (id, reason) in failed.iter().take(MAX_UNREADABLE) {
            fields.extend([id.to_string(), self.resource_name(*id), reason.clone()]);
        }
        Failure { code: code::FONT_RESOURCE, fields }
    }

    /// What the TYPE1 or TYPE1_NAMED of FONT `id` calls it: its TFM, else
    /// its font file, else nothing.
    fn resource_name(&self, id: u32) -> String {
        let named = self.named.iter().find(|record| record.font == id).map(|record| (record.tfm_name.clone(), Some(record.ps_name.clone())));
        let sent = self.type1.iter().find(|record| record.font == id).map(|record| {
            (record.tfm_name.clone(), record.file.as_ref().map(|file| String::from_utf8_lossy(file).into_owned()))
        });
        sent.or(named).and_then(|(tfm, file)| tfm.or(file)).unwrap_or_default()
    }

    /// NTPF 1.6: a Type 1 program XeTeX mode's writer could not embed is
    /// an ERROR FONT_RESOURCE as well, for every FONT of its name.
    fn unembeddable(&self, error: PdfError) -> Failure {
        if let PdfError::NativeFontFile { font, reason } = &error {
            let failed: Vec<(u32, String)> = self
                .type1
                .iter()
                .filter(|record| record.tfm_name.as_ref() == Some(font))
                .map(|record| (record.font, (*reason).to_owned()))
                .collect();
            if !failed.is_empty() {
                return self.unreadable(&failed);
            }
        }
        error.into()
    }

    fn type1(&self, programs: &mut Programs, minor: u16, xetex: bool) -> Result<Vec<Type1Font<'_>>, Failure> {
        let mut failed: Vec<(u32, String)> = Vec::new();
        let resource_error = |error: pdf::FontResourceError| Failure { code: code::FONT_RESOURCE, fields: vec![format!("{error:?}")] };
        fn utf8(text: &Option<Arc<[u8]>>) -> Result<Option<&str>, Failure> {
            text.as_deref().map(|text| std::str::from_utf8(text).map_err(|_| Failure::protocol("a font text is not UTF-8"))).transpose()
        }
        let ids: Vec<u32> = (self.type1.iter().map(|record| record.font))
            .chain(self.named.iter().map(|record| record.font))
            .chain(self.bitmaps.iter().map(|record| record.font))
            .collect();
        let mut list = self
            .type1
            .iter()
            .map(|record| {
                let font = self.font(record.font)?;
                let parsed = if record.afm {
                    let afm = utf8(&record.text)?.ok_or_else(|| Failure::protocol("an AFM resource without its AFM"))?;
                    Type1Font::new(font, &record.program, afm).map_err(resource_error)?
                } else {
                    let key = (record.program.as_ptr() as usize, record.text.as_ref().map_or(0, |text| text.as_ptr() as usize));
                    let known = programs.get(&key).map(|(_, _, program)| program);
                    let parsed = Type1Font::from_font_file_with(font, &record.program, utf8(&record.text)?, known).map_err(resource_error)?;
                    programs.entry(key).or_insert_with(|| (record.program.clone(), record.text.clone(), parsed.shared_program()));
                    parsed
                };
                let parsed = match &record.tfm_name {
                    Some(name) => parsed.with_tfm_name(name),
                    None => parsed,
                };
                if record.whole { parsed.embed_whole() } else { parsed }.checked(xetex).map_err(resource_error)
            })
            .chain(self.named.iter().map(|record| {
                let font = self.font(record.font)?;
                let encoding = utf8(&record.encoding)?;
                let parsed = Type1Font::named(font, &record.ps_name, record.flags, encoding, record.no_tounicode).map_err(resource_error)?;
                Ok(match &record.tfm_name {
                    Some(name) => parsed.with_tfm_name(name),
                    None => parsed,
                })
            }))
            .chain(self.bitmaps.iter().map(|record| Ok(Type1Font::from_bitmaps(self.font(record.font)?, &record.name, record.bitmap.clone()))))
            .zip(&ids)
            .filter_map(|(font, id)| match font {
                Err(error) if minor >= 6 && error.code == code::FONT_RESOURCE => {
                    failed.push((*id, error.fields.concat()));
                    None
                }
                font => Some(font),
            })
            .collect::<Result<Vec<_>, Failure>>()?;
        if !failed.is_empty() {
            return Err(self.unreadable(&failed));
        }
        // An expanded font shows its base's program.
        let mut owners = HashMap::new();
        for (index, owner) in ids.iter().enumerate() {
            owners.entry(*owner).or_insert(index);
        }
        for (&id, &(base, _)) in &self.expands {
            if let Some(&index) = owners.get(&base) {
                let derived = list[index].derived(self.fonts[&id].as_ref());
                list.push(derived);
            }
        }
        for local in &self.expanded_vfs.locals {
            if let Some(&index) = owners.get(&self.dictionary_font(local.of)) {
                let derived = list[index].derived(&local.font);
                list.push(derived);
            }
        }
        Ok(list)
    }

    /// The FONT that each font is, or was made for: an expanded one's base.
    fn addresses(&self) -> HashMap<usize, u32> {
        let own = self.fonts.iter().map(|(&id, font)| (pdf::font_address(font), self.dictionary_font(id)));
        let locals = self.expanded_vfs.locals.iter().map(|local| (pdf::font_address(&local.font), self.dictionary_font(local.of)));
        own.chain(locals).collect()
    }

    /// The FONT whose dictionary shows font `id`: an expanded font's base.
    fn dictionary_font(&self, mut id: u32) -> u32 {
        // A FONT_EXPAND's base has a smaller id or is no FONT_EXPAND, or
        // decode refused it.
        while let Some(&(base, _)) = self.expands.get(&id) {
            id = base;
        }
        id
    }

    /// NTPF 1.3: the resource names and expansions, None for a 1.1 job.
    fn font_names(&self) -> Option<pdf::FontNames> {
        if self.names.is_empty() {
            return None;
        }
        let mut names = pdf::FontNames::default();
        for (id, font) in &self.fonts {
            let Some(&name) = self.names.get(id) else { continue };
            let (expand, base) = match self.expands.get(id) {
                Some(&(base, amount)) => (amount, Some(pdf::font_address(&self.fonts[&base]))),
                None => (0, None),
            };
            names.fonts.insert(pdf::font_address(font), pdf::FontName { name, expand, base });
        }
        for local in &self.expanded_vfs.locals {
            let Some(&name) = self.names.get(&local.of) else { continue };
            let base = Some(pdf::font_address(&self.fonts[&self.dictionary_font(local.of)]));
            names.fonts.insert(pdf::font_address(&local.font), pdf::FontName { name, expand: local.amount, base });
        }
        Some(names)
    }

    fn base_lists(&self) -> Vec<Vec<Option<&Font>>> {
        let sent = self.vfs.iter().map(|(_, _, bases)| bases.iter().map(|base| base.map(|id| self.fonts[&id].as_ref())).collect());
        let expanded = self.expanded_vfs.fonts.iter().map(|(_, fonts)| {
            fonts.iter().flatten().map(|local| local.map(|local| self.expanded_vfs.locals[local].font.as_ref())).collect()
        });
        sent.chain(expanded).collect()
    }

    fn virtual_resources<'s>(&'s self, base_lists: &'s [Vec<Option<&'s Font>>]) -> Vec<crate::vf::VirtualResource<'s>> {
        let expanded = &self.expanded_vfs;
        let sent = expanded.sent.iter().map(|(id, entry)| (self.fonts[id].as_ref(), *entry));
        let locals = expanded.locals.iter().filter_map(|local| Some((local.font.as_ref(), local.packets?)));
        self.vfs
            .iter()
            .zip(base_lists)
            .map(|((font, vf, _), bases)| crate::vf::VirtualResource { font: self.fonts[font].as_ref(), vf, bases })
            .chain(sent.chain(locals).map(|(font, entry)| {
                let (vf, own) = &expanded.fonts[entry];
                let bases = if own.is_some() { self.vfs.len() + entry } else { *vf };
                crate::vf::VirtualResource { font, vf: &self.vfs[*vf].1, bases: &base_lists[bases] }
            }))
            .collect()
    }
}

/// A FONT: the metrics, the dictionary number (1.1; 0 is none from 1.3)
/// and the resource name (1.3).
fn decode_font(payload: &[u8], minor: u16) -> Result<(Font, Option<u32>, Option<u32>), Failure> {
    let mut r = Reader::new(payload);
    r.u32()?;
    let checksum = r.array::<4>()?;
    let design_size = r.i32()?;
    let size = r.i32()?;
    if !(0..crate::vf::MAX_SIZE).contains(&size) {
        return Err(Failure::protocol(format!("FONT size {size}sp is out of range")));
    }
    let mut glyphs = [None; 256];
    for glyph in glyphs.iter_mut() {
        *glyph = r.opt(|r| Ok(Dimensions { width: r.i32()?, height: r.i32()?, depth: r.i32()? }))?;
    }
    let mut parameters = Vec::new();
    for _ in 0..r.count()? {
        parameters.push(r.i32()?);
    }
    let mut italics = [0; 256];
    for italic in italics.iter_mut() {
        *italic = r.i32()?;
    }
    let mut tags = [(0, 0); 256];
    for tag in tags.iter_mut() {
        *tag = (r.u8()?, r.u8()?);
    }
    let mut extensibles = Vec::new();
    for _ in 0..r.count()? {
        extensibles.push(r.array::<4>()?);
    }
    let mut fix_widths = [0; 256];
    for width in fix_widths.iter_mut() {
        *width = r.i32()?;
    }
    let (dict, name) = if minor >= 3 {
        let dict = Some(r.u32()?).filter(|dict| *dict != 0);
        let name = r.u32()?;
        if name == 0 {
            return Err(Failure::protocol("FONT: resource name 0"));
        }
        (dict, Some(name))
    } else {
        (if r.is_empty() { None } else { Some(r.u32()?) }, None)
    };
    Ok((Font::from_parts(checksum, design_size, size, glyphs, parameters, italics, tags, extensibles, fix_widths), dict, name))
}

fn decode_dest_id(r: &mut Reader<'_>) -> Result<DestId, Failure> {
    Ok(match r.u8()? {
        0 => DestId::Num(r.i32()?),
        1 => DestId::Name(Arc::from(r.bytes()?)),
        _ => return Err(Failure::protocol("unknown destination id")),
    })
}

fn decode_action(r: &mut Reader<'_>) -> Result<PdfAction, Failure> {
    let file = |r: &mut Reader<'_>| r.opt(|r| r.bytes().map(Arc::from));
    Ok(match r.u8()? {
        0 => PdfAction::User(Arc::from(r.bytes()?)),
        1 => {
            let file = file(r)?;
            let id = decode_dest_id(r)?;
            PdfAction::Goto { file, id, new_window: r.u8()? }
        }
        2 => {
            let file = file(r)?;
            let page = r.i32()?;
            let text = Arc::from(r.bytes()?);
            PdfAction::Page { file, page, text, new_window: r.u8()? }
        }
        3 => {
            let file = file(r)?;
            PdfAction::Thread { file, id: decode_dest_id(r)? }
        }
        _ => return Err(Failure::protocol("unknown action")),
    })
}

/// A literal's mode: set origin, direct page or direct always.
fn literal_mode(r: &mut Reader<'_>) -> Result<u8, Failure> {
    match r.u8()? {
        mode @ 0..=crate::layout::DIRECT_ALWAYS => Ok(mode),
        mode => Err(Failure::protocol(format!("literal mode {mode}"))),
    }
}

fn decode_rect(r: &mut Reader<'_>) -> Result<[i32; 4], Failure> {
    Ok([r.i32()?, r.i32()?, r.i32()?, r.i32()?])
}

/// Forms inside forms: the writer walks them recursively.
const MAX_FORM_DEPTH: usize = 128;

/// Each OBJECT 4's own marks (1.3), and how deep forms nest in them.
type OwnMarks<'t> = BTreeMap<i32, (Arc<Vec<Mark<'t>>>, usize)>;

/// How deep the forms of `marks` nest, their own marks taken from `forms`.
fn form_depth(marks: &[Mark<'_>], forms: &OwnMarks<'_>) -> Result<usize, Failure> {
    let mut deepest = 0;
    for mark in marks {
        if let Mark::Form { object, marks, .. } = mark {
            let depth = 1 + match forms.get(object) {
                Some((_, depth)) => *depth,
                None => form_depth(marks, forms)?,
            };
            if depth > MAX_FORM_DEPTH {
                return Err(Failure::protocol(format!("form {object}: forms nest more than {MAX_FORM_DEPTH} deep")));
            }
            deepest = deepest.max(depth);
        }
    }
    Ok(deepest)
}

/// NTPF 1.7, XeTeX mode: how deep forms nest at most.
const MAX_XETEX_FORMS: usize = 32;

/// The forms each form shows.
type FormKids = BTreeMap<i32, std::collections::BTreeSet<i32>>;

/// Refuses two forms, or a form and an image, of one name /Fm*n*: a page
/// with both would show one of them twice.
fn check_names(objects: &[PdfObject]) -> Result<(), Failure> {
    let mut forms = std::collections::HashSet::new();
    for object in objects {
        if let PdfObject::Form { index, .. } = object {
            if !forms.insert(*index) {
                return Err(Failure::protocol(format!("two forms have the index {index}")));
            }
        }
    }
    for object in objects {
        if let PdfObject::Image { image, index, .. } = object {
            if image.form_name && forms.contains(index) {
                return Err(Failure::protocol(format!("a form and an image have the index {index}")));
            }
        }
    }
    Ok(())
}

/// Refuses forms that nest too deep, or in themselves.
fn check_nesting(forms: &[Mark<'_>]) -> Result<(), Failure> {
    let shows = |marks: &[Mark<'_>]| marks.iter().filter_map(|mark| if let Mark::Form { object, .. } = mark { Some(*object) } else { None }).collect();
    let kids: FormKids =
        forms.iter().filter_map(|form| if let Mark::Form { object, marks, .. } = form { Some((*object, shows(marks))) } else { None }).collect();
    /// The forms on the longest way down from `form`, itself one of them;
    /// None when that is too many below `level` others.
    fn depth(form: i32, level: usize, kids: &FormKids, known: &mut HashMap<i32, usize>) -> Option<usize> {
        if let Some(&depth) = known.get(&form) {
            return (level + depth <= MAX_XETEX_FORMS).then_some(depth);
        }
        let Some(own) = kids.get(&form) else { return Some(0) };
        if level == MAX_XETEX_FORMS {
            return None;
        }
        let mut deepest = 0;
        for &kid in own {
            deepest = deepest.max(depth(kid, level + 1, kids, known)?);
        }
        known.insert(form, deepest + 1);
        Some(deepest + 1)
    }
    let mut known = HashMap::new();
    for &form in kids.keys() {
        if depth(form, 0, &kids, &mut known).is_none() {
            return Err(Failure::protocol(format!("form {form}: forms nest in themselves or more than {MAX_XETEX_FORMS} deep")));
        }
    }
    Ok(())
}

/// NTPF 1.3: marks with each form's own marks in place of the ones a
/// reference carries.
fn with_form_marks<'t>(marks: &[Mark<'t>], forms: &OwnMarks<'t>) -> Vec<Mark<'t>> {
    marks
        .iter()
        .map(|mark| match mark {
            Mark::Form { h, v, object, marks } => Mark::Form {
                h: *h,
                v: *v,
                object: *object,
                marks: forms.get(object).map_or_else(|| Arc::new(with_form_marks(marks, forms)), |(own, _)| own.clone()),
            },
            other => other.clone(),
        })
        .collect()
}

/// NTPF 1.7, part 8: DONE ends with the characters that are not drawn.
fn write_undrawn(w: &mut Writer) {
    let (list, total) = undrawn::take();
    w.u32(list.len() as u32);
    for entry in &list {
        match &entry.font {
            FontRef::Tfm(id) => w.u8(1).u32(*id),
            FontRef::Native(file, face) => w.u8(2).bytes(file.as_bytes()).u32(*face),
        };
        w.u32(entry.code).u8(entry.reason as u8);
    }
    w.u32(total);
}

/// An OBJECT, its 1.1 numbers, and (1.3) a form's immediacy and marks.
#[allow(clippy::type_complexity)]
fn decode_object<'p>(payload: &'p [u8], server: &Server, files: &Files) -> Result<(PdfObject, Vec<usize>, Option<(bool, &'p [u8])>), Failure> {
    let mut form_marks = None;
    let mut r = Reader::new(payload);
    let own_number = r.u32()? as usize;
    let mut numbers = Vec::new();
    let object = match r.u8()? {
        1 => {
            let data = r.opt(|r| r.bytes().map(<[u8]>::to_vec))?;
            let stream = r.bool()?;
            PdfObject::Raw { data, stream, attr: r.bytes()?.to_vec() }
        }
        2 => PdfObject::Annot,
        3 => {
            let attr = r.bytes()?.to_vec();
            let index = r.i32()?;
            let size = [r.i32()?, r.i32()?, r.i32()?];
            let name = r.bytes()?;
            let data = server.blob(r.u32()?)?;
            let page = r.i32()?;
            let named = r.opt(|r| r.bytes())?;
            let colorspace = r.i32()?;
            let page_box = r.u8()?;
            let mut lookups: Vec<(&[u8], Option<Arc<pdf::image::MapFont>>)> = Vec::new();
            for _ in 0..r.count()? {
                let asked = r.bytes()?;
                let found = r
                    .opt(|r| {
                        let ps_name = r.bytes()?.to_vec();
                        let program = r.u32()?;
                        let flags = r.opt(Reader::i32)?;
                        let subset = r.bool()?;
                        Ok((ps_name, program, flags, subset))
                    })?
                    .map(|(ps_name, program, flags, subset)| {
                        Ok::<_, Failure>(Arc::new(pdf::image::MapFont { ps_name, program: server.font_blob(program, FontBlob::Program)?, flags, subset }))
                    })
                    .transpose()?;
                lookups.push((asked, found));
            }
            let lookup = |asked: &[u8]| lookups.iter().find(|(name, _)| *name == asked).and_then(|(_, found)| found.clone());
            let mut image = pdf::image::read_image(name, data, page, named, colorspace, page_box, &lookup, files)
                .map_err(|text| Failure { code: code::IMAGE, fields: vec![pdf::image::located(&text, name, own_number)] })?;
            if !r.is_empty() || server.minor >= 3 {
                for _ in 0..r.count()? {
                    numbers.push(r.u32()? as usize);
                }
            }
            if server.minor >= 3 {
                // NTPF 1.3: the replaced fonts' numbers, by the font
                // dictionary's number in the included file.
                for _ in 0..r.count()? {
                    let source = r.u32()?;
                    let given = [r.u32()?, r.u32()?, r.u32()?, r.u32()?].map(|number| number as usize);
                    let [dict, encoding, descriptor, name] = given;
                    let font = match &mut image.kind {
                        pdf::image::ImageKind::Pdf(included) => included.fonts.iter_mut().find(|font| font.object == source),
                        _ => None,
                    };
                    let Some(font) = font else {
                        return Err(Failure::protocol(format!("image has no replaced font {source}")));
                    };
                    if dict == 0 || descriptor == 0 || name == 0 {
                        return Err(Failure::protocol(format!("replaced font {source}: numbers {given:?}")));
                    }
                    font.numbers = Some(pdf::epdf_font::FontNumbers { dict, encoding, descriptor, name });
                    numbers.retain(|number| !given.contains(number));
                }
            }
            if server.minor >= 4 {
                // NTPF 1.4: the alpha group (a PNG with an alpha channel
                // only) and \pdfsuppressptexinfo's image bits.
                let alpha_group = r.u32()? as usize;
                let suppress = r.u8()?;
                let alpha = matches!(&image.kind, pdf::image::ImageKind::Png(info) if matches!(info.color_type, 4 | 6));
                if alpha_group != 0 && !alpha {
                    return Err(Failure::protocol(format!("alpha group {alpha_group} for an image without an alpha channel")));
                }
                if suppress & !14 != 0 {
                    return Err(Failure::protocol(format!("suppress {suppress} has bits other than 2, 4 and 8")));
                }
                image.alpha_group = alpha_group;
                image.suppress = Some(suppress);
                if let pdf::image::ImageKind::Pdf(included) = &mut image.kind {
                    included.name = name.to_vec();
                }
            }
            if server.minor >= 5 {
                // NTPF 1.5: the resource name's prefix and the PDF page's
                // /Matrix, 0 or 1 each.
                let flag = |r: &mut Reader<'_>, what: &str| -> Result<bool, Failure> {
                    match r.u8()? {
                        0 => Ok(false),
                        1 => Ok(true),
                        other => Err(Failure::protocol(format!("OBJECT 3 {what} {other}"))),
                    }
                };
                image.form_name = flag(&mut r, "resource prefix")?;
                image.always_matrix = flag(&mut r, "matrix")?;
            }
            PdfObject::Image { image: Arc::new(image), attr, index, size }
        }
        4 => {
            // The box register: not used.
            r.u32()?;
            let attr = r.bytes()?.to_vec();
            let resources = r.bytes()?.to_vec();
            let index = r.i32()?;
            let size = [r.i32()?, r.i32()?, r.i32()?];
            if !r.is_empty() || server.minor >= 3 {
                numbers.extend(Some(r.u32()? as usize).filter(|number| *number != 0));
            }
            if server.minor >= 3 {
                form_marks = Some((r.bool()?, r.rest()));
            }
            PdfObject::Form { attr, resources, index, size }
        }
        5 if server.minor >= 3 => match r.u8()? {
            0 => PdfObject::Title(r.bytes()?.to_vec()),
            1 => PdfObject::Action(decode_action(&mut r)?),
            kind => return Err(Failure::protocol(format!("OBJECT 5 of kind {kind}"))),
        },
        5 => PdfObject::Direct(r.bytes()?.to_vec()),
        6 => {
            let action = r.i32()?;
            // No action 0 in any minor version: a bookmark without /A has an
            // empty user action.
            if action == 0 {
                return Err(Failure::protocol("OBJECT 6 with action 0"));
            }
            let title = r.i32()?;
            let count = r.i32()?;
            let attr = r.bytes()?.to_vec();
            PdfObject::Outline(Outline {
                action,
                title,
                count,
                attr,
                prev: r.i32()?,
                next: r.i32()?,
                first: r.i32()?,
                last: r.i32()?,
                parent: r.i32()?,
            })
        }
        7 => PdfObject::Page(r.i32()?),
        8 => PdfObject::Dest(decode_dest_id(&mut r)?),
        _ => return Err(Failure::protocol("unknown object kind")),
    };
    Ok((object, numbers, form_marks))
}

/// Whether an image's replaced fonts carry the job's numbers (NTPF 1.3).
fn replaced_numbers(object: &PdfObject) -> bool {
    included_fonts(object).iter().any(|font| font.numbers.is_some())
}

/// The fonts of an included PDF that the job replaces.
fn included_fonts(object: &PdfObject) -> &[pdf::epdf_font::ReplacedFont] {
    match object {
        PdfObject::Image { image, .. } => match &image.kind {
            pdf::image::ImageKind::Pdf(included) => &included.fonts,
            _ => &[],
        },
        _ => &[],
    }
}

/// A PAGE and its own numbers (NTPF 1.1).
fn decode_page<'t>(payload: &[u8], tables: &'t Tables, minor: u16) -> Result<(Page<'t>, Option<pdf::PageNumbers>), Failure> {
    let mut r = Reader::new(payload);
    r.u32()?;
    let width = r.i32()?;
    let height = r.i32()?;
    let pdf = r.opt(|r| {
        Ok(PdfPage {
            page_width: r.i32()?,
            page_height: r.i32()?,
            h_origin: r.i32()?,
            v_origin: r.i32()?,
            page_attr: r.bytes()?.to_vec(),
            page_resources: r.bytes()?.to_vec(),
        })
    })?;
    let marks = decode_marks(&mut r, tables)?;
    let mut boxes = Vec::new();
    for _ in 0..r.count()? {
        boxes.push(BoxSpan { marks: r.u32()?..r.u32()? });
    }
    let numbers = if r.is_empty() {
        None
    } else {
        let resources = r.u32()? as usize;
        let contents = r.u32()? as usize;
        let node = r.opt(Reader::u32)?.map(|node| node as usize);
        // NTPF 1.4: the page group and the image it comes from (0: the
        // alpha group).
        let group = if minor >= 4 {
            let (group, image) = (r.u32()? as usize, r.u32()?);
            (group != 0).then_some((group, image))
        } else {
            None
        };
        Some(pdf::PageNumbers { resources, contents, node, group })
    };
    Ok((Page { width, height, marks: Arc::new(marks), pdf, boxes: Arc::new(boxes) }, numbers))
}

fn decode_marks<'t>(r: &mut Reader<'_>, tables: &'t Tables) -> Result<Vec<Mark<'t>>, Failure> {
    decode_marks_at(r, tables, 0)
}

fn decode_marks_at<'t>(r: &mut Reader<'_>, tables: &'t Tables, depth: usize) -> Result<Vec<Mark<'t>>, Failure> {
    let count = r.count()?;
    let mut marks = Vec::with_capacity(count);
    // Runs of glyphs of one font look it up once.
    let mut last: Option<(u32, &'t Font)> = None;
    for _ in 0..count {
        let mark = match r.u8()? {
            1 => {
                let h = r.i32()?;
                let v = r.i32()?;
                let id = r.u32()?;
                let font = match last {
                    Some((last_id, font)) if last_id == id => font,
                    _ => {
                        let font = tables.font(id)?;
                        last = Some((id, font));
                        font
                    }
                };
                Mark::Glyph { h, v, glyph: Glyph { font, code: r.u8()?, source: SourceTag::NONE } }
            }
            2 => Mark::Rule { h: r.i32()?, v: r.i32()?, width: r.i32()?, height: r.i32()?, source: SourceTag::NONE },
            3 => Mark::Special { h: r.i32()?, v: r.i32()?, text: Arc::from(r.bytes()?) },
            4 => {
                let h = r.i32()?;
                let v = r.i32()?;
                let whatsit = match r.u8()? {
                    0 => PdfWhatsit::Other,
                    1 => PdfWhatsit::Literal { mode: literal_mode(r)?, text: Arc::from(r.bytes()?) },
                    2 => {
                        let stack = r.i32()?;
                        let command = r.u8()?;
                        if command > crate::layout::COLORSTACK_CURRENT {
                            return Err(Failure::protocol(format!("color stack command {command}")));
                        }
                        PdfWhatsit::ColorStack { stack, command, text: Arc::from(r.bytes()?) }
                    }
                    3 => PdfWhatsit::SetMatrix(Arc::from(r.bytes()?)),
                    4 => PdfWhatsit::Save,
                    5 => PdfWhatsit::Restore,
                    // NTPF 1.7. The font is the back end's own.
                    kind @ 6..=8 if tables.minor >= 7 => {
                        if kind != 7 && r.u32()? != 0 {
                            return Err(Failure::protocol("a space font of the job"));
                        }
                        match kind {
                            6 => PdfWhatsit::InterwordSpace(true),
                            7 => PdfWhatsit::InterwordSpace(false),
                            _ => PdfWhatsit::FakeSpace,
                        }
                    }
                    _ => return Err(Failure::protocol("unknown whatsit")),
                };
                Mark::Pdf { h, v, whatsit }
            }
            5 => Mark::Image { h: r.i32()?, v: r.i32()?, object: r.i32()?, width: r.i32()?, height: r.i32()? },
            6 => {
                let h = r.i32()?;
                let v = r.i32()?;
                let object = r.i32()?;
                if depth == MAX_FORM_DEPTH {
                    return Err(Failure::protocol(format!("form {object}: forms nest more than {MAX_FORM_DEPTH} deep")));
                }
                Mark::Form { h, v, object, marks: Arc::new(decode_marks_at(r, tables, depth + 1)?) }
            }
            7 => {
                let object = r.opt(Reader::i32)?;
                let rect = decode_rect(r)?;
                let kind = match r.u8()? {
                    0 => AnnotationKind::Annot(Arc::from(r.bytes()?)),
                    1 => {
                        let attr = Arc::from(r.bytes()?);
                        AnnotationKind::Link { attr, action: Arc::new(decode_action(r)?) }
                    }
                    _ => return Err(Failure::protocol("unknown annotation")),
                };
                Mark::Annotation(Arc::new(Annotation { object, rect, kind }))
            }
            8 => {
                let id = decode_dest_id(r)?;
                let kind = match r.u8()? {
                    0 => DestKind::Xyz(r.opt(Reader::i32)?),
                    1 => DestKind::Fit,
                    2 => DestKind::FitH,
                    3 => DestKind::FitV,
                    4 => DestKind::FitB,
                    5 => DestKind::FitBH,
                    6 => DestKind::FitBV,
                    7 => DestKind::FitR,
                    _ => return Err(Failure::protocol("unknown destination kind")),
                };
                let h = r.i32()?;
                let v = r.i32()?;
                Mark::Destination(Arc::new(Destination { id, kind, h, v, rect: decode_rect(r)? }))
            }
            9 => Mark::SavePos { h: r.i32()?, v: r.i32()? },
            // NTPF 1.7: with the text.
            tag @ (10 | 11) if tag == 10 || tables.minor >= 7 => {
                let h = r.i32()?;
                let v = r.i32()?;
                let key = r.u64()?;
                let engine = tables.natives.get(&key).cloned().ok_or_else(|| Failure::protocol(format!("unknown native font {key}")))?;
                let count = r.count()?;
                let mut glyphs = Vec::with_capacity(count);
                for _ in 0..count {
                    glyphs.push(NativeGlyph { id: r.u16()?, cluster: r.u16()?, x: r.i32()?, y: r.i32()? });
                }
                let mut text = Vec::new();
                if tag == 11 {
                    let units = r.count()?;
                    if !(1..=0xFFFF).contains(&units) {
                        return Err(Failure::protocol(format!("a text of {units} units")));
                    }
                    for _ in 0..units {
                        text.push(r.u16()?);
                    }
                }
                Mark::NativeGlyphs { h, v, word: Arc::new(NativeWord { font: key as usize, engine, glyphs: glyphs.into(), text: text.into() }) }
            }
            _ => return Err(Failure::protocol("unknown mark")),
        };
        marks.push(mark);
    }
    Ok(marks)
}


#[cfg(test)]
mod tests {
    use super::*;

    fn send(server: &mut Server, kind: u8, payload: Vec<u8>) -> Vec<u8> {
        match server.handle(kind, payload) {
            Step::Continue => Vec::new(),
            Step::Reply(wire::DONE, payload) => {
                let mut r = Reader::new(&payload);
                assert_eq!(r.u8().unwrap(), 0);
                r.bytes().unwrap().to_vec()
            }
            Step::Reply(kind, payload) if kind == wire::ERROR => panic!("ERROR {:?}", String::from_utf8_lossy(&payload)),
            Step::Reply(..) => Vec::new(),
            Step::Quit => unreachable!(),
        }
    }

    /// What is made of an irregular font file is made once, not for each
    /// font, and forgotten with the blob.
    #[test]
    fn fonts_share_what_is_made_of_a_file() {
        let mut server = Server::new();
        for (kind, payload) in crate::ntpf16_tests::fonts_of_one_pfa().messages {
            send(&mut server, kind, payload);
        }
        let files = |server: &Server| {
            let Ok(tables) = Tables::decode(server) else { panic!("the job was refused") };
            let first = &tables.type1[0];
            assert_eq!(tables.type1.len(), 100);
            for record in &tables.type1 {
                assert!(Arc::ptr_eq(&record.program, &first.program) && Arc::ptr_eq(record.text.as_ref().unwrap(), first.text.as_ref().unwrap()));
            }
            (first.program.clone(), first.text.clone().unwrap())
        };
        let (program, text) = files(&server);
        assert!(program[0] == 0x80 && std::str::from_utf8(&text).is_ok());
        assert!(Arc::ptr_eq(&files(&server).0, &program));
        let mut w = Writer::default();
        w.u32(10).bytes(b"/E [ /B ] def");
        send(&mut server, wire::BLOB, w.out);
        assert_eq!(&files(&server).1[..], b"/E [ /B ] def");
        let mut w = Writer::default();
        w.u32(1).u32(9);
        send(&mut server, wire::FORGET, w.out);
        assert!(Tables::decode(&server).is_err() && server.font_blobs.borrow().len() == 1);
    }

    fn object_text<'a>(pdf: &'a str, number: usize) -> &'a str {
        let start = pdf.find(&format!("\n{number} 0 obj\n")).unwrap_or_else(|| panic!("object {number} missing"));
        let rest = &pdf[start + 1..];
        &rest[..rest.find("endobj").unwrap()]
    }

    /// A job numbered as pdfTeX numbers it (NTPF 1.1): eight pages of a
    /// rule, a form on page 1, an immediate \pdfobj, a reserved one.
    fn numbered_job(server: &mut Server) {
        let mut w = Writer::default();
        w.out.extend_from_slice(wire::MAGIC);
        w.u16(1).u16(1);
        send(server, wire::HELLO, w.out);
        send(server, wire::JOB, Vec::new());
        let mut w = Writer::default();
        w.u8(0).u32(0).u32(0).u32(0).u32(0).u8(0).u8(0).u8(1);
        w.bytes(b"D:20261217120000Z").bytes(b"D:20261217120000Z").bytes(b" XeTeX output 2026.12.17:1200");
        w.u8(0).u8(0).u32(0).u32(0);
        w.bytes(b"").bytes(b"").bytes(b"").bytes(b"").bytes(b"");
        w.u8(0).u32(0);
        w.u32(1).bytes(b"0 g 0 G").u8(2).u8(1);
        w.u32(0).u32(0);
        w.u32(31).u8(1).bytes(b"[<00> <00>]");
        send(server, wire::SETTINGS, w.out);
        let mut w = Writer::default();
        w.u32(1).u8(1).u8(1).bytes(b"<< /A 1 >>").u8(0).bytes(b"");
        send(server, wire::OBJECT, w.out);
        let mut w = Writer::default();
        w.u32(2).u8(4).u32(1).bytes(b"").bytes(b"").u32(1);
        w.u32(65536).u32(65536).u32(0).u32(8);
        send(server, wire::OBJECT, w.out);
        let mut w = Writer::default();
        w.u32(3).u8(1).u8(0).u8(0).bytes(b"");
        send(server, wire::OBJECT, w.out);
        // res, page, contents for each page; the node at pages 1 and 7.
        let mut next = 4;
        for index in 0..8u32 {
            let resources = next;
            let page = next + 1;
            let contents = next + 2;
            next += 3;
            let node = if index % 6 == 0 {
                next += 1;
                Some(next - 1)
            } else {
                None
            };
            if index == 0 {
                next += 1; // the form's resources: 8
            }
            let mut w = Writer::default();
            w.u32(page).u8(7).u32(index + 1);
            send(server, wire::OBJECT, w.out);
            let mut w = Writer::default();
            w.u32(index).u32(65536).u32(65536).u8(1);
            w.u32(65536 * 100).u32(65536 * 100).u32(0).u32(0).bytes(b"").bytes(b"");
            if index == 0 {
                w.u32(2).u8(2).u32(0).u32(65536).u32(65536).u32(65536);
                w.u8(6).u32(0).u32(65536).u32(2).u32(1).u8(2).u32(0).u32(0).u32(65536).u32(65536);
            } else {
                w.u32(1).u8(2).u32(0).u32(65536).u32(65536).u32(65536);
            }
            w.u32(0);
            w.u32(resources).u32(contents);
            match node {
                Some(node) => w.u8(1).u32(node),
                None => w.u8(0),
            };
            send(server, wire::PAGE, w.out);
        }
        assert_eq!(next, 31);
    }

    #[test]
    fn job_numbers_are_kept_and_gaps_are_free() {
        let mut server = Server::new();
        numbered_job(&mut server);
        let mut w = Writer::default();
        w.u8(MODE_DOCUMENT).u32(0).u32(8).u8(0);
        let pdf = send(&mut server, wire::RENDER, w.out);
        let pdf = String::from_utf8_lossy(&pdf);
        assert_eq!(object_text(&pdf, 1), "1 0 obj\n<< /A 1 >>\n");
        assert!(object_text(&pdf, 5).contains("/Parent 7 0 R") && object_text(&pdf, 5).contains("/Resources 4 0 R /Contents 6 0 R"));
        assert!(object_text(&pdf, 4).contains("/XObject << /Fm1 2 0 R >>"));
        assert!(object_text(&pdf, 2).contains("/Resources 8 0 R"));
        assert!(object_text(&pdf, 25).contains("/Parent 27 0 R"));
        let leaf = object_text(&pdf, 7);
        assert!(leaf.contains("/Count 6 /Kids [5 0 R 10 0 R 13 0 R 16 0 R 19 0 R 22 0 R ]"), "{leaf}");
        let parent: usize = leaf.split("/Parent ").nth(1).unwrap().split(' ').next().unwrap().parse().unwrap();
        assert!(parent > 31);
        assert!(object_text(&pdf, parent).contains("/Count 8") && object_text(&pdf, parent).contains("/Kids [7 0 R 27 0 R ]"));
        assert!(pdf.contains(&format!("/Pages {parent} 0 R")));
        let xref = &pdf[pdf.rfind("\nxref\n").unwrap() + 1..];
        let entries: Vec<&str> = xref.lines().skip(2).take_while(|line| !line.starts_with("trailer")).collect();
        assert_eq!(entries[3], "0000000000 65535 f ");
        assert_eq!(entries[31], "0000000000 65535 f ");
        let free: Vec<usize> = entries.iter().enumerate().filter(|(_, entry)| entry.ends_with("f ")).map(|(n, _)| n).collect();
        assert_eq!(free, [0, 3, 31]);
        assert!(pdf.contains("/ID [<00> <00>]"));
    }

    #[test]
    fn a_range_whose_pages_share_one_leaf_has_it_as_root() {
        let mut server = Server::new();
        numbered_job(&mut server);
        let mut w = Writer::default();
        w.u8(MODE_DOCUMENT).u32(6).u32(8).u8(0);
        let pdf = send(&mut server, wire::RENDER, w.out);
        let pdf = String::from_utf8_lossy(&pdf);
        let root = object_text(&pdf, 27);
        assert!(root.contains("/Count 2") && !root.contains("/Parent"), "{root}");
        assert!(pdf.contains("/Pages 27 0 R"));
        assert!(!pdf.contains("\n7 0 obj\n"));
    }
}

#[cfg(test)]
mod expanded_vf_tests {
    use super::*;

    /// Two virtual fonts of three local fonts each, and room for four: the
    /// second FONT_EXPAND draws with the local fonts as they are.
    #[test]
    fn local_fonts_beyond_the_limit_stay_unexpanded() {
        let font = || Box::new(Font::from_parts([0; 4], 65536, 655_360, [None; 256], Vec::new(), [0; 256], [(0, 0); 256], Vec::new(), [0; 256]));
        let fonts: BTreeMap<u32, Box<Font>> = (1..=9).map(|id| (id, font())).collect();
        let vf = crate::vf::VirtualFont::from_vf(&[247, 202, 0, 0, 0, 0, 0, 0, 160, 0, 0, 248]).unwrap();
        let bases = vec![Some(1), None, Some(2)];
        let vfs = [(3, vf.clone(), bases.clone()), (4, vf, bases)];
        let expands = BTreeMap::from([(10, (3, 20)), (11, (3, 20)), (12, (4, 20)), (13, (1, 20))]);
        let all = ExpandedVfs::new(&fonts, &expands, &vfs, MAX_LOCAL_FONTS);
        assert_eq!((all.locals.len(), all.sent.as_slice()), (4, &[(10, 0), (11, 0), (12, 1)][..]));
        assert_eq!(all.fonts[1], (1, Some(vec![Some(2), None, Some(3)])));
        let few = ExpandedVfs::new(&fonts, &expands, &vfs, 4);
        assert_eq!((few.locals.len(), few.sent.as_slice()), (2, &[(10, 0), (11, 0), (12, 1)][..]));
        assert_eq!(few.fonts[1], (1, None));
    }
}
