#!/usr/bin/env python3
"""CJKutf8 Type 1 fonts from the cwTeX Q TrueType fonts.

    cwtexq-type1.py OUTDIR [--ttf-dir DIR] [--license-dir DIR] [--zh]
                    [--planes HH,HH,...] [--measure] [--any-version] [FAMILY ...]

reads cwTeX Q TTFs (v0.42) and writes, for each family (default: all five),
one Type 1 subfont per Unicode plane hh that the font's cmap covers, as
CJKutf8 asks for them (<prefix><hh>, glyph U+hhll at code ll):

    <prefix><hh>.pfb   the Type 1 program, glyphs named uniXXXX in its
                       builtin encoding (so no .enc is needed, and pdfTeX's
                       ToUnicode comes from the glyph names)
    <prefix><hh>.afm   its metrics
    <prefix><hh>.tfm   TeX's metrics, from the same numbers
    <family>.map       pdfTeX map lines "<prefix><hh> <prefix><hh> <<prefix><hh>.pfb"
    c70<family>.fd     the C70 font definition, \\CJKfamily{<family>}; it
                       adds <family>.map with \\pdfmapfile when pdfTeX
                       writes PDF (DVI mode does not allow \\pdfmapfile)
    cwtexq-manifest.json  every file's size and SHA-256, the sources' and
                       the conversion's figures

and copies the license files: copying.txt and license.txt (GPL set) or
OFL.txt (--zh) are required, from the TTF directory, its parent,
--license-dir, $CWTEXQ_LICENSE_DIR or ~/Downloads/cwtex-q-fonts-TTFs-0.42*.
Each TTF must have v0.42's SHA-256 unless --any-version is given.

    FAMILY    TTF                            CJK family   also as (.fd)
    ming      cwTeXQMing-Medium.ttf     明   cwming       tnming
    kai       cwTeXQKai-Medium.ttf      楷   cwkai        tnkai
    hei       cwTeXQHei-Bold.ttf        黑   cwhei        tnhei
    yuan      cwTeXQYuan-Medium.ttf     圓   cwyuan       tnyuan
    fangsong  cwTeXQFangsong-Medium.ttf 仿宋 cwfangsong   tnfangsong

The subfonts are <CJK family>u<hh> (cwmingu4e). --zh reads the OFL "ZH"
fonts (cwTeXQMingZH-Medium.ttf …) instead, into the families cwmingzh,
cwkaizh, cwheizh, cwyuanzh, cwfangsongzh, with the Windows handoff's
aliases shenming, shenhei and shenfs: they hold the Han characters and
the CJK punctuation of planes 30 and ff only. The aliases follow Gen-1's
table; an alias's .fd declares that name on the family's subfonts.

TrueType quadratic curves become cubic ones exactly (degree elevation),
then every point is scaled from the font's units per em to 1000 and rounded
to an integer, which is the only change to an outline; --measure reports
that error by sampling each curve. Contours are reversed to PostScript's
counter-clockwise order. No hints. Only the Python standard library is
used; nothing is fetched.

--planes limits the output to those planes (hexadecimal); each plane is
still complete, so a partial build's files equal a full build's.

The TTF directory is --ttf-dir, else $CWTEXQ_TTF_DIR, else the first of
~/Library/Application Support/TeXNova/CJK Fonts (one folder per TTF),
~/Library/Fonts, ~/Library/Fonts/cwtexttf, /Library/Fonts and
~/Downloads/cwtex-q-fonts-TTFs-0.42*/ttf that holds them.
"""

import glob
import hashlib
import json
import math
import os
import shutil
import struct
import sys
import time

TOOL_VERSION = "1"

# key: (TTF stem, ZH TTF stem, Weight, Chinese name, aliases of the plain
# family, aliases of the ZH family). The family is cw<key> (cw<key>zh for
# the ZH fonts); the aliases are Gen-1's names (converted_cwtex_family in
# research/novatex/src/article.rs, legacyFonts in macos/NovaCJKInput.swift):
# tn* resolve to the plain faces, the Windows handoff's shen* to ZH files.
FAMILIES = {
    "ming": ("cwTeXQMing-Medium", "cwTeXQMingZH-Medium", "Medium", "明體 (Ming)", ["tnming"], ["shenming"]),
    "kai": ("cwTeXQKai-Medium", "cwTeXQKaiZH-Medium", "Medium", "楷書 (Kai)", ["tnkai"], []),
    "hei": ("cwTeXQHei-Bold", "cwTeXQHeiZH-Bold", "Bold", "粗黑 (Hei)", ["tnhei"], ["shenhei"]),
    "yuan": ("cwTeXQYuan-Medium", "cwTeXQYuanZH-Medium", "Medium", "圓體 (Yuan)", ["tnyuan"], []),
    "fangsong": ("cwTeXQFangsong-Medium", "cwTeXQFangsongZH-Medium", "Medium", "仿宋 (Fangsong)", ["tnfangsong"], ["shenfs"]),
}

LICENSE_FILES = ["OFL.txt", "copying.txt", "license.txt", "README.md"]
# The license files that must go with the output of each set.
REQUIRED_LICENSES = {False: ["copying.txt", "license.txt"], True: ["OFL.txt"]}

