# NTPF 1.2.1 — the NovaTeX page format

NTPF is how a typesetting engine hands a finished job to `novatex-pdf`, the
PDF backend. It describes what a DVI or XDV file describes — positioned
characters, rules and specials on pages — plus the PDF-level state that
pdfTeX keeps in its object table and catalog, in the vocabulary of the
pdfTeX manual. The engine has done all typesetting; the backend only
writes PDF. Nothing flows back except "done" (with the PDF) or an error.

Version 1.2. Minor versions only add message kinds or trailing fields;
a backend ignores trailing payload bytes it does not know. 1.1 adds the
job's own object numbers (§3.11); 1.2 adds RENDER's range glyphs (§3.10).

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
| 2 | `\pdfannot` number | — |
| 3 | `\pdfximage` | attr `bytes`, image index `i32` (n of /Im*n*), width, height, depth `sp`; file name `bytes`, file `blob`, page `i32`, `opt<bytes>` named destination, colorspace object `i32`, page box `u8` (1 media … 5 art; any other value: crop; only a PDF page uses it, a PNG or JPEG ignores it), `list<(bytes, opt<map font>)>`: for each /BaseFont of the included page's fonts, the entry the job's map files and map lines give it (map font = PostScript name `bytes`, program `blob`, `opt<i32>` flags, subset `flag`) |
| 4 | `\pdfxform` | box handle `u32`, attr `bytes`, resources `bytes`, form index `i32` (n of /Fm*n*), width, height, depth `sp` |
| 5 | a direct object | `bytes` (an outline's action or title, the open action) |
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
| 6 | `\pdfrefxform` | h, v (the form's lower left: the box's left edge, its baseline plus its depth), object `i32`, `list<mark>` the form's own marks |
| 7 | annotation | `opt<i32>` object (absent: a link's continuation), rectangle 4 × `sp` (left, top, right, bottom), then 0 `\pdfannot` text `bytes`, or 1 link: attr `bytes`, action |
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
A tag 6 among them is placed in these coordinates.

Links that cross lines arrive already split, one annotation per part.

### 3.10 RENDER

`mode u8`, first page `u32`, end page `u32` (exclusive), `opt<bytes>` sink,
then (1.2, optional) range glyphs `flag`.

- Mode 0: the document as pdfTeX (or, for engine 1, XeTeX's XDV driver) writes it,
  pages first..end only. Fonts are chosen over all pages, so the pages look
  as they do in the whole document; color stacks start as the earlier
  pages left them; `\pdfpageref` and links outside the range become null
  or the first page. A preview can swap these pages into a full PDF.
- Mode 1: all pages on the SETTINGS paper with the SETTINGS unicode table
  and none of the document state (INITEX or plain TeX without pdfTeX's
  page parameters). Its dates are the fixed time INITEX starts with: noon, 4 July 1776, UTC.

Range glyphs (1.2), mode 0 in pdfTeX mode: each Type 1 font is subset to
the glyphs pages first..end show, and its /FirstChar, /LastChar, /Widths,
/Encoding differences and /ToUnicode cover only the codes they show,
instead of the whole document's. Everything else is as with 0: which
fonts share a descriptor and a program, which font's TFM gives a shared
descriptor's metrics (by the whole document's order of first use), the
font dictionaries' numbers, the pages' content and the other objects.
The pages look the same; the bytes are not pdfTeX's. For a preview, which
parses less font program. Absent or 0: as before. Ignored in mode 1 and
in XeTeX mode. An engine sends the field only to a backend of 1.2 or
later (§3.1); a 1.0 or 1.1 backend that gets it anyway ignores it.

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
| SETTINGS | last `u32`: the job's highest number, used or not; `opt<bytes>` ID: the trailer's /ID value, written as it is after `/ID` (absent: no /ID) |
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
backend's, after `last`. Every OBJECT 1 with content is written; the job
sends only the objects pdfTeX writes. Destinations and `\pdfpageref` pages
not shipped keep the 1.0 treatment.

An annotation's number is an OBJECT 2. The tag 7 mark that names it
writes it at its first ship; a second ship of the number, or a tag 7 that
names none, gets a number of the backend's after `last`. pdfTeX numbers
each part of a link that breaks across lines (the first at
`\pdfstartlink`, the others as the page ships), so in a job that numbers
every part names its own number and has its OBJECT 2.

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

After ERROR the backend keeps serving.

## 5. Incremental use

The backend keeps the job between RENDERs: PAGE *i* replaces page *i*,
OBJECT *n* replaces object *n*, DROP and TRUNCATE shorten the page list and
the object table, FONT/NATIVE replace by id. TYPE1, VF and FONT_ATTR
accumulate until the next JOB. A caller that resends everything after JOB
is always correct; one that sends only what changed must send JOB whenever
a font, Type 1 or VF resource changes.

## Changes

- 1.2.1 (2026-12-17): erratum, no change to the protocol or the version
  HELLO gives: §3.8 says which page box values a backend uses, and that
  a PNG or JPEG ignores the field, as backends have done since 1.0.
- 1.2 (2026-12-17): §3.10, RENDER's trailing range-glyphs flag. A 1.1
  backend ignores it and writes the whole document's subsets.
- 1.1.3 (2026-12-17): erratum, no change to the protocol or the version
  HELLO gives; it states what backends have done since 1.1: §3.9 gives
  tag 6's position and a form's own coordinates; §3.11 gives
  annotations' numbers and each part of a link.
- 1.1.2 (2026-12-17): erratum, no change to the protocol or the version
  HELLO gives: §3.9 gives newwindow's values, as backends of 1.0 and 1.1
  read them.
- 1.1.1 (2026-12-17): wording only, no change to the protocol or the
  version HELLO gives (still 1.1): §3.4 and §3.10 no longer cite the TeX program's sections;
  §3.9 gives the page extent as `2 × sp`; §3.11 states what 0 means for
  OBJECT 4's resources.
- 1.1 (2026-12-17): §3.11, the job's numbers: trailing fields on SETTINGS,
  PAGE, FONT, TYPE1, OBJECT 3 and OBJECT 4; free numbers; the page tree of
  six. §3.1: minor-version negotiation.
- 1.0: first version.
