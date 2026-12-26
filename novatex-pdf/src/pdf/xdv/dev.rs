// SPDX-License-Identifier: GPL-2.0-or-later
//
// Ported to Rust from parts of these files, and changed:
//   dvipdfmx, pdfdev.c:
//     Copyright (C) 2002-2021 by Jin-Hwan Cho and Shunsaku Hirata, the dvipdfmx project team.
//     Copyright (C) 1998, 1999 by Mark A. Wicks <mwicks@kettering.edu>
//   dvipdfmx, numbers.c:
//     Copyright (C) 2002-2020 by Jin-Hwan Cho and Shunsaku Hirata, the dvipdfmx project team.
//     Copyright (C) 1998, 1999 by Mark A. Wicks <mwicks@kettering.edu>
// Changed by TeXNova between 2026-12-17 and 2026-12-24.
//! pdfdev.c: page content for text, rules and the graphics state.
//! Positions are 32-bit, as there; sums that leave that range, which no
//! page TeX ships has, stay at its end.

use super::obj::{dtoa, escape_string};

const DEV_PRECISION_MAX: u32 = 8;
const PDF_LINE_THICKNESS_MAX: f64 = 5.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Motion {
    Graphics,
    Text,
    String,
}

/// TEXT_WMODE_HH and friends.
const WMODE_HH: i32 = 0;
const WMODE_HV: i32 = 1;
const WMODE_VH: i32 = 4;
const WMODE_VV: i32 = 5;
const WMODE_HD: i32 = 3;
const WMODE_VD: i32 = 7;

fn angle_changes(m1: i32, m2: i32) -> bool {
    (m1 - m2).abs() % 5 != 0
}

fn rotate_text(m: i32) -> bool {
    m != WMODE_HH && m != WMODE_VV
}

/// struct dev_font.
#[derive(Clone, Debug)]
pub(crate) struct DevFont {
    pub short_name: String,
    /// The PDF font (index in the document's font list).
    pub font_id: usize,
    pub sptsize: i32,
    pub composite: bool,
    pub wmode: bool,
    pub extend: f64,
    pub slant: f64,
    pub bold: f64,
    pub used_on_this_page: bool,
}

#[derive(Clone, Debug)]
struct TextState {
    font_id: i32,
    offset: i32,
    ref_x: i32,
    ref_y: i32,
    slant: f64,
    extend: f64,
    rotate: i32,
    bold_param: f64,
    dir_mode: i32,
    force_reset: bool,
    is_mb: bool,
}

/// struct pdf_dev and the page content it writes.
/// Content and state around a form that is being written.
pub(crate) struct Outer {
    ts: TextState,
    content: Vec<u8>,
    page_fonts: Vec<usize>,
    gs_depth: usize,
    used: Vec<bool>,
}

pub(crate) struct Device {
    pub dvi2pts: f64,
    min_bp_val: i32,
    pub precision: u32,
    motion: Motion,
    ts: TextState,
    pub fonts: Vec<DevFont>,
    /// The current page's content.
    pub content: Vec<u8>,
    /// Fonts that entered the current page's resources, in order.
    pub page_fonts: Vec<usize>,
    /// q/Q depth (the gstate stack holds the initial state at the bottom).
    pub gs_depth: usize,
    pub autorotate: bool,
}

fn round_at(value: f64, prec: u32) -> f64 {
    let acc = 10f64.powi(-(prec as i32));
    (value / acc + 0.5).floor() * acc
}

impl Device {
    /// pdf_init_device.
    pub fn new(dvi2pts: f64, precision: u32) -> Self {
        let precision = precision.min(DEV_PRECISION_MAX);
        let min_bp_val = ((1.0 / (10f64.powi(precision as i32) * dvi2pts)) / 1.0 + 0.5).floor().abs() as i32;
        Self {
            dvi2pts,
            min_bp_val,
            precision,
            motion: Motion::Graphics,
            ts: TextState {
                font_id: -1,
                offset: 0,
                ref_x: 0,
                ref_y: 0,
                slant: 0.0,
                extend: 0.0,
                rotate: 0,
                bold_param: 0.0,
                dir_mode: 0,
                force_reset: false,
                is_mb: false,
            },
            fonts: Vec::new(),
            content: Vec::new(),
            page_fonts: Vec::new(),
            gs_depth: 1,
            autorotate: true,
        }
    }