# SHA-256 of the v0.42 TTFs (l10n-tw/cwtex-q-fonts-TTFs, tag v0.42, ttf/;
# their git blob ids match that tree).
SHA256 = {
    "cwTeXQMing-Medium": "cbb2e474ab5e36792abe6008b45c10285712ac1b0622e7864b591886415b1a75",
    "cwTeXQKai-Medium": "7994b1edf7910c5b8c506ebb7e2b3e4d508fc4ec0acc002509ad1a82fd83847f",
    "cwTeXQHei-Bold": "5b4728e9a144c46f4043dfed9236f5fc98fb9ea791b629155c004278cff17236",
    "cwTeXQYuan-Medium": "0c3cbba21d00f52df9104999434b959bc6b634022d68552f2e3c853797db3bd0",
    "cwTeXQFangsong-Medium": "740f3b8e05a33556f7265c6840c00b3bc10148f28a05d9d2aa2c122e5347e9d7",
    "cwTeXQMingZH-Medium": "522f40b5ca57ffe738d17ea90b32c52178e919cd51dae343fc80cb55fc95ca68",
    "cwTeXQKaiZH-Medium": "616407aa442d4df823c12ac45db02eaeb07c2394184b2c1abe03c1e78facf60d",
    "cwTeXQHeiZH-Bold": "9370f5202ab1c434ea4770af6c5ace70a0915567c46c31b2c65587c79d35869a",
    "cwTeXQYuanZH-Medium": "6a3d52778249d81ecfb607a6ef00298d5dd2105cf9af584060e97a719b7f6d17",
    "cwTeXQFangsongZH-Medium": "14feb7ba0459a9ffb060daa1239e73f05ed0bbe7d14fc71c64aeafcfa80df69d",
}


# --------------------------------------------------------------------------
# TrueType reading (the tables a Type 1 conversion needs)


