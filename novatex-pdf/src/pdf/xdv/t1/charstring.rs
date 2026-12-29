// SPDX-License-Identifier: GPL-2.0-or-later
//
// Ported to Rust from parts of these files, and changed:
//   dvipdfmx, t1_char.c:
//     Copyright (C) 2002-2020 by Jin-Hwan Cho and Shunsaku Hirata, the dvipdfmx project team.
//     Copyright (C) 1998, 1999 by Mark A. Wicks <mwicks@kettering.edu>
// Changed by TeXNova between 2026-12-17 and 2026-12-18.
//! t1_char.c: Type 1 charstrings to Type 2 (hints, hint replacement,
//! counter control, flex, seac), and their metrics.

const CS_STACK_ERROR: i32 = -2;
const CS_PARSE_ERROR: i32 = -1;
const CS_PARSE_OK: i32 = 0;
const CS_SUBR_RETURN: i32 = 2;
const CS_CHAR_END: i32 = 3;

const T1_CS_PHASE_INIT: i32 = 0;
const T1_CS_PHASE_PATH: i32 = 2;
const T1_CS_PHASE_FLEX: i32 = 3;

const CS_STEM_ZONE_MAX: usize = 96;
const CS_STEM_GROUP_MAX: usize = CS_STEM_ZONE_MAX;
const CS_ARG_STACK_MAX: usize = 48;
const PS_ARG_STACK_MAX: usize = CS_STEM_ZONE_MAX * 2 + 2;
const CS_SUBR_NEST_MAX: i32 = 10;

const HSTEM: i32 = 0;
const VSTEM: i32 = 1;

const T1_CS_FLAG_USE_HINTMASK: i32 = 1 << 0;
const T1_CS_FLAG_USE_CNTRMASK: i32 = 1 << 1;
const T1_CS_FLAG_USE_SEAC: i32 = 1 << 2;

const CS_HINT_DECL: i32 = -1;
const CS_FLEX_CTRL: i32 = -2;

const CS_HSTEM: u8 = 1;
const CS_VSTEM: u8 = 3;
const CS_VMOVETO: i32 = 4;
const CS_RLINETO: i32 = 5;
const CS_HLINETO: i32 = 6;
const CS_VLINETO: i32 = 7;
const CS_RRCURVETO: i32 = 8;
const CS_CLOSEPATH: u8 = 9;
const CS_CALLSUBR: u8 = 10;
const CS_RETURN: u8 = 11;
const CS_ESCAPE: u8 = 12;
const CS_HSBW: u8 = 13;
const CS_ENDCHAR: u8 = 14;
const CS_HSTEMHM: u8 = 18;
const CS_HINTMASK: u8 = 19;
const CS_CNTRMASK: i32 = 20;
const CS_RMOVETO: i32 = 21;
const CS_HMOVETO: i32 = 22;
const CS_VSTEMHM: u8 = 23;
const CS_RCURVELINE: i32 = 24;
const CS_RLINECURVE: i32 = 25;
const CS_CALLGSUBR: i32 = 29;
const CS_VHCURVETO: i32 = 30;
const CS_HVCURVETO: i32 = 31;

const CS_DOTSECTION: u8 = 0;
const CS_VSTEM3: u8 = 1;
const CS_HSTEM3: u8 = 2;
const CS_SEAC: u8 = 6;
const CS_SBW: u8 = 7;
const CS_DIV: u8 = 12;
const CS_CALLOTHERSUBR: u8 = 16;
const CS_POP: u8 = 17;
const CS_SETCURRENTPOINT: u8 = 33;
const CS_HFLEX: i32 = 34;
const CS_FLEX: i32 = 35;
const CS_HFLEX1: i32 = 36;

/// IS_PATH_OPERATOR.
fn is_path_operator(o: i32) -> bool {
    (CS_VMOVETO..=i32::from(CS_CLOSEPATH)).contains(&o)
        || ((CS_RMOVETO..=CS_HVCURVETO).contains(&o) && o != i32::from(CS_VSTEMHM) && o != CS_CALLGSUBR && o != 28)
}

/// t1_cpath.
#[derive(Clone, Debug)]
struct Cpath {
    typ: i32,
    args: Vec<f64>,
}