    fn out(&mut self, bytes: &[u8]) {
        self.content.extend_from_slice(bytes);
    }

    /// dev_sprint_bp: the value in bp and the rounding error in DVI units.
    fn sprint_bp(&self, buf: &mut Vec<u8>, value: i32) -> i32 {
        let bp = f64::from(value) * self.dvi2pts;
        let error = bp - round_at(bp, self.precision);
        dtoa(bp, self.precision, buf);
        (error / self.dvi2pts).round() as i32
    }

    /// pdf_dev_sprint_matrix.
    pub fn sprint_matrix(&self, buf: &mut Vec<u8>, m: &[f64; 6]) {
        let prec2 = (self.precision + 2).min(DEV_PRECISION_MAX);
        let prec0 = self.precision.max(2);
        for (i, &value) in m.iter().enumerate() {
            if i > 0 {
                buf.push(b' ');
            }
            dtoa(value, if i < 4 { prec2 } else { prec0 }, buf);
        }
    }

    /// pdf_dev_sprint_coord etc.: a length at the device precision.
    pub fn sprint_length(&self, buf: &mut Vec<u8>, value: f64) {
        dtoa(value, self.precision, buf);
    }

    fn set_text_matrix(&mut self, xpos: i32, ypos: i32, slant: f64, extend: f64, rotate: i32) {
        let (a, b, c, d) = match rotate {
            WMODE_VH => (slant, 1.0, -extend, 0.0),
            WMODE_HV => (0.0, -extend, 1.0, -slant),
            WMODE_VV => (1.0, -slant, 0.0, extend),
            WMODE_HD => (0.0, extend, -1.0, slant),
            WMODE_VD => (-1.0, slant, 0.0, -extend),
            _ => (extend, 0.0, slant, 1.0),
        };
        let m = [a, b, c, d, f64::from(xpos) * self.dvi2pts, f64::from(ypos) * self.dvi2pts];
        let mut buf = vec![b' '];
        self.sprint_matrix(&mut buf, &m);
        buf.extend_from_slice(b" Tm");
        self.out(&buf);
        self.ts.ref_x = xpos;
        self.ts.ref_y = ypos;
        self.ts.slant = slant;
        self.ts.extend = extend;
        self.ts.rotate = rotate;
    }

    fn reset_text_state(&mut self) {
        self.out(b" BT");
        if self.ts.force_reset || self.ts.slant != 0.0 || self.ts.extend != 1.0 || rotate_text(self.ts.rotate) {
            let (slant, extend, rotate) = (self.ts.slant, self.ts.extend, self.ts.rotate);
            self.set_text_matrix(0, 0, slant, extend, rotate);
        }
        self.ts.ref_x = 0;
        self.ts.ref_y = 0;
        self.ts.offset = 0;
        self.ts.force_reset = false;
    }

    fn text_mode(&mut self) {
        match self.motion {
            Motion::Text => {}
            Motion::String => {
                let close: &[u8] = if self.ts.is_mb { b">]TJ" } else { b")]TJ" };
                self.out(close);
            }
            Motion::Graphics => self.reset_text_state(),
        }
        self.motion = Motion::Text;
        self.ts.offset = 0;
    }

    /// Ends a string being shown, staying in the text object.
    pub fn end_string(&mut self) {
        if self.motion == Motion::String {
            self.text_mode();
        }
    }