class TrueType:
    def __init__(self, path):
        with open(path, "rb") as handle:
            self.data = data = handle.read()
        self.sha256 = hashlib.sha256(data).hexdigest()
        count = struct.unpack(">H", data[4:6])[0]
        self.tables = {}
        for index in range(count):
            tag, _, offset, length = struct.unpack(">4sIII", data[12 + 16 * index : 28 + 16 * index])
            self.tables[tag.decode("latin-1")] = (offset, length)
        head = self.table("head")
        self.units_per_em = struct.unpack(">H", head[18:20])[0]
        self.long_loca = struct.unpack(">h", head[50:52])[0] == 1
        self.glyph_count = struct.unpack(">H", self.table("maxp")[4:6])[0]
        hhea = self.table("hhea")
        self.ascent, self.descent = struct.unpack(">hh", hhea[4:8])
        metrics = struct.unpack(">H", hhea[34:36])[0]
        hmtx = self.table("hmtx")
        self.advances = [struct.unpack(">H", hmtx[4 * i : 4 * i + 2])[0] for i in range(metrics)]
        self.advances += [self.advances[-1]] * (self.glyph_count - metrics)
        loca = self.table("loca")
        if self.long_loca:
            self.loca = struct.unpack(f">{self.glyph_count + 1}I", loca[: 4 * (self.glyph_count + 1)])
        else:
            self.loca = [2 * v for v in struct.unpack(f">{self.glyph_count + 1}H", loca[: 2 * (self.glyph_count + 1)])]
        self.glyf_offset = self.tables["glyf"][0]
        self.cmap = self.read_cmap()
        self.names = self.read_names()
        post = self.table("post")
        self.italic_angle = struct.unpack(">i", post[4:8])[0] / 65536
        self.underline_position, self.underline_thickness = struct.unpack(">hh", post[8:12])
        os2 = self.table("OS/2")
        self.cap_height = struct.unpack(">h", os2[88:90])[0] if len(os2) >= 90 else 0

    def table(self, tag):
        offset, length = self.tables[tag]
        return self.data[offset : offset + length]

    def read_cmap(self):
        cmap = self.table("cmap")
        count = struct.unpack(">H", cmap[2:4])[0]
        subtables = {}
        for index in range(count):
            platform, encoding, offset = struct.unpack(">HHI", cmap[4 + 8 * index : 12 + 8 * index])
            subtables[(platform, encoding)] = offset
        for key in [(3, 10), (0, 4), (3, 1), (0, 3)]:
            if key not in subtables:
                continue
            offset = subtables[key]
            form = struct.unpack(">H", cmap[offset : offset + 2])[0]
            if form == 12:
                groups = struct.unpack(">I", cmap[offset + 12 : offset + 16])[0]
                mapping = {}
                for index in range(groups):
                    start, end, glyph = struct.unpack(">III", cmap[offset + 16 + 12 * index : offset + 28 + 12 * index])
                    for code in range(start, end + 1):
                        mapping[code] = glyph + code - start
                return mapping
            if form == 4:
                segments = struct.unpack(">H", cmap[offset + 6 : offset + 8])[0] // 2
                at = offset + 14
                ends = struct.unpack(f">{segments}H", cmap[at : at + 2 * segments])
                at += 2 * segments + 2
                starts = struct.unpack(f">{segments}H", cmap[at : at + 2 * segments])
                at += 2 * segments
                deltas = struct.unpack(f">{segments}h", cmap[at : at + 2 * segments])
                at += 2 * segments
                range_offsets_at = at
                range_offsets = struct.unpack(f">{segments}H", cmap[at : at + 2 * segments])
                mapping = {}
                for index in range(segments):
                    for code in range(starts[index], ends[index] + 1):
                        if code == 0xFFFF:
                            continue
                        if range_offsets[index] == 0:
                            glyph = (code + deltas[index]) & 0xFFFF
                        else:
                            where = range_offsets_at + 2 * index + range_offsets[index] + 2 * (code - starts[index])
                            glyph = struct.unpack(">H", cmap[where : where + 2])[0]
                            if glyph:
                                glyph = (glyph + deltas[index]) & 0xFFFF
                        if glyph:
                            mapping[code] = glyph
                return mapping
        raise ValueError("no Unicode cmap subtable of format 4 or 12")

    def read_names(self):
        name = self.table("name")
        count, strings = struct.unpack(">HH", name[2:6])
        names = {}
        for index in range(count):
            platform, encoding, language, ident, length, offset = struct.unpack(
                ">6H", name[6 + 12 * index : 18 + 12 * index]
            )
            raw = name[strings + offset : strings + offset + length]
            if platform == 3 and language == 0x409:
                names[ident] = raw.decode("utf-16-be", "replace")
            elif platform == 1 and ident not in names:
                names[ident] = raw.decode("latin-1")
        return names

    def contours(self, glyph, depth=0):
        """The glyph's contours as lists of (x, y, on_curve) in font units."""
        start, end = self.loca[glyph], self.loca[glyph + 1]
        if start == end:
            return []
        data = self.data
        at = self.glyf_offset + start
        count = struct.unpack(">h", data[at : at + 2])[0]
        at += 10
        if count >= 0:
            ends = struct.unpack(f">{count}H", data[at : at + 2 * count])
            at += 2 * count
            instructions = struct.unpack(">H", data[at : at + 2])[0]
            at += 2 + instructions
            total = ends[-1] + 1 if count else 0
            flags = []
            while len(flags) < total:
                flag = data[at]
                at += 1
                flags.append(flag)
                if flag & 8:
                    flags.extend([flag] * data[at])
                    at += 1
            xs, ys = [], []
            for coords, short, same in ((xs, 2, 16), (ys, 4, 32)):
                value = 0
                for flag in flags:
                    if flag & short:
                        delta = data[at]
                        at += 1
                        value += delta if flag & same else -delta
                    elif not flag & same:
                        value += struct.unpack(">h", data[at : at + 2])[0]
                        at += 2
                    coords.append(value)
            points = [(xs[i], ys[i], bool(flags[i] & 1)) for i in range(total)]
            result, first = [], 0
            for last in ends:
                result.append(points[first : last + 1])
                first = last + 1
            return result
        # A composite glyph: its components, offset and transformed.
        if depth > 8:
            raise ValueError(f"glyph {glyph}: composite nesting too deep")
        result = []
        while True:
            flags, component = struct.unpack(">HH", data[at : at + 4])
            at += 4
            if flags & 1:
                arg1, arg2 = struct.unpack(">hh", data[at : at + 4])
                at += 4
            else:
                arg1, arg2 = struct.unpack(">bb", data[at : at + 2])
                at += 2
            if not flags & 2:
                raise ValueError(f"glyph {glyph}: point-matched components are not supported")
            a, b, c, d = 1.0, 0.0, 0.0, 1.0
            f2dot14 = lambda raw: struct.unpack(">h", raw)[0] / 16384
            if flags & 8:
                a = d = f2dot14(data[at : at + 2])
                at += 2
            elif flags & 0x40:
                a, d = f2dot14(data[at : at + 2]), f2dot14(data[at + 2 : at + 4])
                at += 4
            elif flags & 0x80:
                a, b, c, d = (f2dot14(data[at + 2 * i : at + 2 * i + 2]) for i in range(4))
                at += 8
            for contour in self.contours(component, depth + 1):
                result.append([(a * x + c * y + arg1, b * x + d * y + arg2, on) for x, y, on in contour])
            if not flags & 0x20:
                return result


# --------------------------------------------------------------------------
# Outlines


def segments(contour, scale):
    """A closed TrueType contour as (start, [(control or None, end), ...]),
    scaled, the last segment ending at start."""
    points = [(x * scale, y * scale, on) for x, y, on in contour]
    if not any(on for _, _, on in points):
        x0, y0, _ = points[-1]
        x1, y1, _ = points[0]
        points.insert(0, ((x0 + x1) / 2, (y0 + y1) / 2, True))
    while not points[0][2]:
        points.append(points.pop(0))
    start = points[0][:2]
    result = []
    control = None
    for x, y, on in points[1:] + [points[0]]:
        if on:
            result.append((control, (x, y)))
            control = None
        elif control is None:
            control = (x, y)
        else:
            middle = ((control[0] + x) / 2, (control[1] + y) / 2)
            result.append((control, middle))
            control = (x, y)
    return start, result