/// t1_stem.
#[derive(Clone, Copy, Debug)]
struct Stem {
    id: i32,
    dir: i32,
    pos: f64,
    del: f64,
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct BBox {
    pub llx: f64,
    pub lly: f64,
    pub urx: f64,
    pub ury: f64,
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Seac {
    pub adx: f64,
    pub ady: f64,
    pub bchar: u8,
    pub achar: u8,
}

/// t1_ginfo.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct GInfo {
    pub wx: f64,
    pub wy: f64,
    pub bbox: BBox,
    pub use_seac: bool,
    pub seac: Seac,
}

/// t1_chardesc plus the C file's static parser state.
struct Machine<'a> {
    flags: i32,
    sbx: f64,
    sby: f64,
    wx: f64,
    wy: f64,
    bbox: BBox,
    seac: Seac,
    stems: Vec<Stem>,
    charpath: Vec<Cpath>,
    status: i32,
    phase: i32,
    nest: i32,
    cs_stack: [f64; CS_ARG_STACK_MAX + 1],
    cs_top: usize,
    ps_stack: [f64; PS_ARG_STACK_MAX],
    ps_top: usize,
    subrs: Option<&'a [Vec<u8>]>,
}

impl<'a> Machine<'a> {
    /// init_charpath + RESET_STATE + CLEARSTACK.
    fn new(subrs: Option<&'a [Vec<u8>]>) -> Self {
        Machine {
            flags: 0,
            sbx: 0.0,
            sby: 0.0,
            wx: 0.0,
            wy: 0.0,
            bbox: BBox::default(),
            seac: Seac::default(),
            stems: Vec::new(),
            charpath: Vec::new(),
            status: CS_PARSE_OK,
            phase: T1_CS_PHASE_INIT,
            nest: 0,
            cs_stack: [0.0; CS_ARG_STACK_MAX + 1],
            cs_top: 0,
            ps_stack: [0.0; PS_ARG_STACK_MAX],
            ps_top: 0,
            subrs,
        }
    }

    /// add_stem: the stem's id, -1 when the zone table is full.
    fn add_stem(&mut self, mut pos: f64, del: f64, dir: i32) -> i32 {
        pos += if dir == HSTEM { self.sby } else { self.sbx };
        if let Some(stem) = self.stems.iter().find(|s| s.dir == dir && s.pos == pos && s.del == del) {
            return stem.id;
        }
        if self.stems.len() == CS_STEM_ZONE_MAX {
            return -1;
        }
        let id = self.stems.len() as i32;
        self.stems.push(Stem { id, dir, pos, del });
        id
    }

    /// get_stem: the index of the stem with `id` (-1 if none).
    fn get_stem(&self, id: i32) -> i32 {
        self.stems.iter().position(|s| s.id == id).map_or(-1, |i| i as i32)
    }

    /// add_charpath.
    fn add_charpath(&mut self, typ: i32, args: &[f64]) {
        self.charpath.push(Cpath { typ, args: args.to_vec() });
        if typ >= 0 && self.phase != T1_CS_PHASE_FLEX && is_path_operator(typ) {
            self.phase = T1_CS_PHASE_PATH;
        }
    }

    /// ADD_PATH: the top `n` operands.
    fn add_path(&mut self, typ: i32, n: usize) {
        let args: Vec<f64> = self.cs_stack[self.cs_top - n..self.cs_top].to_vec();
        self.add_charpath(typ, &args);
    }

    fn pop(&mut self) -> f64 {
        self.cs_top -= 1;
        self.cs_stack[self.cs_top]
    }