    /// pdf_dev_graphics_mode.
    pub fn graphics_mode(&mut self) {
        match self.motion {
            Motion::Graphics => {}
            Motion::String | Motion::Text => {
                if self.motion == Motion::String {
                    let close: &[u8] = if self.ts.is_mb { b">]TJ" } else { b")]TJ" };
                    self.out(close);
                }
                if self.ts.bold_param != 0.0 {
                    self.out(b" 0 Tr");
                    self.ts.bold_param = 0.0;
                }
                self.out(b" ET");
                self.ts.force_reset = false;
                self.ts.font_id = -1;
            }
        }
        self.motion = Motion::Graphics;
    }

    fn start_string(&mut self, xpos: i32, ypos: i32, slant: f64, extend: f64, rotate: i32) {
        let delx = xpos.saturating_sub(self.ts.ref_x);
        let dely = ypos.saturating_sub(self.ts.ref_y);
        let mut buf = Vec::new();
        let (error_delx, error_dely);
        match rotate {
            WMODE_VH => {
                let desired_delx = dely;
                let desired_dely = (-(f64::from(delx) - f64::from(dely) * slant) / extend) as i32;
                buf.push(b' ');
                let ey = self.sprint_bp(&mut buf, desired_delx);
                buf.push(b' ');
                let ex = self.sprint_bp(&mut buf, desired_dely);
                error_dely = ey;
                error_delx = -ex;
            }
            WMODE_HV => {
                let desired_delx = (-(f64::from(dely) + f64::from(delx) * slant) / extend) as i32;
                let desired_dely = delx;
                buf.push(b' ');
                let ey = self.sprint_bp(&mut buf, desired_delx);
                buf.push(b' ');
                let ex = self.sprint_bp(&mut buf, desired_dely);
                error_dely = -ey;
                error_delx = ex;
            }
            WMODE_VV => {
                let desired_delx = delx;
                let desired_dely = ((f64::from(dely) + f64::from(delx) * slant) / extend) as i32;
                buf.push(b' ');
                error_delx = self.sprint_bp(&mut buf, desired_delx);
                buf.push(b' ');
                error_dely = self.sprint_bp(&mut buf, desired_dely);
            }
            WMODE_HD => {
                let desired_delx = ((-(f64::from(dely) + f64::from(delx) * slant) / extend) as i32).saturating_neg();
                let desired_dely = delx.saturating_neg();
                buf.push(b' ');
                let ey = self.sprint_bp(&mut buf, desired_delx);
                buf.push(b' ');
                let ex = self.sprint_bp(&mut buf, desired_dely);
                error_delx = -ex;
                error_dely = -ey;
            }
            WMODE_VD => {
                let desired_delx = delx.saturating_neg();
                let desired_dely = (((f64::from(dely) + f64::from(delx) * slant) / extend) as i32).saturating_neg();
                buf.push(b' ');
                let ex = self.sprint_bp(&mut buf, desired_delx);
                buf.push(b' ');
                let ey = self.sprint_bp(&mut buf, desired_dely);
                error_delx = -ex;
                error_dely = -ey;
            }
            _ => {
                let desired_delx = ((f64::from(delx) - f64::from(dely) * slant) / extend) as i32;
                let desired_dely = dely;
                buf.push(b' ');
                error_delx = self.sprint_bp(&mut buf, desired_delx);
                buf.push(b' ');
                error_dely = self.sprint_bp(&mut buf, desired_dely);
            }
        }
        self.out(&buf);
        let open: &[u8] = if self.ts.is_mb { b" Td[<" } else { b" Td[(" };
        self.out(open);
        self.ts.ref_x = xpos.saturating_sub(error_delx);
        self.ts.ref_y = ypos.saturating_sub(error_dely);
        self.ts.offset = 0;
    }

    fn string_mode(&mut self, xpos: i32, ypos: i32, slant: f64, extend: f64, rotate: i32) {
        match self.motion {
            Motion::String => {}
            Motion::Graphics | Motion::Text => {
                if self.motion == Motion::Graphics {
                    self.reset_text_state();
                }
                if self.ts.force_reset {
                    self.set_text_matrix(xpos, ypos, slant, extend, rotate);
                    let open: &[u8] = if self.ts.is_mb { b"[<" } else { b"[(" };
                    self.out(open);
                    self.ts.force_reset = false;
                } else {
                    self.start_string(xpos, ypos, slant, extend, rotate);
                }
            }
        }
        self.motion = Motion::String;
    }