def reversed_segments(start, path):
    """The same contour traversed the other way, from the same start."""
    froms = [start] + [end for _, end in path[:-1]]
    return start, [(control, begin) for (control, _), begin in reversed(list(zip(path, froms)))]


def rounded(point):
    return (math.floor(point[0] + 0.5), math.floor(point[1] + 0.5))


def quadratic_extremes(p0, control, p2, box):
    for axis in (0, 1):
        denominator = p0[axis] - 2 * control[axis] + p2[axis]
        if denominator:
            t = (p0[axis] - control[axis]) / denominator
            if 0 < t < 1:
                value = (1 - t) ** 2 * p0[axis] + 2 * t * (1 - t) * control[axis] + t * t * p2[axis]
                box[axis] = min(box[axis], value)
                box[axis + 2] = max(box[axis + 2], value)


class ErrorStats:
    """The distance between each original quadratic curve or line and the
    rounded Type 1 one, in units of 1/1000 em."""

    SAMPLES = 16

    def __init__(self):
        self.curves = 0
        self.max = 0.0
        self.total = 0.0
        self.squares = 0.0
        self.samples = 0

    def add(self, p0, control, p2, c0, c1, c2, c3):
        self.curves += 1
        worst = 0.0
        for k in range(self.SAMPLES + 1):
            t = k / self.SAMPLES
            u = 1 - t
            if control is None:
                qx, qy = u * p0[0] + t * p2[0], u * p0[1] + t * p2[1]
            else:
                qx = u * u * p0[0] + 2 * t * u * control[0] + t * t * p2[0]
                qy = u * u * p0[1] + 2 * t * u * control[1] + t * t * p2[1]
            cx = u ** 3 * c0[0] + 3 * t * u * u * c1[0] + 3 * t * t * u * c2[0] + t ** 3 * c3[0]
            cy = u ** 3 * c0[1] + 3 * t * u * u * c1[1] + 3 * t * t * u * c2[1] + t ** 3 * c3[1]
            distance = math.hypot(qx - cx, qy - cy)
            worst = max(worst, distance)
            self.total += distance
            self.squares += distance * distance
            self.samples += 1
        self.max = max(self.max, worst)

    def summary(self):
        if not self.samples:
            return {}
        return {
            "segments": self.curves,
            "max_units": round(self.max, 4),
            "mean_units": round(self.total / self.samples, 4),
            "rms_units": round(math.sqrt(self.squares / self.samples), 4),
            "max_pt_at_10pt": round(self.max / 100, 5),
        }


# --------------------------------------------------------------------------
# Type 1 charstrings (Adobe Type 1 Font Format, chapter 6)


def number(value):
    if -107 <= value <= 107:
        return bytes([value + 139])
    if 108 <= value <= 1131:
        value -= 108
        return bytes([(value >> 8) + 247, value & 255])
    if -1131 <= value <= -108:
        value = -value - 108
        return bytes([(value >> 8) + 251, value & 255])
    return b"\xff" + struct.pack(">i", value)


HSBW, CLOSEPATH, ENDCHAR = 13, 9, 14
RMOVETO, HMOVETO, VMOVETO = 21, 22, 4
RLINETO, HLINETO, VLINETO = 5, 6, 7
RRCURVETO, VHCURVETO, HVCURVETO = 8, 30, 31


class Glyph:
    def __init__(self, charstring, width, box):
        self.charstring = charstring
        self.width = width
        self.box = box  # (xmin, ymin, xmax, ymax) of the outline, rounded


def convert_glyph(font, glyph, stats=None):
    scale = 1000 / font.units_per_em
    width = math.floor(font.advances[glyph] * scale + 0.5)
    out = bytearray()

    def op(code, *values):
        for value in values:
            out.extend(number(value))
        out.append(code)

    op(HSBW, 0, width)
    current = (0, 0)
    box = [math.inf, math.inf, -math.inf, -math.inf]
    for contour in font.contours(glyph):
        if len(contour) < 2:
            continue
        start, path = reversed_segments(*segments(contour, scale))
        # The outline's box: the on-curve points and the curves' extremes
        # (off-curve points do not bound it).
        previous = start
        for control, end in path:
            for point in (previous, end):
                box[0], box[1] = min(box[0], point[0]), min(box[1], point[1])
                box[2], box[3] = max(box[2], point[0]), max(box[3], point[1])
            if control:
                quadratic_extremes(previous, control, end, box)
            previous = end
        moved = rounded(start)
        dx, dy = moved[0] - current[0], moved[1] - current[1]
        if dx == 0:
            op(VMOVETO, dy)
        elif dy == 0:
            op(HMOVETO, dx)
        else:
            op(RMOVETO, dx, dy)
        current = moved
        previous = start
        drawn = False
        for control, end in path:
            target = rounded(end)
            if control is None:
                dx, dy = target[0] - current[0], target[1] - current[1]
                if stats is not None:
                    _line_error(stats, previous, end, current, target)
                if dx or dy:
                    if dy == 0:
                        op(HLINETO, dx)
                    elif dx == 0:
                        op(VLINETO, dy)
                    else:
                        op(RLINETO, dx, dy)
                    drawn = True
            else:
                # Degree elevation: the cubic with these controls is the
                # quadratic exactly; only the rounding moves it.
                c1 = rounded((previous[0] + 2 / 3 * (control[0] - previous[0]), previous[1] + 2 / 3 * (control[1] - previous[1])))
                c2 = rounded((end[0] + 2 / 3 * (control[0] - end[0]), end[1] + 2 / 3 * (control[1] - end[1])))
                if stats is not None:
                    stats.add(previous, control, end, current, c1, c2, target)
                if current == c1 == c2 == target:
                    previous = end
                    continue
                d = (c1[0] - current[0], c1[1] - current[1], c2[0] - c1[0], c2[1] - c1[1], target[0] - c2[0], target[1] - c2[1])
                if d[1] == 0 and d[4] == 0:
                    op(HVCURVETO, d[0], d[2], d[3], d[5])
                elif d[0] == 0 and d[5] == 0:
                    op(VHCURVETO, d[1], d[2], d[3], d[4])
                else:
                    op(RRCURVETO, *d)
                drawn = True
            current = target
            previous = end
        # The contour's last segment ends at its start, drawn explicitly,
        # so the current point after closepath is the same whichever way
        # an interpreter reads closepath.
        if drawn:
            op(CLOSEPATH)
    op(ENDCHAR)
    if box[0] == math.inf:
        rounded_box = (0, 0, 0, 0)
    else:
        rounded_box = (math.floor(box[0] + 0.5), math.floor(box[1] + 0.5), math.floor(box[2] + 0.5), math.floor(box[3] + 0.5))
    return Glyph(bytes(out), width, rounded_box)