    /// do_operator1.
    fn do_operator1(&mut self, data: &[u8], pos: &mut usize) -> Result<(), String> {
        let mut op = data[*pos];
        *pos += 1;
        macro_rules! checkstack {
            ($n:expr) => {
                if self.cs_top < $n {
                    self.status = CS_STACK_ERROR;
                    return Ok(());
                }
            };
        }
        match op {
            CS_CLOSEPATH => self.cs_top = 0,
            CS_HSBW => {
                checkstack!(2);
                self.wx = self.pop();
                self.wy = 0.0;
                self.sbx = self.pop();
                self.sby = 0.0;
                self.cs_top = 0;
            }
            CS_HSTEM | CS_VSTEM => {
                checkstack!(2);
                let stem_id = self.add_stem(
                    self.cs_stack[self.cs_top - 2],
                    self.cs_stack[self.cs_top - 1],
                    if op == CS_HSTEM { HSTEM } else { VSTEM },
                );
                if stem_id < 0 {
                    self.status = CS_PARSE_ERROR;
                    return Ok(());
                }
                self.cs_stack[self.cs_top] = f64::from(stem_id);
                self.cs_top += 1;
                self.add_path(CS_HINT_DECL, 1);
                self.cs_top = 0;
            }
            o if i32::from(o) == CS_RMOVETO => {
                checkstack!(2);
                if self.phase < T1_CS_PHASE_PATH {
                    self.cs_stack[self.cs_top - 2] += self.sbx;
                    self.cs_stack[self.cs_top - 1] += self.sby;
                }
                self.add_path(CS_RMOVETO, 2);
                self.cs_top = 0;
            }
            o if i32::from(o) == CS_HMOVETO || i32::from(o) == CS_VMOVETO => {
                checkstack!(1);
                let mut argn = 1;
                if self.phase < T1_CS_PHASE_PATH {
                    if i32::from(op) == CS_HMOVETO {
                        self.cs_stack[self.cs_top - 1] += self.sbx;
                        if self.sby != 0.0 {
                            self.cs_stack[self.cs_top] = self.sby;
                            self.cs_top += 1;
                            argn = 2;
                            op = CS_RMOVETO as u8;
                        }
                    } else {
                        self.cs_stack[self.cs_top - 1] += self.sby;
                        if self.sbx != 0.0 {
                            self.cs_stack[self.cs_top] = self.cs_stack[self.cs_top - 1];
                            self.cs_stack[self.cs_top - 1] = self.sbx;
                            self.cs_top += 1;
                            argn = 2;
                            op = CS_RMOVETO as u8;
                        }
                    }
                }
                self.add_path(i32::from(op), argn);
                self.cs_top = 0;
            }
            CS_ENDCHAR => {
                self.status = CS_CHAR_END;
                self.cs_top = 0;
            }
            o if i32::from(o) == CS_RLINETO => {
                checkstack!(2);
                self.add_path(CS_RLINETO, 2);
                self.cs_top = 0;
            }
            o if i32::from(o) == CS_HLINETO || i32::from(o) == CS_VLINETO => {
                checkstack!(1);
                self.add_path(i32::from(o), 1);
                self.cs_top = 0;
            }
            o if i32::from(o) == CS_RRCURVETO => {
                checkstack!(6);
                self.add_path(CS_RRCURVETO, 6);
                self.cs_top = 0;
            }
            o if i32::from(o) == CS_VHCURVETO || i32::from(o) == CS_HVCURVETO => {
                checkstack!(4);
                self.add_path(i32::from(o), 4);
                self.cs_top = 0;
            }
            CS_RETURN => {}
            CS_CALLSUBR => return Err("Unexpected callsubr.".into()),
            _ => self.status = CS_PARSE_ERROR, // Unknown charstring operator
        }
        Ok(())
    }

    /// do_othersubr0: six CS_FLEX_CTRL points become one flex.
    fn do_othersubr0(&mut self) {
        if self.ps_top < 1 {
            self.status = CS_PARSE_ERROR;
            return;
        }
        let Some(first) = self.charpath.iter().position(|p| p.typ == CS_FLEX_CTRL) else {
            // The C dereferences NULL here.
            self.status = CS_PARSE_ERROR;
            return;
        };
        let mut flex = self.charpath[first].clone();
        flex.args.resize(13, 0.0);
        for i in 1..7 {
            match self.charpath.get(first + i) {
                Some(cur) if cur.typ == CS_FLEX_CTRL && cur.args.len() == 2 => {
                    if i == 1 {
                        flex.args[0] += cur.args[0];
                        flex.args[1] += cur.args[1];
                    } else {
                        flex.args[2 * i - 2] = cur.args[0];
                        flex.args[2 * i - 1] = cur.args[1];
                    }
                }
                _ => {
                    self.status = CS_PARSE_ERROR;
                    return;
                }
            }
        }
        if self.charpath.len() != first + 7 {
            self.status = CS_PARSE_ERROR;
            return;
        }
        flex.typ = CS_FLEX;
        self.ps_top -= 1;
        flex.args[12] = self.ps_stack[self.ps_top];
        self.charpath.truncate(first);
        self.charpath.push(flex);
        self.phase = T1_CS_PHASE_PATH;
    }

    /// do_othersubr2: mark a flex control point.
    fn do_othersubr2(&mut self) {
        if self.phase != T1_CS_PHASE_FLEX || self.charpath.is_empty() {
            self.status = CS_PARSE_ERROR;
            return;
        }
        let last = self.charpath.last_mut().expect("non-empty");
        match last.typ {
            CS_RMOVETO => {}
            CS_HMOVETO => {
                last.args.resize(2, 0.0);
                last.args[1] = 0.0;
            }
            CS_VMOVETO => {
                last.args.resize(2, 0.0);
                last.args[1] = last.args[0];
                last.args[0] = 0.0;
            }
            _ => {
                self.status = CS_PARSE_ERROR;
                return;
            }
        }
        last.typ = CS_FLEX_CTRL;
    }