    /// pdf_dev_set_font.
    fn set_font(&mut self, font_id: usize) {
        self.text_mode();
        let font = self.fonts[font_id].clone();
        self.ts.is_mb = font.composite;
        let vert_font = i32::from(font.wmode);
        let vert_dir = if self.autorotate { self.ts.dir_mode } else { vert_font };
        let text_rotate = (vert_font << 2) | vert_dir;
        if font.slant != self.ts.slant || font.extend != self.ts.extend || angle_changes(text_rotate, self.ts.rotate) {
            self.ts.force_reset = true;
        }
        self.ts.slant = font.slant;
        self.ts.extend = font.extend;
        self.ts.rotate = text_rotate;
        if !font.used_on_this_page {
            self.page_fonts.push(font_id);
            self.fonts[font_id].used_on_this_page = true;
        }
        let scale = f64::from(font.sptsize) * self.dvi2pts;
        let mut buf = format!(" /{} ", font.short_name).into_bytes();
        dtoa(scale, (self.precision + 1).min(DEV_PRECISION_MAX), &mut buf);
        buf.extend_from_slice(b" Tf");
        self.out(&buf);
        if font.bold > 0.0 || font.bold != self.ts.bold_param {
            if font.bold <= 0.0 {
                self.out(b" 0 Tr");
            } else {
                let text = format!(" 2 Tr {:.6} w", font.bold);
                self.out(text.as_bytes());
            }
        }
        self.ts.bold_param = font.bold;
        self.ts.font_id = font_id as i32;
    }

    /// pdf_dev_set_string: `string` is already the code bytes of the
    /// PDF font (CMap-decoded for a composite font).
    pub fn set_string(&mut self, xpos: i32, ypos: i32, string: &[u8], width: i32, font_id: usize) {
        if font_id as i32 != self.ts.font_id {
            self.set_font(font_id);
        }
        let font = &self.fonts[font_id];
        let (extend, sptsize, wmode, slant) = (font.extend, font.sptsize, font.wmode, font.slant);
        let text_xorigin = self.ts.ref_x;
        let text_yorigin = self.ts.ref_y;
        let (delh, delv) = match self.ts.dir_mode {
            0 => (text_xorigin.saturating_add(self.ts.offset).saturating_sub(xpos), ypos.saturating_sub(text_yorigin)),
            1 => (ypos.saturating_sub(text_yorigin).saturating_add(self.ts.offset), xpos.saturating_sub(text_xorigin)),
            _ => (ypos.saturating_add(text_yorigin).saturating_add(self.ts.offset), xpos.saturating_add(text_xorigin)),
        };
        let word_space_max = (3.0 * extend * f64::from(sptsize)) as i32;
        let kern;
        if self.ts.force_reset || delv.saturating_abs() > self.min_bp_val || delh.saturating_abs() > word_space_max {
            self.text_mode();
            kern = 0;
        } else {
            kern = (1000.0 / extend * f64::from(delh) / f64::from(sptsize)) as i32;
        }
        let mut buf = Vec::new();
        if self.motion != Motion::String {
            let rotate = self.ts.rotate;
            self.string_mode(xpos, ypos, slant, extend, rotate);
        } else if kern != 0 {
            self.ts.offset = self.ts.offset.saturating_sub((f64::from(kern) * extend * (f64::from(sptsize) / 1000.0)) as i32);
            buf.push(if self.ts.is_mb { b'>' } else { b')' });
            let value = if wmode { kern.saturating_neg() } else { kern };
            buf.extend_from_slice(value.to_string().as_bytes());
            buf.push(if self.ts.is_mb { b'<' } else { b'(' });
        }
        if self.ts.is_mb {
            for &byte in string {
                buf.extend_from_slice(format!("{byte:02x}").as_bytes());
            }
        } else {
            escape_string(string, &mut buf);
        }
        self.out(&buf);
        self.ts.offset = self.ts.offset.saturating_add(width);
    }