def _line_error(stats, p0, p2, c0, c3):
    """A line as a degenerate cubic, to share ErrorStats."""
    stats.add(p0, None, p2, c0, (c0[0] + (c3[0] - c0[0]) / 3, c0[1] + (c3[1] - c0[1]) / 3),
              (c0[0] + 2 * (c3[0] - c0[0]) / 3, c0[1] + 2 * (c3[1] - c0[1]) / 3), c3)


def encrypt(data, key, skip):
    """Type 1 encryption (r = 55665 for eexec, 4330 for charstrings) of
    `skip` zero bytes and the data: zeros keep the output reproducible."""
    out = bytearray()
    r = key
    for plain in bytes(skip) + data:
        cipher = plain ^ (r >> 8)
        out.append(cipher)
        r = ((cipher + r) * 52845 + 22719) & 0xFFFF
    return bytes(out)


def ps_string(text):
    return "(" + text.replace("\\", "\\\\").replace("(", "\\(").replace(")", "\\)") + ")"


def type1_program(name, family, weight, notice, version, glyphs, box, font):
    """A PFB: the clear text, the eexec-encrypted private part, the trailer."""
    names = {code: f"uni{unicode:04X}" for code, (unicode, _) in glyphs.items()}
    clear = [
        f"%!PS-AdobeFont-1.0: {name} {version}",
        f"%%Title: {name}",
        "%%Creator: TeXNova cwtexq-type1.py " + TOOL_VERSION,
        "11 dict begin",
        "/FontInfo 10 dict dup begin",
        f"/version {ps_string(version)} readonly def",
        f"/Notice {ps_string(notice)} readonly def",
        f"/FullName ({name}) readonly def",
        f"/FamilyName ({family}) readonly def",
        f"/Weight ({weight}) readonly def",
        f"/ItalicAngle {font.italic_angle:g} def",
        "/isFixedPitch false def",
        f"/UnderlinePosition {round(font.underline_position * 1000 / font.units_per_em)} def",
        f"/UnderlineThickness {round(font.underline_thickness * 1000 / font.units_per_em)} def",
        "end readonly def",
        f"/FontName /{name} def",
        "/PaintType 0 def",
        "/FontType 1 def",
        "/FontMatrix [0.001 0 0 0.001 0 0] readonly def",
        "/Encoding 256 array",
        "0 1 255 {1 index exch /.notdef put} for",
    ]
    clear += [f"dup {code} /{names[code]} put" for code in sorted(names)]
    clear += [
        "readonly def",
        "/FontBBox {%d %d %d %d} readonly def" % box,
        "currentdict end",
        "currentfile eexec",
        "",
    ]
    private = bytearray()
    private += (
        b"dup /Private 9 dict dup begin\n"
        b"/RD{string currentfile exch readstring pop}executeonly def\n"
        b"/ND{noaccess def}executeonly def\n"
        b"/NP{noaccess put}executeonly def\n"
        b"/MinFeature{16 16}def\n"
        b"/password 5839 def\n"
        b"/BlueValues [] def\n"
        b"/lenIV 4 def\n"
    )
    # The four conventional Subrs (flex and hint replacement), unused.
    subrs = [
        bytes([3 + 139, 0 + 139, 12, 16, 12, 17, 12, 17, 12, 33, 11]),
        bytes([0 + 139, 1 + 139, 12, 16, 11]),
        bytes([0 + 139, 2 + 139, 12, 16, 11]),
        bytes([11]),
    ]
    private += b"/Subrs 4 array\n"
    for index, subr in enumerate(subrs):
        encoded = encrypt(subr, 4330, 4)
        private += b"dup %d %d RD " % (index, len(encoded)) + encoded + b" NP\n"
    private += b"ND\n"
    charstrings = [(".notdef", bytes([0 + 139, 0 + 139, HSBW, ENDCHAR]))]
    charstrings += [(names[code], glyphs[code][1].charstring) for code in sorted(glyphs)]
    private += b"2 index /CharStrings %d dict dup begin\n" % len(charstrings)
    for glyph_name, charstring in charstrings:
        encoded = encrypt(charstring, 4330, 4)
        private += b"/%s %d RD " % (glyph_name.encode(), len(encoded)) + encoded + b" ND\n"
    private += b"end\nend\nreadonly put\nnoaccess put\ndup /FontName get exch definefont pop\nmark currentfile closefile\n"
    clear_bytes = "\n".join(clear).encode("latin-1")
    binary = encrypt(bytes(private), 55665, 4)
    trailer = ("0" * 64 + "\n") * 8 + "cleartomark\n"
    segment = lambda kind, data: b"\x80" + bytes([kind]) + struct.pack("<I", len(data)) + data
    return segment(1, clear_bytes) + segment(2, binary) + segment(1, trailer.encode()) + b"\x80\x03"