    /// do_othersubr13: counter control groups.
    fn do_othersubr13(&mut self) {
        if self.phase != T1_CS_PHASE_INIT {
            self.status = CS_PARSE_ERROR;
            return;
        }
        // H and V groups share the group table: group n holds the
        // horizontal stems of group n followed by its vertical stems.
        let mut groups: Vec<Vec<f64>> = vec![Vec::new(); CS_STEM_GROUP_MAX];
        let mut num_hgroups = 0;
        for dir in [HSTEM, VSTEM] {
            if self.ps_top < 1 {
                self.status = CS_STACK_ERROR;
                return;
            }
            self.ps_top -= 1;
            let num_groups = self.ps_stack[self.ps_top] as i32;
            if num_groups < 0 || num_groups as usize > CS_STEM_GROUP_MAX {
                self.status = CS_PARSE_ERROR;
                return;
            }
            let num_groups = num_groups as usize;
            let mut n = 0;
            let mut pos = 0.0;
            while self.ps_top >= 2 && n < num_groups {
                self.ps_top -= 1;
                pos += self.ps_stack[self.ps_top];
                self.ps_top -= 1;
                let del = self.ps_stack[self.ps_top];
                let stem_id = self.add_stem(
                    if del < 0.0 { pos + del } else { pos },
                    if del < 0.0 { -del } else { del },
                    dir,
                );
                groups[n].push(f64::from(stem_id));
                pos += del;
                if del < 0.0 {
                    pos = 0.0;
                    n += 1;
                }
            }
            if n != num_groups {
                self.status = CS_STACK_ERROR;
                return;
            }
            if dir == HSTEM {
                num_hgroups = num_groups;
            } else {
                for group in groups.iter().take(num_hgroups.max(num_groups)) {
                    self.add_charpath(CS_CNTRMASK, group);
                }
            }
        }
        self.flags |= T1_CS_FLAG_USE_CNTRMASK;
    }

    /// do_callothersubr.
    fn do_callothersubr(&mut self) -> Result<(), String> {
        if self.cs_top < 2 {
            self.status = CS_STACK_ERROR;
            return Ok(());
        }
        let subrno = self.pop() as i32;
        let argn = self.pop() as i32;
        if (self.cs_top as i32) < argn {
            self.status = CS_STACK_ERROR;
            return Ok(());
        }
        if self.ps_top as i32 + argn > PS_ARG_STACK_MAX as i32 {
            self.status = CS_PARSE_ERROR;
            return Ok(());
        }
        for _ in 0..argn.max(0) {
            let value = self.pop();
            self.ps_stack[self.ps_top] = value;
            self.ps_top += 1;
        }
        match subrno {
            0 => self.do_othersubr0(),
            1 => self.phase = T1_CS_PHASE_FLEX,
            2 => self.do_othersubr2(),
            3 => self.flags |= T1_CS_FLAG_USE_HINTMASK,
            12 => {
                if self.phase != T1_CS_PHASE_INIT {
                    self.status = CS_PARSE_ERROR;
                }
            }
            13 => self.do_othersubr13(),
            _ => return Err(format!("Unknown othersubr #{subrno}.")),
        }
        Ok(())
    }

    /// do_operator2.
    fn do_operator2(&mut self, data: &[u8], pos: &mut usize) -> Result<(), String> {
        *pos += 1;
        if data.len() < *pos + 1 {
            self.status = CS_PARSE_ERROR;
            return Ok(());
        }
        let op = data[*pos];
        *pos += 1;
        macro_rules! checkstack {
            ($n:expr) => {
                if self.cs_top < $n {
                    self.status = CS_STACK_ERROR;
                    return Ok(());
                }
            };
        }
        match op {
            CS_SBW => {
                checkstack!(4);
                self.wy = self.pop();
                self.wx = self.pop();
                self.sby = self.pop();
                self.sbx = self.pop();
                self.cs_top = 0;
            }
            CS_HSTEM3 | CS_VSTEM3 => {
                checkstack!(6);
                for i in (0..=2usize).rev() {
                    let stem_id = self.add_stem(
                        self.cs_stack[self.cs_top - 2 * i - 2],
                        self.cs_stack[self.cs_top - 2 * i - 1],
                        if op == CS_HSTEM3 { HSTEM } else { VSTEM },
                    );
                    if stem_id < 0 {
                        self.status = CS_PARSE_ERROR;
                        return Ok(());
                    }
                    self.cs_stack[self.cs_top] = f64::from(stem_id);
                    self.cs_top += 1;
                    self.add_path(CS_HINT_DECL, 1);
                    self.cs_top -= 1;
                }
                self.cs_top = 0;
            }
            CS_SETCURRENTPOINT => {
                checkstack!(2);
                self.cs_top = 0;
            }
            CS_POP => {
                if self.ps_top < 1 {
                    self.status = CS_PARSE_ERROR;
                    return Ok(());
                }
                if self.cs_top + 1 > CS_ARG_STACK_MAX {
                    self.status = CS_STACK_ERROR;
                    return Ok(());
                }
                self.ps_top -= 1;
                self.cs_stack[self.cs_top] = self.ps_stack[self.ps_top];
                self.cs_top += 1;
            }
            CS_DOTSECTION => {}
            CS_DIV => {
                checkstack!(2);
                self.cs_stack[self.cs_top - 2] /= self.cs_stack[self.cs_top - 1];
                self.cs_top -= 1;
            }
            CS_CALLOTHERSUBR => self.do_callothersubr()?,
            CS_SEAC => {
                checkstack!(5);
                self.flags |= T1_CS_FLAG_USE_SEAC;
                self.seac.achar = self.pop() as u8;
                self.seac.bchar = self.pop() as u8;
                self.seac.ady = self.pop();
                self.seac.adx = self.pop();
                // We must compensate the difference of the glyph origin.
                self.seac.ady += self.sby;
                let asb = self.pop();
                self.seac.adx += self.sbx - asb;
                self.cs_top = 0;
            }
            _ => self.status = CS_PARSE_ERROR, // Unknown charstring operator
        }
        Ok(())
    }