    /// pdf_dev_reset_fonts.
    pub fn reset_fonts(&mut self, newpage: bool) {
        for font in &mut self.fonts {
            font.used_on_this_page = false;
        }
        self.ts.font_id = -1;
        self.ts.slant = 0.0;
        self.ts.extend = 1.0;
        self.ts.rotate = WMODE_HH;
        if newpage {
            self.ts.bold_param = 0.0;
        }
        self.ts.is_mb = false;
    }

    /// The fonts a grestore forgets (pdf_dev_reset_fonts(0) without
    /// clearing the page's resource list).
    fn forget_font(&mut self) {
        self.ts.font_id = -1;
        self.ts.slant = 0.0;
        self.ts.extend = 1.0;
        self.ts.rotate = WMODE_HH;
        self.ts.is_mb = false;
    }

    /// pdf_dev_gsave.
    pub fn gsave(&mut self) {
        self.gs_depth += 1;
        self.out(b" q");
    }

    /// pdf_dev_grestore.
    pub fn grestore(&mut self) {
        if self.gs_depth <= 1 {
            return;
        }
        self.gs_depth -= 1;
        self.out(b" Q");
        // pdf_dev_reset_fonts(0) also clears used_on_this_page, so the next
        // Tf re-adds the font to the page's resources (a no-op there).
        for font in &mut self.fonts {
            font.used_on_this_page = false;
        }
        self.forget_font();
    }

    /// pdf_dev_concat (without the inverse path bookkeeping).
    pub fn concat(&mut self, m: &[f64; 6]) {
        const EPS: f64 = 1.0e-7;
        if (m[0] * m[3] - m[1] * m[2]).abs() < EPS {
            return;
        }
        if (m[0] - 1.0).abs() > EPS || m[1].abs() > EPS || m[2].abs() > EPS || (m[3] - 1.0).abs() > EPS || m[4].abs() > EPS || m[5].abs() > EPS {
            let mut buf = vec![b' '];
            sprint_matrix_plain(&mut buf, m);
            buf.extend_from_slice(b" cm");
            self.out(&buf);
        }
    }

    /// Raw content from a special (pdf_doc_add_page_content).
    pub fn raw(&mut self, bytes: &[u8]) {
        self.out(bytes);
    }

    /// pdf_dev_bop: the page's opening q, its translation and color.
    pub fn bop(&mut self, m: &[f64; 6], colors: &[u8]) {
        self.graphics_mode();
        self.ts.force_reset = false;
        self.gs_depth = 1;
        self.gsave();
        self.concat(m);
        self.reset_fonts(true);
        self.page_fonts.clear();
        self.out(colors);
    }

    /// Starts a form's content; what is around it waits in what this
    /// returns.
    pub fn begin_form(&mut self) -> Outer {
        self.graphics_mode();
        let outer = Outer {
            ts: self.ts.clone(),
            content: std::mem::take(&mut self.content),
            page_fonts: std::mem::take(&mut self.page_fonts),
            gs_depth: std::mem::replace(&mut self.gs_depth, 1),
            used: self.fonts.iter().map(|font| font.used_on_this_page).collect(),
        };
        self.ts.force_reset = false;
        self.reset_fonts(true);
        outer
    }

    /// Ends it: its content and fonts.
    pub fn end_form(&mut self, outer: Outer) -> (Vec<u8>, Vec<usize>) {
        self.graphics_mode();
        while self.gs_depth > 1 {
            self.grestore();
        }
        self.ts = outer.ts;
        self.gs_depth = outer.gs_depth;
        for (index, font) in self.fonts.iter_mut().enumerate() {
            font.used_on_this_page = outer.used.get(index).copied().unwrap_or(false);
        }
        (std::mem::replace(&mut self.content, outer.content), std::mem::replace(&mut self.page_fonts, outer.page_fonts))
    }