# --------------------------------------------------------------------------
# AFM and TFM


def afm(name, family, weight, notice, version, glyphs, box, font):
    scale = 1000 / font.units_per_em
    lines = [
        "StartFontMetrics 2.0",
        "Comment Generated by TeXNova cwtexq-type1.py " + TOOL_VERSION,
        f"FontName {name}",
        f"FullName {name}",
        f"FamilyName {family}",
        f"Weight {weight}",
        f"Notice {notice}",
        f"Version {version}",
        f"ItalicAngle {font.italic_angle:g}",
        "IsFixedPitch false",
        "FontBBox %d %d %d %d" % box,
        f"UnderlinePosition {round(font.underline_position * scale)}",
        f"UnderlineThickness {round(font.underline_thickness * scale)}",
        "EncodingScheme FontSpecific",
        f"CapHeight {round(font.cap_height * scale)}",
        f"Ascender {round(font.ascent * scale)}",
        f"Descender {round(font.descent * scale)}",
        f"StartCharMetrics {len(glyphs)}",
    ]
    for code in sorted(glyphs):
        unicode, glyph = glyphs[code]
        lines.append(f"C {code} ; WX {glyph.width} ; N uni{unicode:04X} ; B %d %d %d %d ;" % glyph.box)
    lines += ["EndCharMetrics", "EndFontMetrics", ""]
    return "\n".join(lines).encode("utf-8")


def fix_word(units):
    """1/1000 em as a fix_word of the design size (1 em)."""
    return math.floor(units * (1 << 20) / 1000 + 0.5)


def shorten(values, limit):
    """At most `limit` representatives for the distinct values, each value
    replaced by the middle of its group, the smallest grouping width that
    fits (PLtoTF §75–§79's way). Returns value -> representative."""
    distinct = sorted(set(values))
    if len(distinct) <= limit:
        return {value: value for value in distinct}

    def groups(width):
        result, first = [], None
        for value in distinct:
            if first is None or value > first + width:
                result.append([value])
                first = value
            else:
                result[-1].append(value)
        return result

    low, high = 0, distinct[-1] - distinct[0]
    while low < high:
        middle = (low + high) // 2
        if len(groups(middle)) <= limit:
            high = middle
        else:
            low = middle + 1
    mapping = {}
    for group in groups(low):
        middle = (group[0] + group[-1]) // 2
        for value in group:
            mapping[value] = middle
    return mapping


def tfm(glyphs):
    """A TFM with design size 10pt and 1em = the design size: each
    character's width, and its height and depth from the outline's box."""
    codes = sorted(glyphs)
    bc, ec = codes[0], codes[-1]
    widths = {code: fix_word(glyphs[code][1].width) for code in codes}
    heights = {code: fix_word(max(glyphs[code][1].box[3], 0)) for code in codes}
    depths = {code: fix_word(max(-glyphs[code][1].box[1], 0)) for code in codes}
    width_map = shorten(list(widths.values()), 255)
    height_map = shorten([v for v in heights.values() if v], 15)
    depth_map = shorten([v for v in depths.values() if v], 15)
    width_table = [0] + sorted(set(width_map.values()))
    height_table = [0] + sorted(set(height_map.values()))
    depth_table = [0] + sorted(set(depth_map.values()))
    char_info = []
    for code in range(bc, ec + 1):
        if code not in glyphs:
            char_info.append(0)
            continue
        w = width_table.index(width_map[widths[code]], 1)
        h = height_table.index(height_map[heights[code]]) if heights[code] else 0
        d = depth_table.index(depth_map[depths[code]]) if depths[code] else 0
        char_info.append(w << 24 | h << 20 | d << 16)
    # PLtoTF's defaults for a CJK font: interword space a third of an em.
    params = [0, fix_word(333), fix_word(167), fix_word(111), fix_word(500), fix_word(1000), fix_word(111)]
    lh = 2
    lf = 6 + lh + (ec - bc + 1) + len(width_table) + len(height_table) + len(depth_table) + 1 + len(params)
    words = [
        lf << 16 | lh,
        bc << 16 | ec,
        len(width_table) << 16 | len(height_table),
        len(depth_table) << 16 | 1,
        0,  # nl, nk
        len(params),  # ne, np
        0,  # checksum: none
        10 << 20,  # design size 10pt
    ]
    words += char_info + width_table + height_table + depth_table + [0] + params
    return b"".join(struct.pack(">I", word & 0xFFFFFFFF) for word in words)