    /// get_integer (Type 1 operand encodings).
    fn get_integer(&mut self, data: &[u8], pos: &mut usize) {
        let b0 = data[*pos];
        *pos += 1;
        let result: i32 = if b0 == 28 {
            if data.len() < *pos + 2 {
                self.status = CS_PARSE_ERROR;
                return;
            }
            let mut result = i32::from(data[*pos]) * 256 + i32::from(data[*pos + 1]);
            if result > 0x7fff {
                result -= 0x10000;
            }
            *pos += 2;
            result
        } else if (32..=246).contains(&b0) {
            i32::from(b0) - 139
        } else if (247..=250).contains(&b0) {
            if data.len() < *pos + 1 {
                self.status = CS_PARSE_ERROR;
                return;
            }
            let b1 = i32::from(data[*pos]);
            *pos += 1;
            (i32::from(b0) - 247) * 256 + b1 + 108
        } else if (251..=254).contains(&b0) {
            if data.len() < *pos + 1 {
                self.status = CS_PARSE_ERROR;
                return;
            }
            let b1 = i32::from(data[*pos]);
            *pos += 1;
            -(i32::from(b0) - 251) * 256 - b1 - 108
        } else {
            self.status = CS_PARSE_ERROR;
            return;
        };
        if self.cs_top + 1 > CS_ARG_STACK_MAX {
            self.status = CS_STACK_ERROR;
            return;
        }
        self.cs_stack[self.cs_top] = f64::from(result);
        self.cs_top += 1;
    }

    /// get_longint (Type 1 five-byte integer).
    fn get_longint(&mut self, data: &[u8], pos: &mut usize) {
        *pos += 1;
        if data.len() < *pos + 4 {
            self.status = CS_PARSE_ERROR;
            return;
        }
        let result = i32::from_be_bytes([data[*pos], data[*pos + 1], data[*pos + 2], data[*pos + 3]]);
        *pos += 4;
        if self.cs_top + 1 > CS_ARG_STACK_MAX {
            self.status = CS_STACK_ERROR;
            return;
        }
        self.cs_stack[self.cs_top] = f64::from(result);
        self.cs_top += 1;
    }

    /// t1char_build_charpath.
    fn build_charpath(&mut self, data: &[u8]) -> Result<(), String> {
        if self.nest > CS_SUBR_NEST_MAX {
            return Err("Subroutine nested too deeply.".into());
        }
        self.nest += 1;
        let mut pos = 0;
        while pos < data.len() && self.status == CS_PARSE_OK {
            let b0 = data[pos];
            if b0 == 255 {
                self.get_longint(data, &mut pos);
            } else if b0 == CS_RETURN {
                self.status = CS_SUBR_RETURN;
            } else if b0 == CS_CALLSUBR {
                if self.cs_top < 1 {
                    self.status = CS_STACK_ERROR;
                } else {
                    let idx = self.pop() as i32;
                    let subrs = self.subrs;
                    let subr = match subrs {
                        Some(subrs) if idx >= 0 && (idx as usize) < subrs.len() => &subrs[idx as usize],
                        _ => return Err("Invalid Subr#.".into()),
                    };
                    self.build_charpath(subr)?;
                    pos += 1;
                }
            } else if b0 == CS_ESCAPE {
                self.do_operator2(data, &mut pos)?;
            } else if b0 < 32 && b0 != 28 {
                self.do_operator1(data, &mut pos)?;
            } else {
                self.get_integer(data, &mut pos);
            }
        }
        if self.status == CS_SUBR_RETURN {
            self.status = CS_PARSE_OK;
        } else if self.status == CS_CHAR_END && pos < data.len() {
            // "Garbage after endchar" (warning only)
        } else if self.status < CS_PARSE_OK {
            return Err(format!("Parsing charstring failed: (status={}, stack={})", self.status, self.cs_top));
        }
        self.nest -= 1;
        Ok(())
    }