    /// pdf_dev_eop.
    pub fn eop(&mut self) {
        self.graphics_mode();
        if self.gs_depth != 2 {
            while self.gs_depth > 1 {
                self.grestore();
            }
        } else {
            self.grestore();
        }
    }

    fn sprint_line(&self, buf: &mut Vec<u8>, width: i32, p0: (i32, i32), p1: (i32, i32)) {
        dtoa(f64::from(width) * self.dvi2pts, (self.precision + 1).min(DEV_PRECISION_MAX), buf);
        buf.extend_from_slice(b" w ");
        self.sprint_bp(buf, p0.0);
        buf.push(b' ');
        self.sprint_bp(buf, p0.1);
        buf.extend_from_slice(b" m ");
        self.sprint_bp(buf, p1.0);
        buf.push(b' ');
        self.sprint_bp(buf, p1.1);
        buf.extend_from_slice(b" l S");
    }

    /// pdf_dev_set_rule.
    pub fn set_rule(&mut self, xpos: i32, ypos: i32, width: i32, height: i32) {
        self.graphics_mode();
        let mut buf = b" q ".to_vec();
        let width_in_bp = f64::from(width.min(height)) * self.dvi2pts;
        if !(0.0..=PDF_LINE_THICKNESS_MAX).contains(&width_in_bp) {
            for value in [xpos, ypos, width, height] {
                if buf.len() > 3 {
                    buf.push(b' ');
                }
                dtoa(self.dvi2pts * f64::from(value), self.precision, &mut buf);
            }
            buf.extend_from_slice(b" re f");
        } else if width > height {
            self.sprint_line(&mut buf, height, (xpos, ypos.saturating_add(height / 2)), (xpos.saturating_add(width), ypos.saturating_add(height / 2)));
        } else {
            self.sprint_line(&mut buf, width, (xpos.saturating_add(width / 2), ypos), (xpos.saturating_add(width / 2), ypos.saturating_add(height)));
        }
        buf.extend_from_slice(b" Q");
        self.out(&buf);
    }

    pub fn set_dir_mode(&mut self, mode: i32) {
        self.ts.dir_mode = mode;
    }
}

/// pdf_sprint_matrix as pdfdraw's pdf_dev_concat calls it.
fn sprint_matrix_plain(buf: &mut Vec<u8>, m: &[f64; 6]) {
    // The device precision is 3 for every caller here; pdf_sprint_matrix
    // uses the current device's.
    let prec2 = 5;
    let prec0 = 3;
    for (i, &value) in m.iter().enumerate() {
        if i > 0 {
            buf.push(b' ');
        }
        dtoa(value, if i < 4 { prec2 } else { prec0 }, buf);
    }
}

/// sqxfw (numbers.c): a scaled size times a fix_word.
pub(crate) fn sqxfw(sq: i32, fw: i32) -> i32 {
    let negative = (sq < 0) != (fw < 0);
    let (sq, fw) = (sq.unsigned_abs(), fw.unsigned_abs());
    let a = sq >> 16;
    let b = sq & 0xffff;
    let c = fw >> 16;
    let d = fw & 0xffff;
    let (ad, bd, bc, ac) = (a.wrapping_mul(d), b.wrapping_mul(d), b.wrapping_mul(c), a.wrapping_mul(c));
    let e = bd >> 16;
    let f = ad >> 16;
    let g = ad & 0xffff;
    let h = bc >> 16;
    let i = bc & 0xffff;
    let j = ac >> 16;
    let k = ac & 0xffff;
    let mut result = (e.wrapping_add(g).wrapping_add(i).wrapping_add(1 << 3) >> 4) as i32;
    result = result.wrapping_add(((f + h + k) << 12) as i32);
    result = result.wrapping_add((j << 28) as i32);
    if negative {
        result.wrapping_neg()
    } else {
        result
    }
}