# --------------------------------------------------------------------------


def find_ttf_dir(stems):
    candidates = []
    if os.environ.get("CWTEXQ_TTF_DIR"):
        candidates.append(os.environ["CWTEXQ_TTF_DIR"])
    home = os.path.expanduser("~")
    candidates.append(os.path.join(home, "Library/Application Support/TeXNova/CJK Fonts"))
    candidates += [os.path.join(home, "Library/Fonts"), os.path.join(home, "Library/Fonts/cwtexttf"), "/Library/Fonts"]
    candidates += sorted(glob.glob(os.path.join(home, "Downloads/cwtex-q-fonts-TTFs-0.42*/ttf")))
    for directory in candidates:
        if locate(directory, stems[0]):
            return directory
    return None


def locate(directory, stem):
    """DIR/stem.ttf, or DIR/stem.ttf/stem.ttf (one folder per font)."""
    path = os.path.join(directory, stem + ".ttf")
    if os.path.isdir(path):
        path = os.path.join(path, stem + ".ttf")
    return path if os.path.isfile(path) else None


def license_files(directory, extra):
    """The license files next to the TTFs, in their parent, in `extra`
    (--license-dir or $CWTEXQ_LICENSE_DIR), or in a v0.42 release folder
    in ~/Downloads: the first copy of each name."""
    bases = [directory, os.path.dirname(directory.rstrip("/"))] + extra
    bases += sorted(glob.glob(os.path.join(os.path.expanduser("~"), "Downloads/cwtex-q-fonts-TTFs-0.42*")))
    found = []
    for base in bases:
        for name in LICENSE_FILES:
            path = os.path.join(base, name)
            if os.path.isfile(path) and name not in [os.path.basename(p) for p in found]:
                found.append(path)
    return found


def build_family(out, key, path, zh, planes_wanted, measure, any_version):
    stem = FAMILIES[key][1 if zh else 0]
    weight = FAMILIES[key][2]
    family = "cw" + key + ("zh" if zh else "")
    prefix = family + "u"
    started = time.perf_counter()
    font = TrueType(path)
    if font.sha256 != SHA256[stem] and not any_version:
        sys.exit(f"{path}: SHA-256 {font.sha256} is not cwTeX Q v0.42's (--any-version converts it anyway)")
    version = font.names.get(5, "").replace("Version ", "").split(";")[0].strip() or "0"
    notice = (
        f"Converted to Type 1 by TeXNova from {stem}.ttf {version}. "
        + font.names.get(0, "").replace("\n", " ").replace("\r", " ")
    )
    stats = ErrorStats() if measure else None
    planes = {}
    for unicode, glyph in font.cmap.items():
        if unicode > 0xFFFF or unicode < 0x20 or 0x7F <= unicode < 0xA0:
            continue
        if planes_wanted is not None and unicode >> 8 not in planes_wanted:
            continue
        planes.setdefault(unicode >> 8, {})[unicode & 0xFF] = (unicode, glyph)
    converted = {}
    files = []
    map_lines = []
    total_glyphs = 0
    for plane in sorted(planes):
        name = f"{prefix}{plane:02x}"
        glyphs = {}
        for code, (unicode, glyph) in planes[plane].items():
            if glyph not in converted:
                converted[glyph] = convert_glyph(font, glyph, stats)
            glyphs[code] = (unicode, converted[glyph])
        total_glyphs += len(glyphs)
        boxes = [g.box for _, g in glyphs.values() if g.box != (0, 0, 0, 0)] or [(0, 0, 0, 0)]
        box = (min(b[0] for b in boxes), min(b[1] for b in boxes), max(b[2] for b in boxes), max(b[3] for b in boxes))
        outputs = {
            name + ".pfb": type1_program(name, family, weight, notice, version, glyphs, box, font),
            name + ".afm": afm(name, family, weight, notice, version, glyphs, box, font),
            name + ".tfm": tfm(glyphs),
        }
        for file_name, data in outputs.items():
            with open(os.path.join(out, file_name), "wb") as handle:
                handle.write(data)
            files.append(file_name)
        map_lines.append(f"{name} {name} <{name}.pfb")
    with open(os.path.join(out, family + ".map"), "w") as handle:
        handle.write("% pdfTeX map for the cwTeX Q Type 1 subfonts made by cwtexq-type1.py\n")
        handle.write("\n".join(map_lines) + "\n")
    # The family and Gen-1's aliases of it, each its own C70 family on the
    # same subfonts.
    for name in [family] + FAMILIES[key][5 if zh else 4]:
        fd = f"""% CJKutf8 font definition for {FAMILIES[key][3]}: the Type 1 subfonts
% {prefix}<plane> that TeXNova's cwtexq-type1.py made from {stem}.ttf {version}.
\\ProvidesFile{{c70{name}.fd}}
\\ifdefined\\pdfmapfile\\ifnum\\pdfoutput>0 \\pdfmapfile{{+{family}.map}}\\fi\\fi
\\DeclareFontFamily{{C70}}{{{name}}}{{\\hyphenchar \\font\\m@ne}}
\\DeclareFontShape{{C70}}{{{name}}}{{m}}{{n}}{{<-> CJK * {prefix}}}{{\\CJKnormal}}
\\DeclareFontShape{{C70}}{{{name}}}{{bx}}{{n}}{{<-> CJKb * {prefix}}}{{\\CJKbold}}
\\endinput
"""
        with open(os.path.join(out, f"c70{name}.fd"), "w") as handle:
            handle.write(fd)
        files.append(f"c70{name}.fd")
    files.append(family + ".map")
    elapsed = time.perf_counter() - started
    report = {
        "family": family,
        "cjk_family": family,
        "aliases": FAMILIES[key][5 if zh else 4],
        "subfont_prefix": prefix,
        "source": {"file": stem + ".ttf", "sha256": font.sha256, "version": version, "units_per_em": font.units_per_em},
        "planes": [f"{plane:02x}" for plane in sorted(planes)],
        "glyphs": total_glyphs,
        "outlines": len(converted),
        "seconds": round(elapsed, 2),
        "bytes": {
            kind: sum(os.path.getsize(os.path.join(out, f)) for f in files if f.endswith(kind))
            for kind in (".pfb", ".afm", ".tfm", ".map", ".fd")
        },
    }
    if stats:
        report["outline_error"] = stats.summary()
    return report, files