    /// do_postproc: bounding box and path compaction.
    fn do_postproc(&mut self) -> Result<(), String> {
        if self.charpath.is_empty() {
            return Ok(());
        }
        let mut bbox = BBox { llx: 100000.0, lly: 100000.0, urx: -100000.0, ury: -100000.0 };
        let update = |b: &mut BBox, x: f64, y: f64| {
            if b.llx > x {
                b.llx = x;
            }
            if b.urx < x {
                b.urx = x;
            }
            if b.lly > y {
                b.lly = y;
            }
            if b.ury < y {
                b.ury = y;
            }
        };
        let (mut x, mut y) = (0.0, 0.0);
        let mut out: Vec<Cpath> = Vec::with_capacity(self.charpath.len());
        for mut cur in std::mem::take(&mut self.charpath) {
            let try_compact = out.last().is_some_and(|prev| prev.args.len() + cur.args.len() < CS_ARG_STACK_MAX);
            let mut merged = false;
            match cur.typ {
                CS_RMOVETO => {
                    x += cur.args[0];
                    y += cur.args[1];
                    update(&mut bbox, x, y);
                }
                CS_RLINETO => {
                    x += cur.args[0];
                    y += cur.args[1];
                    update(&mut bbox, x, y);
                    if try_compact {
                        let prev = out.last_mut().expect("compact");
                        if prev.typ == CS_RLINETO {
                            prev.args.extend_from_slice(&cur.args);
                            merged = true;
                        } else if prev.typ == CS_RRCURVETO {
                            prev.args.extend_from_slice(&cur.args);
                            prev.typ = CS_RCURVELINE;
                            merged = true;
                        }
                    }
                }
                CS_HMOVETO => {
                    x += cur.args[0];
                    update(&mut bbox, x, y);
                }
                CS_HLINETO => {
                    x += cur.args[0];
                    update(&mut bbox, x, y);
                    if try_compact {
                        let prev = out.last_mut().expect("compact");
                        if (prev.typ == CS_VLINETO && prev.args.len() % 2 == 1)
                            || (prev.typ == CS_HLINETO && prev.args.len() % 2 == 0)
                        {
                            prev.args.extend_from_slice(&cur.args);
                            merged = true;
                        }
                    }
                }
                CS_VMOVETO => {
                    y += cur.args[0];
                    update(&mut bbox, x, y);
                }
                CS_VLINETO => {
                    y += cur.args[0];
                    update(&mut bbox, x, y);
                    if try_compact {
                        let prev = out.last_mut().expect("compact");
                        if (prev.typ == CS_HLINETO && prev.args.len() % 2 == 1)
                            || (prev.typ == CS_VLINETO && prev.args.len() % 2 == 0)
                        {
                            prev.args.extend_from_slice(&cur.args);
                            merged = true;
                        }
                    }
                }
                CS_RRCURVETO => {
                    for i in 0..3 {
                        x += cur.args[2 * i];
                        y += cur.args[2 * i + 1];
                        update(&mut bbox, x, y);
                    }
                    if try_compact {
                        let prev = out.last_mut().expect("compact");
                        if prev.typ == CS_RRCURVETO {
                            prev.args.extend_from_slice(&cur.args);
                            merged = true;
                        } else if prev.typ == CS_RLINETO {
                            prev.args.extend_from_slice(&cur.args);
                            prev.typ = CS_RLINECURVE;
                            merged = true;
                        }
                    }
                }
                CS_VHCURVETO | CS_HVCURVETO => {
                    if cur.typ == CS_VHCURVETO {
                        y += cur.args[0];
                        update(&mut bbox, x, y);
                        x += cur.args[1];
                        y += cur.args[2];
                        update(&mut bbox, x, y);
                        x += cur.args[3];
                        update(&mut bbox, x, y);
                    } else {
                        x += cur.args[0];
                        update(&mut bbox, x, y);
                        x += cur.args[1];
                        y += cur.args[2];
                        update(&mut bbox, x, y);
                        y += cur.args[3];
                        update(&mut bbox, x, y);
                    }
                    if try_compact {
                        let prev = out.last_mut().expect("compact");
                        let (odd, even) = if cur.typ == CS_VHCURVETO {
                            (CS_HVCURVETO, CS_VHCURVETO)
                        } else {
                            (CS_VHCURVETO, CS_HVCURVETO)
                        };
                        if (prev.typ == odd && (prev.args.len() / 4) % 2 == 1)
                            || (prev.typ == even && (prev.args.len() / 4) % 2 == 0)
                        {
                            prev.args.extend_from_slice(&cur.args);
                            merged = true;
                        }
                    }
                }
                CS_FLEX => {
                    for i in 0..6 {
                        x += cur.args[2 * i];
                        y += cur.args[2 * 1 + 1]; // sic: t1_char.c
                        update(&mut bbox, x, y);
                    }
                    let a = &mut cur.args;
                    if a[12] == 50.0 {
                        if a[1] == 0.0 && a[11] == 0.0 && a[5] == 0.0 && a[7] == 0.0 && a[3] + a[9] == 0.0 {
                            a[1] = a[2];
                            a[2] = a[3];
                            a[3] = a[4];
                            a[4] = a[6];
                            a[5] = a[8];
                            a[6] = a[10];
                            a.truncate(7);
                            cur.typ = CS_HFLEX;
                        } else if a[5] == 0.0 && a[7] == 0.0 && (a[1] + a[3] + a[9] + a[11]) == 0.0 {
                            a[5] = a[6];
                            a[6] = a[8];
                            a[7] = a[9];
                            a[8] = a[10];
                            a.truncate(9);
                            cur.typ = CS_HFLEX1;
                        }
                    }
                }
                CS_HINT_DECL | CS_CNTRMASK => {}
                typ => return Err(format!("Unexpected Type 2 charstring command {typ}.")),
            }
            if !merged {
                out.push(cur);
            }
        }
        self.charpath = out;
        self.bbox = bbox;
        // Had no path. Fix lower-left point.
        if self.bbox.llx > self.bbox.urx {
            self.bbox.llx = self.wx;
            self.bbox.urx = self.wx;
        }
        if self.bbox.lly > self.bbox.ury {
            self.bbox.lly = self.wy;
            self.bbox.ury = self.wy;
        }
        Ok(())
    }

