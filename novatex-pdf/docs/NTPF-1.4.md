# NTPF 1.4 — the NovaTeX page format

NTPF is how a typesetting engine hands a finished job to `novatex-pdf`, the
PDF backend. It describes what a DVI or XDV file describes — positioned
characters, rules and specials on pages — plus the PDF-level state that
pdfTeX keeps in its object table and catalog, in the vocabulary of the
pdfTeX manual. The engine has done all typesetting; the backend only
writes PDF. Nothing flows back except "done" (with the PDF) or an error.

Version 1.4. Minor versions only add message kinds or trailing fields;
a backend ignores trailing payload bytes it does not know. 1.1 adds the
job's own object numbers (§3.11). 1.2 adds RENDER's range glyphs
(§3.10). 1.3 adds the fonts' resource names, copied and expanded fonts,
fonts the PDF names without embedding them, the numbers of the fonts an
included PDF page brings (§3.12), outlines' actions and titles as
structure, and forms that carry their own marks (§3.13). 1.4 adds pages'
transparency groups and pdfTeX's own keys for included pages and the
document information (§3.14).

The PDF behaviour 1.3 and 1.4 specify was measured against pdfTeX of TeX Live
2026. The measurements are kept as fixtures: a TeX input and the parts of
pdfTeX's PDF it is checked against, in `tests/fixtures/ntpf12/` of the
backend's source (`name.tex`, `name.expected`), the included PDF pages
used in §3.12.5, the inputs of §3.13 in `tests/fixtures/ntpf13/`, and those of §3.14 in
`tests/fixtures/ntpf14/`.

## 1. Process and transport

    novatex-pdf --serve              # NTPF on stdin, replies on stdout
    novatex-pdf job.ntpf -o out.pdf  # replay a recorded stream (last RENDER)
    novatex-pdf job.xdv -o out.pdf   # an XDV file; TFMs, map and fonts via kpsewhich
    novatex-pdf --version

- One backend process serves any number of jobs, one at a time. A caller
  that wants parallel renders starts several processes.
- The backend reads messages until `QUIT` or end of input. It answers
  `HELLO`, `RENDER` and any message it cannot accept; it never writes
  anything else. A caller may therefore write a whole job before reading.
- stderr is diagnostics only.
- A backend that crashes or hangs can be killed and restarted at any time;
  it keeps no state on disk. The caller resends its blobs and the job.

## 2. Framing and values

A message is `kind:u8  length:u32  payload[length]`.

Inside a payload, integers are little-endian. Types used below:

| Type | Encoding |
|---|---|
| `u8 u16 u32 u64 i32` | fixed width, little-endian |
| `f32` | IEEE 754 bits as `u32` |
| `flag` | `u8`, 0 or 1 |
| `bytes` | `length:u32` then the bytes |
| `opt<T>` | `flag`; T follows when 1 |
| `list<T>` | `count:u32` then T, count times |
| `sp` | `i32`, TeX scaled points (2^-16 pt) |
| `blob` | `u32`, the id of a blob (§3.2) |

## 3. Engine → backend

| Kind | Name | Payload |
|---|---|---|
| 0x01 | HELLO | `"NTPF"`, major `u16`, minor `u16` |
| 0x02 | BLOB | id `u32`, data `bytes` |
| 0x03 | FORGET | `list<u32>` blob ids |
| 0x10 | JOB | empty: forget the job (not the blobs) |
| 0x11 | SETTINGS | §3.3 |
| 0x12 | FONT | §3.4 |
| 0x13 | TYPE1 | §3.5 |
| 0x14 | VF | §3.6 |
| 0x15 | NATIVE | §3.7 |
| 0x16 | OBJECT | §3.8 |
| 0x17 | TRUNCATE | `u32` n: keep objects 1..n |
| 0x18 | PAGE | §3.9 |
| 0x19 | DROP | `u32` n: keep pages 0..n-1 |
| 0x1A | FONT_ATTR | font `u32`, `bytes`: the font's `\pdffontattr` |
| 0x1B | FONT_EXPAND | §3.12.3 (1.3) |
| 0x1C | FONT_FILE_OBJECTS | §3.12.5 (1.3) |
| 0x1D | TYPE1_NAMED | §3.12.4 (1.3) |
| 0x20 | RENDER | §3.10 |
| 0x7F | QUIT | empty |

### 3.1 Handshake

The first message is HELLO. The backend answers HELLO_REPLY with its own
major and minor version, or ERROR when the major version differs.

The engine sends the newest minor version it speaks; the backend accepts
any minor version of its major. A backend of an older minor version
ignores the trailing fields it does not know, so the engine reads the
minor version in HELLO_REPLY before it relies on one: the numbering of
§3.11 needs a backend of 1.1 or later, and an engine that needs it stops
with an error when the backend's minor version is 0.

The job's minor version is the lower of the two. A message kind or
trailing field of a minor version is sent only when the job's minor
version is at least that one: the engine sends FONT_EXPAND,
FONT_FILE_OBJECTS, TYPE1_NAMED and the 1.3 trailing fields of §3.12 only
when the backend answered 1.3 or later. A backend of 1.3 answers ERROR 14
to a 1.3 message kind in a job of minor version 0, 1 or 2, and reads 1.3
trailing fields only in a job of 1.3, where they are required (§3.12.1).
A 1.1 job gives the same bytes from a 1.3 backend as from a 1.1 one.
Likewise the engine sends the 1.4 trailing fields of §3.14 only in a job
of 1.4 or later, where they are required; a job of 1.3 or earlier gives
the same bytes from a 1.4 backend as from a 1.3 one.

### 3.2 Blobs

Large byte strings — font programs, encoding files, VF files, image files,
glyph lists — travel once per process as BLOBs and are named by id
afterwards. Ids are the caller's choice; a BLOB with a used id replaces it.
Blobs outlive JOB; FORGET drops them.

### 3.3 SETTINGS

The job-level state, read at RENDER:

| Field | Type | Meaning |
|---|---|---|
| engine | `u8` | 0 pdfTeX mode (pages as pdfTeX writes them), 1 XeTeX mode (pages as XeTeX's XDV driver writes them) |
| paper | 4 × `sp` | width, height, horizontal and vertical origin, for RENDER mode 1; a zero width or height means "the page's box plus both origins" |
| unicode table | `u8` + … | for RENDER mode 1: 0 none; 1 `blob` with the text of glyphtounicode.tex; 2 `list<(bytes, bytes)>` glyph name → code points |
| gentounicode | `flag` | `\pdfgentounicode` > 0 at the end of the job |
| infoomitdate | `flag` | `\pdfinfoomitdate` > 0 |
| pdfTeX date | `bytes` | `D:YYYYMMDDHHmmSS` + zone, for /CreationDate and /ModDate |
| XeTeX-mode date | `bytes` | the same instant as XeTeX's XDV driver writes /CreationDate |
| XDV comment | `bytes` | ` XeTeX output YYYY.MM.DD:HHMM` |
| image options | `flag flag i32 i32` | `\pdfimagehicolor`, `\pdfimageapplygamma`, `\pdfgamma`, `\pdfimagegamma` |
| pagesattr | `bytes` | `\pdfpagesattr` |
| catalog | `bytes` | `\pdfcatalog` text |
| info | `bytes` | `\pdfinfo` text |
| names | `bytes` | `\pdfnames` text |
| trailer | `bytes` | `\pdftrailer` text |
| openaction | `opt<i32>` | object of `\pdfcatalog … openaction` |
| first outline | `i32` | object of the first top-level `\pdfoutline`, 0 for none |
| color stacks | `list<(bytes, u8, flag)>` | every stack from 0: initial value, literal mode, `page` |
| glyph to unicode | `list<(bytes, bytes)>` | `\pdfglyphtounicode` pairs |
| glyph lists | `list<blob>` | texglyphlist.txt, pdfglyphlist.txt, glyphlist.txt (XeTeX ToUnicode) |

### 3.4 FONT

A TFM font as the engine loaded it, at its size. The id is the engine's
choice and is fixed per font in a job; it is not TeX's internal font number.

`id u32`, checksum `4 bytes`, design size `sp`, size `sp`, then for each code
0–255 `opt<(width sp, height sp, depth sp)>`, `list<sp>` parameters, 256 ×
italic correction `sp`, 256 × (tag `u8`, remainder `u8`), `list<4 bytes>`
extensible recipes, 256 × width as the TFM's fix_word `i32`.

These are exactly the TFM's char_info and param tables after loading, including later `\fontdimen` assignments.

### 3.5 TYPE1

The Type 1 program of a FONT, in the order the PDF should list them.

`font u32`, `afm flag`, program `blob` (PFB), `opt<blob>` text (the AFM
when `afm`, else the map line's encoding file), `opt<bytes>` TFM name
(for `tfm:<name>/<glyph>` ToUnicode lookups), whole `flag` (a map line's
`<<`: embed the whole program, not a subset).

### 3.6 VF

A virtual font: its characters are set as their VF packets.

`font u32`, VF file `blob`, `list<opt<u32>>` the FONT of each `fnt_def` of
the VF in order, at the size the VF scales it to (absent for one no packet
of the job selects).

### 3.7 NATIVE

An OpenType/TrueType font of XeTeX's (XDV `define_native_font`).

key `u64` (fixed per font in a job), file name `bytes`, face index `u32`,
point size `f32`, extend `f32`, slant `f32`, embolden `f32`, RGBA `u32`,
vertical `flag`, colored `flag`, program `blob`.

### 3.8 OBJECT

An entry of pdfTeX's object table, which the engine numbers as pdfTeX does.
`number u32` (from 1), then a kind:

| Kind | Primitive | Fields |
|---|---|---|
| 1 | `\pdfobj` | `opt<bytes>` content (absent while reserved), stream `flag`, attr `bytes` |
| 2 | an annotation's number (`\pdfannot`, each part of a `\pdfstartlink`) | — (§3.13.3) |
| 3 | `\pdfximage` | attr `bytes`, image index `i32` (n of /Im*n*), width, height, depth `sp`; file name `bytes`, file `blob`, page `i32`, `opt<bytes>` named destination, colorspace object `i32`, page box `u8` (1 media … 5 art; any other value: crop; only a PDF page uses it, a PNG or JPEG ignores it), `list<(bytes, opt<map font>)>`: for each /BaseFont of the included page's fonts, the entry the job's map files and map lines give it (map font = PostScript name `bytes`, program `blob`, `opt<i32>` flags, subset `flag`) |
| 4 | `\pdfxform` | box handle `u32` (the engine sends 0; the backend ignores it), attr `bytes`, resources `bytes`, form index `i32` (n of /Fm*n*), width, height, depth `sp`; 1.3: §3.13.2 |
| 5 | a direct object | `bytes` (an outline's action or title, the open action); 1.3: §3.13.1 |
| 6 | `\pdfoutline` | action, title, count `i32`, attr `bytes`, prev, next, first, last, parent `i32` |
| 7 | a page's object | page number `i32` |
| 8 | a destination's object | dest id (§3.9) |

### 3.9 PAGE

`index u32` (from 0), the page's extent `2 × sp`: the shipped box's width plus
its horizontal offset, and its height + depth plus its vertical offset
(what a zero page width or height is computed from),
`opt<(page width, page height, h origin, v origin sp, pageattr bytes,
pageresources bytes)>` — the page's `\pdfpagewidth` … `\pdfpageresources`,
absent for a page shipped with `\pdfoutput` ≤ 0 — then the page's marks
and box extents:

`list<mark>`, then `list<(u32, u32)>`: for each box shipped (each DVI
`push … pop`), the range of mark indices it drew.

Positions `h`, `v` are `sp` from the page's top-left reference point, `v`
growing downward, as DVI's.

| Tag | Mark | Fields |
|---|---|---|
| 1 | set_char | h, v, font `u32`, code `u8` |
| 2 | set_rule | h, v (bottom left), width, height |
| 3 | xxx (`\special`) | h, v, `bytes` |
| 4 | a pdfTeX whatsit | h, v, then: 0 other (no output); 1 `\pdfliteral` mode `u8` (0 origin, 1 page, 2 direct) `bytes`; 2 `\pdfcolorstack` stack `i32`, command `u8` (0 set, 1 push, 2 pop, 3 current), `bytes`; 3 `\pdfsetmatrix` `bytes`; 4 `\pdfsave`; 5 `\pdfrestore` |
| 5 | `\pdfrefximage` | h, v (lower left), object `i32`, width, height |
| 6 | `\pdfrefxform` | h, v (the form's lower left: the box's left edge, its baseline plus its depth), object `i32`, `list<mark>` the form's own marks (empty in 1.3, §3.13.2) |
| 7 | annotation | `opt<i32>` object (its OBJECT 2; absent: a number of the backend's, §3.13.3), rectangle 4 × `sp` (left, top, right, bottom), then 0 `\pdfannot` text `bytes`, or 1 link: attr `bytes`, action |
| 8 | `\pdfdest` | dest id, kind `u8` (0 xyz + `opt<i32>` zoom, 1 fit, 2 fith, 3 fitv, 4 fitb, 5 fitbh, 6 fitbv, 7 fitr), h, v, rectangle 4 × `sp` |
| 9 | `\pdfsavepos` | h, v |
| 10 | native glyphs (XDV glyph array) | h, v, NATIVE key `u64`, `list<(glyph id u16, cluster u16, x sp, y sp)>` |

A dest id is `u8` 0 + `i32` (`num`) or 1 + `bytes` (`name`).
An action (`\pdfstartlink … <action spec>`) is: 0 `user` `bytes`; 1 `goto`
`opt<bytes>` file, dest id, newwindow `u8`; 2 `goto page` `opt<bytes>` file,
page `i32`, `bytes` view, newwindow `u8`; 3 `thread` `opt<bytes>` file,
dest id. Newwindow is 0 when the action names neither, 1 `newwindow`,
2 `nonewwindow`; the action has `/NewWindow true` or `/NewWindow false`
only with a file.

A form's own marks are in the form's coordinates: `h` from the box's left
edge and `v` down from its top edge, so the baseline is at `v` = height.
A tag 6 among them is placed in these coordinates. Tag 6's position, the
form's coordinates and newwindow's values hold for every minor version
(so since 1.1; NTPF 1.1.2 and 1.1.3 state them).

Links that cross lines arrive already split, one annotation per part.

### 3.10 RENDER

`mode u8`, first page `u32`, end page `u32` (exclusive), `opt<bytes>` sink,
then (1.2, may be left out) range glyphs `flag`, 0 when left out.

- Mode 0: the document as pdfTeX (or, for engine 1, XeTeX's XDV driver) writes it,
  pages first..end only. Fonts are chosen over all pages, so the pages look
  as they do in the whole document; color stacks start as the earlier
  pages left them; `\pdfpageref` and links outside the range become null
  or the first page. A preview can swap these pages into a full PDF.
- Mode 1: all pages on the SETTINGS paper with the SETTINGS unicode table
  and none of the document state (INITEX or plain TeX without pdfTeX's
  page parameters). Its dates are the fixed time INITEX starts with: noon, 4 July 1776, UTC.

Range glyphs 1 is for previews, in mode 0 of a pdfTeX-mode job; mode 1
and engine 1 ignore it. Each Type 1 font's subset then holds only the
glyphs pages first..end show, and the font dictionary's /FirstChar,
/LastChar, /Widths, /Encoding /Differences and /ToUnicode cover only the
codes they show. Everything else is as with 0: which fonts share a
descriptor and a program, which font's TFM gives a shared descriptor's
metrics (chosen by the whole document's order of first use, as with 0),
the font dictionaries' numbers, the pages' content, color stacks, links, destinations and other
objects. The pages look the same; the bytes are not pdfTeX's, and subset
tags change with the glyphs. An engine writing the whole document as
pdfTeX does never sends 1. An engine sends the field only when the job's
minor version is 2 or later (§3.1); that a backend of 1.0 or 1.1 ignores
it (and writes the whole document's subsets, which is still correct) is
tolerance, not a rule an engine may rely on. The field makes no error.

Sink absent: the PDF comes back inline in DONE. Sink present: a file path
(UTF-8) the backend writes the PDF to.

Object numbers 1..n are the job's own, written as the job numbered them;
the backend numbers its own objects (catalog, page tree, fonts, …) after
them. The same job always gives the same bytes. In 1.0 a number of 1..n
the backend writes nothing for is written as `null`; with §3.11 it is free.

### 3.11 The job's numbers (1.1)

pdfTeX numbers more objects while it ships pages than its object table
holds: each page's resources dictionary and content stream, a font
dictionary at a font's first use, a /Pages node every six pages, a form's
resources dictionary at its first reference, the objects an image's
writing makes. A job that numbers these as pdfTeX does (so `\pdflastobj`,
`\pdfpageref` and the rest match pdfTeX's) gives them with trailing fields:

| Message | Trailing fields |
|---|---|
| SETTINGS | last `u32`: the job's highest number, used or not; `opt<bytes>` ID: the trailer's /ID value, written as it is after `/ID` (absent: no /ID; see below) |
| PAGE | resources `u32`, contents `u32`, `opt<u32>` the /Pages node this page starts |
| FONT | the font dictionary `u32`; the FONTs of one TFM at several sizes give the same one |
| TYPE1 | `flag` `\pdfnobuiltintounicode`: the dictionary has no /ToUnicode |
| OBJECT 3 | `list<u32>`: the numbers the image's writing takes, in the order it takes them |
| OBJECT 4 | resources `u32`: 0 when the job writes no resources dictionary for the form (the form is not written; a written form given 0 has its resources inline) |

SETTINGS' `last` turns the numbering on for the job; then every PAGE must
carry its fields, and page 0 starts a node. With it the backend:

- writes nothing under a number of 1..last it was not given content or a
  role for: those are free (`0000000000 65535 f`), as in pdfTeX;
- writes each page's resources as their own dictionary, under its number,
  and the page's stream under its contents number;
- makes pdfTeX's page tree: a page that starts a node opens a leaf, which
  holds it and the pages up to the next such page; the backend groups
  leaves six to a parent, and parents six to theirs, up to one root (a
  single leaf is the root), and numbers those after `last`; the root has
  `\pdfpagesattr`;
- writes a font's dictionary under its number, and a form's resources
  dictionary under its number;
- takes an image's numbers, in order, for the objects writing it makes
  (palette, soft mask, an included PDF's objects and the ones they refer
  to); numbers left over are free, and objects beyond them get numbers
  after `last`.

Font descriptors, font files, ToUnicode streams, the catalog, outlines'
root, the name tree, the info dictionary and parents of leaves are the
backend's, after `last` (in 1.3, except the descriptors of §3.12.5).
Every OBJECT 1 with content is written; the job sends only the objects
pdfTeX writes. Destinations and `\pdfpageref` pages not shipped keep the
1.0 treatment.

The ID is the engine's: pdfTeX writes `/ID [<H> <H>]`, the same 32
upper-case hexadecimal digits twice, and the engine computes them. The
engine sends the whole value, brackets, angle brackets and the space
included, as ASCII; the backend writes `/ID `, then these bytes as they
are, and computes nothing.

### 3.12 Font resources (1.3)

Below, *size* is a font's size in sp; R(x, n, d) is x·n/d rounded to the
nearest integer, halves away from zero; Q(x, m, k) is x/m in units of
10^−k, rounded to the nearest. Numbers in a content stream are compared by
value: `1.02` and `1.020` are the same.

#### 3.12.1 Trailing fields

In a job of minor version 3 these fields are required, after the 1.1
ones:

| Message | Trailing fields |
|---|---|
| FONT | the font dictionary `u32` (0 when the job does not number, §3.11), then name `u32`: the *n* of the font's resource name /F*n*, not 0 |
| TYPE1 | the 1.1 `flag`, then `opt<bytes>` file: the font file as the map line names it, byte for byte (`cmr10.pfb`) |
| OBJECT 3 | the 1.1 `list<u32>` (empty when the job does not number), then `list<replaced font>` (§3.12.5) |

#### 3.12.2 Resource names and copied fonts

A page's or form's /Font dictionary lists each font as /F*n* with its
FONT's name, one entry per name, in the order the content stream first
selects the name. FONTs with one font dictionary have one name: a TFM at
several sizes, and copies of a font (`\pdfcopyfont`), which the engine
sends as FONTs of their own with the original's dictionary and name.

In a BT block the backend writes `/F`*n* *size* `Tf` only when the name or
the size differs from the last Tf of the block. A change of FONT always
ends the current TJ array and starts a new one, also when the name and
size stay: a copy that follows its original starts a new `[…]TJ` without
a Tf.

Fixture `names` (`\a`, `\b` = `\a` at 12pt, `\c` another font, `\x` a
copy of `\a`; `\a A\b B\c C\a D\x E\a F\x G`):

    /F1 9.9626 Tf 72 761.72 Td [(A)]TJ/F1 11.9552 Tf [(B)]TJ/F3 9.9626 Tf [(C)]TJ/F1 9.9626 Tf [(D)]TJ [(E)]TJ [(F)]TJ [(G)]TJ

Fixture `order` (`\c C\d D\a A` with names 2, 3, 1): the page's
resources are `/Font << /F2 4 0 R /F3 5 0 R /F1 6 0 R >>`.

#### 3.12.3 FONT_EXPAND

`id u32`, base `u32`, amount `i32`: font *id* is FONT *base* expanded by
*amount* thousandths (`\pdffontexpand`, font expansion of
`\pdfadjustspacing`). The amount is not 0 and −1000 < amount ≤ 1000;
otherwise ERROR 14. The base is a FONT with a TYPE1 or TYPE1_NAMED; it is
sent as a FONT, the expanded fonts only as FONT_EXPAND.

The expanded font has the base's glyphs with each width, italic
correction and kern w made R(w, 1000 + amount, 1000). It has the base's
font dictionary, name and program: the PDF shows its glyphs in the base's
dictionary, which lists the base's widths. Its glyphs count as the
base's for the subset and /Widths.

With f = 1000 + amount of the font being set, and the text matrix's own
scale (1000 while no expanded font has set it; a BT sets it to 1000):

- While f or the matrix's scale differs from 1000, a glyph that does not
  continue the TJ is placed with `f/1000 0 0 1 x y Tm`: x and y from the
  page's origin in bp, not relative to the line, and the matrix's scale
  becomes f. A font of f = 1000 after an expanded one so writes
  `1 0 0 1 x y Tm`. Otherwise the backend places glyphs as in 1.1.
- A glyph continues the TJ when it is on the same line, its FONT is the
  previous glyph's, and the adjustment below is under 32768 in magnitude.
- The adjustment for a gap of d sp from the current point is
  Q(R(d, 1000, f), size, 3), written as in 1.1. The current point then
  moves by R(R(size, |adjustment|, 1000), f, 1000) sp, with the
  adjustment's sign.
- A glyph of width w (the expanded width) moves the current point by
  R(R(size, Q(R(w, 1000, f), size, 4), 10000), f, 1000) sp.

RENDER mode 1 does the same.

Fixture `expand` (cmr10 expanded by 20, a line in an unexpanded `\hbox`
between two expanded lines):

    /F1 9.9626 Tf 1.02 0 0 1 72 763.082 Tm [(A)109(V)109(A)109(V)-98(W)]TJ 1 0 0 1 72 751.127 Tm [(A)111(V)111(A)111(V)]TJ 1.02 0 0 1 72 739.172 Tm [(A)109(V)109(A)109(V)-98(W)]TJ

Fixture `expand-ship` in `tests/fixtures/ntpf13/` (an
interword glue and a kern in an expanded line, with pdfTeX's content
stream `expand-ship.content`):

    1.02 0 0 1 72 78.808 Tm [(aaaa)-325(aaaa)]TJ 1.02 0 0 1 72 72 Tm [(aaaa)-294(A)109(V)]TJ

An expanded virtual font is not supported: a FONT_EXPAND whose base has
a VF gives ERROR 10 ("an expanded virtual font"). The engine sends such a
font's glyphs as 1.1 does, as glyphs of the base FONT at their positions.

#### 3.12.4 TYPE1_NAMED

`font u32`, PostScript name `bytes`, `opt<i32>` flags, `opt<blob>`
encoding file, `opt<bytes>` TFM name, `flag` `\pdfnobuiltintounicode`.

A map line that names a font without a program (a standard 14 font, or a
name the viewer must supply): the PDF names the font and embeds nothing.
A FONT has one TYPE1 or one TYPE1_NAMED, not both (ERROR 5). The
dictionaries of TYPE1_NAMED fonts come after the TYPE1 ones in the order
of §3.5.

- The font dictionary is a TYPE1's with /BaseFont the PostScript name as
  it is (no subset tag), and /Encoding (the /Differences of the codes
  used) only when there is an encoding file.
- The descriptor has no font file and no /CharSet. Its metrics come from
  the TFM, in thousandths of the size: /Ascent the height of `h`,
  /CapHeight the height of `H`, /Descent minus the depth of `y` (0 when
  that depth is negative), /XHeight the x-height (parameter 5), /StemV the
  width of `.` divided by 3 in sp, the remainder dropped, /ItalicAngle 0,
  /FontBBox [0 Descent quad max(Ascent, CapHeight)] with quad parameter
  6. A glyph the TFM lacks counts 0.
- /Flags: the map line's flags when given; otherwise, for the standard 14
  names, Courier 35, Courier-Bold 262179, Courier-Oblique 99,
  Courier-BoldOblique 262243, Helvetica 32, Helvetica-Bold 262176,
  Helvetica-Oblique 96, Helvetica-BoldOblique 262240, Times-Roman 34,
  Times-Bold 262178, Times-Italic 98, Times-BoldItalic 262242, Symbol 4,
  ZapfDingbats 4; otherwise 34.
- Without an encoding file the font's glyph names are unknown. Then
  `\pdfgentounicode` > 0 with no `\pdfnobuiltintounicode` for the font is
  an error, as in pdfTeX (which stops with "builtin glyph names is
  empty"): ERROR 16 with the PostScript name. With
  `\pdfnobuiltintounicode` the font has no /ToUnicode.

pdfTeX's warnings for such fonts are the engine's to print; the backend
prints none.

Fixture `nonembedded`: Times-Roman with 8r.enc, Helvetica, `Foo-Bar` for
cmr10 and `CMBX10 4` for cmbx10, each showing `AB.`; Helvetica's
descriptor:

    << /Type /FontDescriptor /FontName /Helvetica /Flags 32 /FontBBox [0 -213 1000 712] /Ascent 712 /CapHeight 712 /Descent -213 /ItalicAngle 0 /StemV 93 /XHeight 523 >>

Fixtures `tounicode` (ERROR 16) and `tounicode-off` (no /ToUnicode).

#### 3.12.5 Included pages' fonts

An included PDF page's Type 1 font whose program is embedded and whose
/BaseFont the map gives a program for (OBJECT 3's map fonts) is
*replaced*: pdfTeX writes a new dictionary for it and a descriptor for
the map's program. pdfTeX numbers these when the image is written, and a
document font of the same font file uses the same descriptor. In a job
that numbers (§3.11), 1.3 gives these numbers.

FONT_FILE_OBJECTS: file `bytes`, descriptor `u32`, name `u32`. For a
font file as the map names it (the string TYPE1's file field carries),
the numbers of its descriptor and of the object holding its /FontName,
which the replaced fonts' /BaseFont refers to. The engine sends it
before the RENDER for every file of a replaced font. There is one
descriptor per file string: fonts whose map lines name the same file
share it, whatever their PostScript names.

OBJECT 3's replaced font: source `u32` (the font dictionary's object
number in the included file), dictionary `u32`, encoding `u32`,
descriptor `u32`, name `u32`. The new dictionary and its /Encoding
object take the first two (encoding 0: the backend numbers an /Encoding
it writes after `last`; a number it does not write is free). Descriptor
and name are the FONT_FILE_OBJECTS of the font's file. The engine leaves
these numbers out of the image's 1.1 list, which keeps the image's other
objects in their order; the backend drops any of them that the list
holds. A source that is not a replaced font of the page, a
dictionary, descriptor or name of 0, or replaced fonts in a job that does
not number, give ERROR 14.

A document font (TYPE1) whose file field names a file of
FONT_FILE_OBJECTS that a replaced font uses has that descriptor: its
dictionary's /FontDescriptor is the descriptor's number, its /BaseFont
the descriptor's /FontName, and the descriptor's subset has the glyphs
of both. The descriptor is written as for the replaced fonts, from the
program. This holds whether the document font is used before, on or
after the page that includes the image.

The program is subset to the glyphs the replaced fonts' /CharSet lists
and the document fonts show, and the subset tag follows from them as for
document fonts. A replaced font without /CharSet adds no glyphs; a file
only such fonts use is subset to no glyphs, with `/CharSet ()`.

Fixture `one.pdf` (font object 7, `ABCDEF+CMR10`, map line
`cmr10 CMR10 <cmr10.pfb`), included after `\x A` (cmr10) on the same
page. pdfTeX numbers 1 the image, 2 a `\pdfobj`, 3 the page's resources,
4 the page, 5 its contents, 6 cmr10's dictionary, 7 the page tree, 8–14
the image's objects, 15 a `\pdfobj`. The job sends:

    FONT_FILE_OBJECTS "cmr10.pfb" 9 14
    OBJECT 3 … list<u32> [8 12 13]
               list<replaced font> [(7, 11, 10, 9, 14)]

and the PDF has dictionary 11 with `/FontDescriptor 9 0 R /BaseFont 14
0 R /Encoding 10 0 R`, object 14 `/GBZLEI+CMR10`, descriptor 9 with
`/FontName /GBZLEI+CMR10` and `/CharSet (/A)`, and dictionary 6 with
`/FontDescriptor 9 0 R /BaseFont /GBZLEI+CMR10`. With `\x A` on page 1
and the image on page 2, the numbers move (descriptor 13, encoding 14,
dictionary 15, name 18) and the rest is the same.

Fixture `twofonts.pdf` (fonts 5 and 6 from cmr10.pfb, 7 from
cmbx10.pfb) on page 1, then `one.pdf` and `direct.pdf` on page 2:

    FONT_FILE_OBJECTS "cmr10.pfb" 9 18
    FONT_FILE_OBJECTS "cmbx10.pfb" 14 21
    twofonts.pdf: [17 19 20], [(5, 11, 10, 9, 18), (6, 13, 12, 9, 18), (7, 16, 15, 14, 21)]
    one.pdf:      [26 29 30], [(7, 28, 27, 9, 18)]
    direct.pdf:   [],         [(5, 32, 31, 9, 18)]

Two descriptors: 9 (`/YHUNPG+CMR10`, `/CharSet ()`) for every cmr10.pfb
font and 14 (`/REQGIH+CMBX10`, `/CharSet ()`) for cmbx10.pfb.

#### 3.12.6 Limits of novatex-pdf 1.3

Where this backend and pdfTeX differ in 1.3:

- An expanded virtual font gives ERROR 10 (§3.12.3).
- Fonts that only immediate forms no page shows use count as used after
  every page's fonts; pdfTeX counts them when the form is made. This
  changes which TFM gives a shared descriptor's metrics, and the order of
  the backend's own numbers when the job does not number.
- An included font whose encoding the backend cannot derive keeps its
  own /Encoding, and its encoding number is free (`direct.pdf`: pdfTeX
  writes object 31).
- An included font's new /Encoding can list fewer codes than pdfTeX's
  (`one.pdf`: `[ 65 /A /B ]`, where pdfTeX lists the codes from 32 on),
  and a descriptor made only for included fonts has the /StemV of the
  included font's descriptor (`one.pdf`: 1, pdfTeX 69). Both are as in
  1.1.

### 3.13 Outlines' objects and forms (1.3)

#### 3.13.1 OBJECT 5

In a job of minor version 3 OBJECT 5 is `u8` 0 title `bytes`, or 1 action
(§3.9), in place of the bytes of 1.1; the engine writes no PDF syntax.
The title is the outline's text as TeX's token list gives it; the action
is the outline's or `\pdfcatalog … openaction`'s. The backend writes:

- a title as a PDF string: as it is when it is in parentheses, or is
  `<`, hexadecimal digits of even number, `>`; otherwise in parentheses,
  with no escaping;
- an action as a link's /A (§3.9): a `user` action's text as it is; `goto`
  without a file `<< /S /GoTo /D (name) >>` or `/D n 0 R` (the
  destination's object), `goto page` `/D [p 0 R view]` (the page's
  object); with a file `<< /F (file) [/NewWindow true|false] /S /GoToR
  /D (name) >>` or `/D [page−1 view]`.

Fixture `outline.tex`:

    << /S /GoTo /D (sec) >>
    << /S /GoTo /D 6 0 R >>
    << /S /GoTo /D [10 0 R /Fit] >>
    << /F (f.pdf) /NewWindow true /S /GoToR /D (x) >>
    << /F (f.pdf) /NewWindow false /S /GoToR /D [1 /FitH 3] >>
    (Intro (a) \\ b)   (already)   <FEFF0041>   (Sp)ace)

An outline's OBJECT 6 (any minor version) gives parent 0 for a top-level
outline: the backend numbers the root, after `last`, and makes it their
/Parent. A count of 0 (an outline without children), like a prev, next,
first or last of 0, is left out of the dictionary.

A job of minor version 1 or 2 sends OBJECT 5 as bytes; an engine that
does not write PDF syntax sends no OBJECT 5 or 6 then, and the PDF has no
outlines or open action.

#### 3.13.2 Forms' own marks

In a job of minor version 3 OBJECT 4 ends with the 1.1 resources `u32`
(required; 0 when the job does not number), immediate `flag` (an
`\immediate\pdfxform`), and `list<mark>`: the form's marks, in the
form's coordinates (§3.9). Tag 6 then carries an empty list; the backend
uses the form's own marks wherever tag 6 names it, also inside other
forms. A form is written when a written page or written form shows it,
or when it is immediate (after the pages when no page shows it); others
are not written, as in pdfTeX. A 1.1 or 1.2 job cannot send a form that
no page shows.

Fixture `forms.tex` (forms 1 and 6 unused, 2 immediate and shown by 5,
5 shown by the page): pdfTeX writes forms 2 and 5 only. Fixture
`forms-immediate.tex`: an immediate form no page shows is written, and
its font (cmbx10, dictionary 2) is numbered before the page's (cmr10).

#### 3.13.3 Annotations' numbers

This holds for every minor version, since 1.1 (NTPF 1.1.3 states it).

An OBJECT 2 holds a number for an annotation: a `\pdfannot`, or one part
of a `\pdfstartlink`. The tag 7 mark that names the number writes it,
at its first ship; a second ship of the same number gets a number of the
backend's. A number no mark names is free in a job that numbers, `null`
otherwise. In a job that numbers, every part of a link names its number
(the one pdfTeX gives it) and has its OBJECT 2; a part with no number
gets one of the backend's after `last`.

Fixture `link.tex`: a link broken over three lines; pdfTeX numbers the
first part 2 at `\pdfstartlink` and the others 8 and 9 as the page ships,
after the page's 4, 5, 6 and the font's 7; the page has
`/Annots [ 2 0 R 8 0 R 9 0 R ]`.

The `.expected` file of each fixture in `tests/fixtures/ntpf13/` holds
pdfTeX's objects for it (`make.py`).

### 3.14 Groups and pdfTeX's own keys (1.4)

#### 3.14.1 Trailing fields

In a job of minor version 4 or later these follow the trailing fields of
1.1 and 1.3 and are required. SETTINGS' and PAGE's come after the 1.1
numbering fields, so a job that does not number (§3.11) sends none of
them; OBJECT 3's are sent in every 1.4 job, as OBJECT 3's 1.3 fields are.

| Message | Trailing fields (1.4) |
|---|---|
| SETTINGS | after the ID: banner `opt<bytes>`, the text of the document information's /PTEX.Fullbanner (the backend adds the parentheses); absent when `\pdfsuppressptexinfo` has bit 1 when the job ends; then producer `bytes`, the text of /Producer (the backend adds the parentheses), for example `NovaTeX-3.0.0` |
| PAGE | after the /Pages node: page group `u32` (0: none), then group image `u32`: 0 when the page group is the alpha group (§3.14.3), else the OBJECT 3 of the PDF image whose page's /Group it is |
| OBJECT 3 | after the replaced fonts: alpha group `u32`, nonzero only for a PNG with an alpha channel (colour type 4 or 6); then suppress `u8`, `\pdfsuppressptexinfo` & 14 when the image is first written (§3.14.4) |

ERROR 14: an alpha group for any other image; two images with different
alpha groups; a suppress value with a bit other than 2, 4 and 8; a group
image that is not the OBJECT 3 of a PDF page with a /Group. In XeTeX mode
and in RENDER's mode 1 the backend reads these fields and ignores them.
Page groups, the alpha group, the banner and the producer need a job
that numbers; in
one that does not, the backend ignores OBJECT 3's alpha group and writes
no group. The keys and copies of §3.14.4 are written in every 1.4 job in
pdfTeX mode, mode 0.

#### 3.14.2 Page groups

A page with a page group has `/Group n 0 R` in its dictionary, after the
page attributes and before /Annots. The engine decides which image gives
it: in pdfTeX the first image placed directly on the page, in the order
the page ships, that is a PNG with an alpha channel or a PDF page with a
/Group. Images inside forms give none, and a form's dictionary never has
a /Group (measured: an alpha PNG inside a form, shown or only immediate).

When the group image is a PDF image, its writing normally writes the
group: its 1.1 list holds the number at the group's place (§3.14.4). When
it does not (the image was written before, under another number, as an
immediate image is), the backend writes a copy of that page's /Group at
the page group's number. pdfTeX leaves that number unwritten, so its page
refers to nothing.

#### 3.14.3 The alpha group

A job has at most one alpha group: the number every PNG with an alpha
channel gives in OBJECT 3. The backend writes it once, as these two lines:

```
%PTEX Group needed for transparent pngs
<</Type/Group /S/Transparency /CS/DeviceRGB /I true>>
```

- after the SMask of the first PNG with an alpha channel it writes, even
  when that image is inside a form and no page names the group;
- otherwise, when a page it writes names the alpha group, after the
  pages;
- otherwise not: the number is free.

A PNG with a tRNS chunk and no alpha channel gets an SMask but no group.
When an image's 1.1 list holds the alpha group's number (a PDF page's
group took it), that group is written there when the image is written,
and this dictionary is not; when that image is not written (a range of
pages without it), the dictionary is written by the rules above. In
this case the engine may send 0 as the alpha group in the OBJECT 3 of a
PNG with an alpha channel (some or all of them). 0 is no alpha group: it
counts for neither ERROR 14 nor the job's alpha group, and writing such a
PNG writes no dictionary after its SMask; the dictionary is then written
only when a written page names the number and the image whose group took
it is not written, after the pages. pdfTeX writes both under
the one number. When the number comes from a format file, pdfTeX never
writes the dictionary; this backend writes it by the rules above.

#### 3.14.4 Included pages: pdfTeX's keys and copies

For a PDF image in a 1.4 job the form XObject's dictionary has, after
`/FormType 1`:

- `/PTEX.FileName` with OBJECT 3's file name as a literal string (`\`,
  `(` and `)` escaped, bytes outside printable ASCII as three octal
  digits), unless suppress has bit 2;
- `/PTEX.PageNumber` with the page, unless suppress has bit 4;
- `/PTEX.InfoDict n 0 R`, a copy of the file's /Info, unless suppress has
  bit 8 or the file's trailer has no indirect /Info.

The image's 1.1 list numbers its copies in this order of places in the
list (not of the numbers, which can be in any order): the /Info (when it
is copied), the page's /Group, then the objects the page's resources
refer to. The group is an object of its own even when the file gives it
as a direct dictionary, and takes the number at its place in the list,
whatever the copies of other images: the backend does not look it up
among them. Images of one file may still give the same number at the
group's place (pdfTeX's third and fourth image of one file in a measured
ship-samefile job both give 31); the group is then written once, by the
first image written, where pdfTeX writes it again for each, an allowed
difference. Images of one file (the same file name and the same bytes)
share every other copy: a number the list gives again for an object
copied before is that object, and it is not written again. No number is
written twice. A PNG or JPEG has none of these keys
and ignores suppress.

#### 3.14.5 The document information

In a 1.4 job the information dictionary is written as pdfTeX writes it,
one entry a line, in this order:

```
<<
/Producer (producer)
the \pdfinfo text, as it is
/Creator (TeX)
/CreationDate (date)
/ModDate (date)
/Trapped /False
/PTEX.Fullbanner (banner)
>>
```

- The `\pdfinfo` text is SETTINGS' info bytes as the engine joins them
  (several `\pdfinfo`s with nothing between them); without text its line
  is absent.
- /Producer, /Creator, /CreationDate, /ModDate or /Trapped is left out
  when the text contains the key with its slash anywhere, as bytes, case
  counting: inside a string (`/Author (/Producer)`) and as a prefix
  (`/ProducerX`) too; not `/Author (Producer)`, not `/producer`; `#20` is
  not decoded.
- `\pdfinfoomitdate` > 0 leaves out both dates (a date in the text stays,
  as part of the text).
- /PTEX.Fullbanner only when SETTINGS gives a banner.
- The producer's and the banner's bytes go between the parentheses as
  they are, nothing escaped, as pdfTeX writes its own banner (`(… (TeX
  Live 2026) …)`). So each is printable ASCII (0x20–0x7E) without a
  backslash, and its parentheses balance, no prefix holding more `)` than
  `(`; otherwise ERROR 14.
- So the text's entry wins: a key the text names is written only as the
  text writes it, at the text's place, and no default entry with that key
  is added. Keys the text gives twice are written twice
  (`/Producer (A)/Producer (B)`); the backend removes nothing.

A job of 1.3 or earlier, a job that does not number, XeTeX mode and
RENDER's mode 1 keep the dictionary of 1.3: the text, then the dates, on
one line, and no /Producer, /Creator, /Trapped or banner. The cases are
measured from pdfTeX in `info.dicts`, which `tests/fixtures/ntpf14/` holds
(`@PRODUCER@` and `@BANNER@` stand for the two fields).

#### 3.14.6 Fixtures and limits

`g14.tex` (with `g.pdf`, which has an /Info and a direct page /Group, and
`a.png`, RGBA): pdfTeX numbers g.pdf's image 1, its /Info copy 7 and page
1's group 5; a.png 8, the alpha group 9 (written after the SMask 13);
g.pdf again with `\pdfsuppressptexinfo=14` 14, with no pdfTeX keys, no
/Info copy and its own group 18. `g6.tex` (with `g2.pdf`, whose group is
indirect and has an indirect /CS, and whose resources name an
ExtGState): a.png 1, the alpha group 2, the SMask 11; g2.pdf immediate as
3, whose copies are the /Info 4, the group 2 (the alpha group's number),
the ExtGState 5 and the /CS 6, in that order; its page's group 15, which
pdfTeX never writes; g2.pdf as `p(a)r.pdf` (16: /Info 21, group 20, 22,
/CS 23, file name `(./p\(a\)r.pdf)`) and as `名.pdf` (24: file name
`(./\345\220\215.pdf)`), copied again for each name. Where novatex-pdf
1.4 differs from pdfTeX:

- It copies no /Metadata, /PieceInfo or /SeparationInfo of an included
  page, which pdfTeX copies after the /Info: a page that has them gets
  numbers other than the job's.
- A page group or alpha group pdfTeX leaves unwritten, or writes twice,
  and a group two images of one file share, which pdfTeX writes for
  each, are written once (§3.14.2–§3.14.4).
- In a job of 1.3 or earlier the backend copies no /Info and writes a
  direct /Group inside the form's dictionary, as backends before 1.4 do:
  the copies of a page whose file has an indirect /Info or a /Group are
  numbered otherwise than the job's list says (the numbers left over are
  free).

## 4. Backend → engine

| Kind | Name | Payload |
|---|---|---|
| 0x81 | HELLO_REPLY | `"NTPF"`, major `u16`, minor `u16`, backend version `bytes` |
| 0x90 | DONE | `u8` 0 + PDF `bytes`, or 1 + length `u64` (written to the sink) |
| 0x91 | ERROR | code `u8`, `list<bytes>` fields |

| Code | Meaning | Fields |
|---|---|---|
| 1 | invalid page size | |
| 2 | a glyph's font has no Type 1 resource | |
| 3 | font size rounds to zero | |
| 4 | a font lacks a glyph | font, code |
| 5 | two resources for one font | |
| 6 | over the classic xref limits | |
| 7 | a page shipped in DVI mode | |
| 8 | `\pdfsetmatrix`: unrecognized format | |
| 9 | an image cannot be written | pdfTeX's message |
| 10 | a VF packet cannot be set | reason |
| 11 | native glyphs in a pdfTeX-mode job | |
| 12 | a native font cannot be embedded | font, reason |
| 13 | a font program cannot be read | reason |
| 14 | protocol error | message |
| 15 | internal error | message |
| 16 | a font without a program needs glyph names it does not have (1.3) | PostScript name |

After ERROR the backend keeps serving.

## 5. Incremental use

The backend keeps the job between RENDERs: PAGE *i* replaces page *i*,
OBJECT *n* replaces object *n*, DROP and TRUNCATE shorten the page list and
the object table, FONT/NATIVE replace by id (a FONT_EXPAND replaces the
FONT of its id, and a FONT the FONT_EXPAND of its id).
FONT_FILE_OBJECTS replaces by file. TYPE1, TYPE1_NAMED, VF and FONT_ATTR
accumulate until the next JOB. A caller that resends everything after JOB
is always correct; one that sends only what changed must send JOB whenever
a font, Type 1 or VF resource changes.

## Changes

- 1.4 (2026-12-17): §3.14: SETTINGS' banner and producer and the
  information dictionary's layout and keys, PAGE's page group and its
  image, OBJECT 3's alpha group and suppress bits; page groups, the alpha
  group, an included page's /PTEX keys, /Info copy and shared copies.
  §3.1: the 1.4 fields. §3.8: page box values (also errata 1.2.1 and 1.3.1).
- 1.3.1 (2026-12-17): erratum: §3.8's page box values (also NTPF.md 1.2.1).
- 1.3 (2026-12-17): §3.13: OBJECT 5 as a title or an action; OBJECT 4's
  immediacy and marks, tag 6's empty list and coordinates; OBJECT 2 and
  link parts. §3.9: newwindow's values (also for 1.1, an erratum).
  §3.12: FONT's resource name; copied fonts;
  FONT_EXPAND; TYPE1_NAMED and ERROR 16; FONT_FILE_OBJECTS, TYPE1's font
  file and OBJECT 3's replaced fonts. §3.1: the job's minor version, and
  1.3 messages refused in a 1.1 job. §3.11: the ID's bytes. §5: what
  FONT_EXPAND and FONT_FILE_OBJECTS replace.
- 1.2 (2026-12-17): §3.10: RENDER's range glyphs.
- 1.1.3 (2026-12-17): erratum: tag 6's position and a form's own
  coordinates, annotations' numbers and link parts, as since 1.1.
- 1.1.2 (2026-12-17): erratum: newwindow's values.
- 1.1.1 (2026-12-17): wording only, no change to the protocol or the
  version HELLO gives (still 1.1): §3.4 and §3.10 no longer cite the TeX program's sections;
  §3.9 gives the page extent as `2 × sp`; §3.11 states what 0 means for
  OBJECT 4's resources.
- 1.1 (2026-12-17): §3.11, the job's numbers: trailing fields on SETTINGS,
  PAGE, FONT, TYPE1, OBJECT 3 and OBJECT 4; free numbers; the page tree of
  six. §3.1: minor-version negotiation.
- 1.0: first version.