def main():
    args = sys.argv[1:]
    if not args or args[0].startswith("-"):
        sys.exit(__doc__)
    out = args.pop(0)
    ttf_dir, zh, planes, measure, keys = None, False, None, False, []
    license_dir, any_version = None, False
    while args:
        arg = args.pop(0)
        if arg == "--ttf-dir":
            ttf_dir = args.pop(0)
        elif arg == "--zh":
            zh = True
        elif arg == "--planes":
            planes = {int(p, 16) for p in args.pop(0).split(",") if p}
        elif arg == "--measure":
            measure = True
        elif arg == "--license-dir":
            license_dir = args.pop(0)
        elif arg == "--any-version":
            any_version = True
        elif arg in FAMILIES:
            keys.append(arg)
        else:
            sys.exit(f"unknown argument {arg}\n\n{__doc__}")
    keys = keys or list(FAMILIES)
    stems = [FAMILIES[key][1 if zh else 0] for key in keys]
    ttf_dir = ttf_dir or find_ttf_dir(stems)
    if not ttf_dir:
        sys.exit("no cwTeX Q TTF directory: pass --ttf-dir or set CWTEXQ_TTF_DIR")
    os.makedirs(out, exist_ok=True)
    manifest_path = os.path.join(out, "cwtexq-manifest.json")
    manifest = {"tool": "cwtexq-type1.py", "tool_version": TOOL_VERSION, "families": {}, "files": {}}
    if os.path.exists(manifest_path):
        with open(manifest_path) as handle:
            manifest = json.load(handle)
    licenses = []
    extra = [d for d in (license_dir, os.environ.get("CWTEXQ_LICENSE_DIR")) if d]
    found = [p for p in license_files(ttf_dir, extra) if not zh or os.path.basename(p) in ("OFL.txt", "README.md")]
    missing = [name for name in REQUIRED_LICENSES[zh] if name not in [os.path.basename(p) for p in found]]
    if missing:
        sys.exit(f"license files {', '.join(missing)} not found: pass --license-dir (the v0.42 release folder)")
    for path in found:
        shutil.copyfile(path, os.path.join(out, os.path.basename(path)))
        licenses.append(os.path.basename(path))
    for key, stem in zip(keys, stems):
        path = locate(ttf_dir, stem)
        if not path:
            sys.exit(f"{stem}.ttf not found in {ttf_dir}")
        report, files = build_family(out, key, path, zh, planes, measure, any_version)
        report["license"] = (
            "SIL Open Font License 1.1 (OFL.txt)" if zh else "GPL-2.0-or-later with font embedding exception (copying.txt, license.txt)"
        )
        manifest["families"][report["family"]] = report
        for name in files + licenses:
            with open(os.path.join(out, name), "rb") as handle:
                data = handle.read()
            manifest["files"][name] = {"bytes": len(data), "sha256": hashlib.sha256(data).hexdigest()}
        summary = f"{report['family']}: {report['glyphs']} glyphs in {len(report['planes'])} planes, {report['seconds']} s"
        if "outline_error" in report:
            error = report["outline_error"]
            summary += f", outline error max {error['max_units']} rms {error['rms_units']} (1/1000 em)"
        print(summary)
    manifest["licenses"] = sorted(set(manifest.get("licenses", [])) | set(licenses))
    with open(manifest_path, "w") as handle:
        json.dump(manifest, handle, indent=1, sort_keys=True)
        handle.write("\n")


if __name__ == "__main__":
    main()