    fn ginfo(&self) -> GInfo {
        GInfo {
            wx: self.wx,
            wy: self.wy,
            bbox: self.bbox,
            use_seac: self.flags & T1_CS_FLAG_USE_SEAC != 0,
            seac: self.seac,
        }
    }

    /// The common start of t1char_get_metrics and
    /// t1char_convert_charstring.
    fn run(&mut self, src: &[u8]) -> Result<(), String> {
        self.build_charpath(src)?;
        // "Stack not empty" is only a warning.
        self.do_postproc()
    }

    /// t1char_encode_charpath.
    fn encode_charpath(&self, default_width: f64, nominal_width: f64) -> Result<Vec<u8>, String> {
        let mut dst = Vec::new();
        if self.wx != default_width {
            put_numbers(&[self.wx - nominal_width], &mut dst)?;
        }
        let hintmask_flag = self.flags & T1_CS_FLAG_USE_HINTMASK != 0;
        let cntrmask_flag = self.flags & T1_CS_FLAG_USE_CNTRMASK != 0;
        // Hint Declaration
        {
            let stems = &self.stems;
            let mut num_hstems = 0;
            let mut reset = true;
            let mut i = 0;
            while i < stems.len() && stems[i].dir == HSTEM {
                num_hstems += 1;
                let first = if reset { stems[i].pos } else { stems[i].pos - (stems[i - 1].pos + stems[i - 1].del) };
                put_numbers(&[first, stems[i].del], &mut dst)?;
                reset = false;
                if 2 * num_hstems > CS_ARG_STACK_MAX - 3 {
                    dst.push(if hintmask_flag { CS_HSTEMHM } else { CS_HSTEM });
                    reset = true;
                }
                i += 1;
            }
            if !reset {
                dst.push(if hintmask_flag { CS_HSTEMHM } else { CS_HSTEM });
            }
            reset = true;
            if stems.len() > num_hstems {
                let mut num_vstems = 0;
                for i in num_hstems..stems.len() {
                    num_vstems += 1;
                    let first =
                        if reset { stems[i].pos } else { stems[i].pos - (stems[i - 1].pos + stems[i - 1].del) };
                    put_numbers(&[first, stems[i].del], &mut dst)?;
                    reset = false;
                    if 2 * num_vstems > CS_ARG_STACK_MAX - 3 {
                        dst.push(if hintmask_flag { CS_VSTEMHM } else { CS_VSTEM });
                        reset = true;
                    }
                }
                if !reset {
                    if hintmask_flag || cntrmask_flag {
                        // The vstem hint operator can be omitted when a
                        // hintmask or cntrmask follows directly.
                        let first = self.charpath.first().map(|p| p.typ);
                        if first != Some(CS_HINT_DECL) && first != Some(CS_CNTRMASK) {
                            dst.push(CS_VSTEMHM);
                        }
                    } else {
                        dst.push(CS_VSTEM);
                    }
                }
            }
        }
        // Path Construction and Hint Replacement
        let mask_len = (self.stems.len() + 7) / 8;
        let mut i = 0;
        let path = &self.charpath;
        while i < path.len() {
            let curr = &path[i];
            match curr.typ {
                CS_HINT_DECL => {
                    let mut mask = vec![0u8; mask_len];
                    while i < path.len() && path[i].typ == CS_HINT_DECL {
                        let idx = self.get_stem(path[i].args[0] as i32);
                        if idx < 0 {
                            return Err("Invalid stem id.".into());
                        }
                        let idx = idx as usize;
                        mask[idx / 8] |= 1 << (7 - (idx % 8));
                        i += 1;
                    }
                    if hintmask_flag {
                        dst.push(CS_HINTMASK);
                        dst.extend_from_slice(&mask);
                    }
                }
                CS_CNTRMASK => {
                    let mut mask = vec![0u8; mask_len];
                    for &arg in &curr.args {
                        let idx = self.get_stem(arg as i32);
                        if idx < 0 {
                            return Err("Invalid stem id.".into());
                        }
                        let idx = idx as usize;
                        mask[idx / 8] |= 1 << (7 - (idx % 8));
                    }
                    dst.push(CS_CNTRMASK as u8);
                    dst.extend_from_slice(&mask);
                    i += 1;
                }
                CS_RMOVETO | CS_HMOVETO | CS_VMOVETO | CS_RLINETO | CS_HLINETO | CS_VLINETO | CS_RRCURVETO
                | CS_HVCURVETO | CS_VHCURVETO | CS_RLINECURVE | CS_RCURVELINE => {
                    put_numbers(&curr.args, &mut dst)?;
                    dst.push(curr.typ as u8);
                    i += 1;
                }
                CS_FLEX | CS_HFLEX | CS_HFLEX1 => {
                    put_numbers(&curr.args, &mut dst)?;
                    dst.push(CS_ESCAPE);
                    dst.push(curr.typ as u8);
                    i += 1;
                }
                typ => return Err(format!("Unknown Type 2 charstring command: {typ}")),
            }
        }
        // (adx ady bchar achar) endchar
        if self.flags & T1_CS_FLAG_USE_SEAC != 0 {
            let seac = [self.seac.adx, self.seac.ady, f64::from(self.seac.bchar), f64::from(self.seac.achar)];
            put_numbers(&seac, &mut dst)?;
        }
        dst.push(CS_ENDCHAR);
        Ok(dst)
    }
}

/// put_numbers: Type 2 operand encoding (16.16 fixed for fractions).
fn put_numbers(argv: &[f64], dst: &mut Vec<u8>) -> Result<(), String> {
    for &value in argv {
        let ivalue = (value + 0.5).floor() as i32;
        if value >= 32768.0 || value <= -32769.0 {
            return Err("Argument value too large. (This is bug)".into());
        } else if (value - f64::from(ivalue)).abs() > 3.0e-5 {
            dst.push(255);
            let int_part = value.floor() as i32;
            dst.push((int_part >> 8) as u8);
            dst.push(int_part as u8);
            let frac = ((value - f64::from(int_part)) * 65536.0) as i32;
            dst.push((frac >> 8) as u8);
            dst.push(frac as u8);
        } else if (-107..=107).contains(&ivalue) {
            dst.push((ivalue + 139) as u8);
        } else if (108..=1131).contains(&ivalue) {
            let v = 0xf700 + ivalue - 108;
            dst.push((v >> 8) as u8);
            dst.push(v as u8);
        } else if (-1131..=-108).contains(&ivalue) {
            let v = 0xfb00 - ivalue - 108;
            dst.push((v >> 8) as u8);
            dst.push(v as u8);
        } else if (-32768..=32767).contains(&ivalue) {
            dst.push(28);
            dst.push((ivalue >> 8) as u8);
            dst.push(ivalue as u8);
        } else {
            return Err("Unexpected error.".into());
        }
    }
    Ok(())
}

/// t1char_get_metrics.
pub(super) fn get_metrics(src: &[u8], subrs: Option<&[Vec<u8>]>) -> Result<GInfo, String> {
    let mut m = Machine::new(subrs);
    m.run(src)?;
    Ok(m.ginfo())
}

/// t1char_convert_charstring: the Type 2 charstring and the glyph info.
pub(super) fn convert_charstring(
    src: &[u8],
    subrs: Option<&[Vec<u8>]>,
    default_width: f64,
    nominal_width: f64,
) -> Result<(Vec<u8>, GInfo), String> {
    let mut m = Machine::new(subrs);
    m.run(src)?;
    // SORT_STEMS (stem_compare): hstems first, then by pos, then by del.
    m.stems.sort_by(|s1, s2| {
        use std::cmp::Ordering;
        if s1.dir == s2.dir {
            if s1.pos == s2.pos {
                if s1.del == s2.del {
                    Ordering::Equal
                } else if s1.del < s2.del {
                    Ordering::Less
                } else {
                    Ordering::Greater
                }
            } else if s1.pos < s2.pos {
                Ordering::Less
            } else {
                Ordering::Greater
            }
        } else if s1.dir == HSTEM {
            Ordering::Less
        } else {
            Ordering::Greater
        }
    });
    let out = m.encode_charpath(default_width, nominal_width)?;
    Ok((out, m.ginfo()))
}

