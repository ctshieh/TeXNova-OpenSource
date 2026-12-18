# NTPF 1.5 — draft

> Superseded for 1.5 by NTPF-1.5.md: 1.5 holds only OBJECT 3's two
> fields. The candidates below are left to a later minor version.

A draft, not frozen: NTPF 1.4 (NTPF-1.4.md, frozen at sha256 566c663c…)
plus what this file lists. Three new fields and the 1.4.1 errata. It
follows 1.4's rule: a minor version adds message kinds or trailing
fields only, and a job's minor is the lower of the engine's and the
backend's. Fields marked "1.5" are present only in a job of minor
version 5 or later.

## 1. NATIVE: the XDV's exact numbers (1.5)

§3.7's point size, extend, slant and embolden are `f32`. They are the
XDV's 16.16 numbers divided by 65536, exact only below 256 (2²⁴ sp). A
1.5 NATIVE adds, after `program blob`, the same four as the XDV's
`define_native_font` holds them:

| Field | Type | Meaning |
|---|---|---|
| size | `sp` | the font's size, TeX scaled points |
| extend | `i32` | 16.16; 65536 (1.0) when the font sets none |
| slant | `i32` | 16.16; 0 when the font sets none |
| embolden | `i32` | 16.16, the XDV's value (a tenth of the `embolden=` option's); 0 when none |

The `f32` fields stay, filled as in 1.4. In a 1.5 job the backend uses
the `i32` ones and ignores the `f32` ones. The numbers are XeTeX's own:
it makes each from the option's decimal *x* as *x*·65536 + 0.5,
truncated toward zero (slant −0.25 is −16383, 0.25 is 16384; measured
with `xetex -no-pdf`, TeX Live 2026). The engine sends them as they are,
not recomputed. Before 1.5 the backend turns each `f32` *v* back into
the nearest integer to *v*·65536, which gives the same number below 256.

## 2. TYPE1, TYPE1_NAMED: the encoding file's name (1.5)

1.4.1 item 2 names a Type 1 font's /ToUnicode CMap `TeX-<tfm>-builtin-0`
for a builtin encoding. With an encoding file, pdfTeX names it after
that file (`TeX-ptmr8r-8r-0`, `TeX-ecrm1000-cm-super-t1-0`), whose name
NTPF does not carry. A 1.5 TYPE1 adds, after its 1.3 fields, and a 1.5
TYPE1_NAMED after `\pdfnobuiltintounicode`:

| Field | Type | Meaning |
|---|---|---|
| encoding file name | `opt<bytes>` | the encoding file as the map line names it (`8r.enc`); present exactly when `text` / the encoding file is |

With it, in the jobs of 1.4.1 item 2, the CMap of a font with an
encoding file is named `TeX-<tfm>-<stem>-0`, /Ordering (`<tfm>-<stem>`),
with the DSC header and trailer of item 2. *stem* is the name with any
directory and a final `.enc` removed (`8r.enc` → `8r`). Without the
field (before 1.5), it keeps the backend's own name, as 1.4.1 says.
Names without `.enc` are not yet measured (open).

## 3. PAGE: the paper and \mag in XeTeX mode (1.5)

In a job in XeTeX mode, the engine decides each page's paper as XeTeX
and xdvipdfmx do: `\pdfpagewidth` / `\pdfpageheight`, `papersize`,
`pdf:pagesize`, `\mag`, and A4 by default. It sends the paper with the job's
\mag. A 1.5 PAGE in XeTeX mode adds, after the numbering fields:

| Field | Type | Meaning |
|---|---|---|
| paper | `opt<(width sp, height sp, mag i32)>` | the page's paper as xdvipdfmx decides it, \mag included, and \mag as fixed at the job's first page; absent: the backend decides as below |

- **Numbering fields required.** A 1.5 PAGE always carries §3.11's
  numbering fields, so that the paper follows them. In a job that numbers
  nothing (SETTINGS `last` 0) they are resources 0, contents 0 and no
  node, and the backend ignores them (§4.1).
- **Not in pdfTeX mode.** There the paper is the PAGE's own page width
  and height. A pdfTeX-mode PAGE has no paper field, and the backend
  ignores one sent.
- **Width and height.** The engine keeps them in bp and
  sends round(bp × 72.27 / 72 × 65536). One sp is 1.5 × 10⁻⁵ bp, well under
  the MediaBox's 0.01 bp.
- **With the paper:**
  - The page's MediaBox is [0 0 *w* *h*], with *w* and *h* in bp (sp × 72
    / 72.27 / 65536), written to 0.01 bp.
  - The page's specials are not read for its size.
  - Positions are magnified by *m* = mag / 1000, as xdvipdfmx does:
    the DVI coordinates, not the 72 bp origin.
  - `pdf:pagesize`'s `xoffset` and `yoffset` still move the origin, as
    before; not measured.
  - The document's paper (/Pages' MediaBox) is page 0's. A page whose
    paper differs from it gets its own /MediaBox.
- **Without it** (before 1.5, or absent), the backend decides the paper
  itself from the page's specials, as xdvipdfmx does, starting from A4.
  - It has no \mag, so it takes m = 1. A 1.4 XeTeX-mode job with
    `\mag` ≠ 1000 is placed and sized wrong. This is why 1.5 sends mag.
  - The backend's XDV path reads \mag from the XDV and follows xdvipdfmx
    in full (test `paper_as_xetex`: 6 fixtures, 65 pages).
- **Same result.** For those fixtures (65 pages, and the 16 pages of
  their LaTeX documents), the MediaBox from the XDV path matches xetex's
  output to 0.01 bp, and so does the first glyph's origin. A 1.5 job whose
  engine follows the same rules sends the same paper, so its MediaBox is the
  same.

## 4. The 1.4.1 errata

They hold from 1.4 on (item 1 from 1.1). Their text, as held:

### 4.1 §3.11: `last` 0 (applies to every minor from 1.1)

Add after "SETTINGS' `last` turns the numbering on for the job; …":

> A `last` of 0 is a job that numbers nothing, as if SETTINGS had no
> `last` (a job that numbers gives each page a resources and a contents
> number, so its `last` is never 0); its PAGEs may still carry the
> fields, as resources 0, contents 0 and no node, and the backend ignores
> them.

Backend test
`last_zero_numbers_nothing` (a XeTeX-mode job with cmr10 at minor 1 and 3).

### 4.2 §3.12 (new subsection): a Type 1 font's /ToUnicode in 1.4

Add, as §3.12.6:

> In a document job (RENDER mode 0) of minor version 4 or later in pdfTeX
> mode, with `\pdfgentounicode` > 0 and no `\pdfnobuiltintounicode` for
> the font, each Type 1 font dictionary has its own /ToUnicode CMap,
> written even when no code maps:
>
> - It covers every code of the font's encoding (the encoding file's, or
>   the program's own), shown or not. A code maps when its glyph name
>   maps by the rules above; other codes are left out.
> - Ranges come first, then single codes, at most 100 entries a block.
>   A kind with no entries still has one empty block (`0 beginbfrange`).
> - A range joins consecutive codes whose targets are consecutive single
>   UTF-16 units, at most ⌊(256 − lo)/2⌋ + 1 of them, where lo is the
>   low byte of the range's first target. Other codes are single entries.
> - With the program's own encoding and a TFM name, the CMap is named
>   `TeX-<tfm>-builtin-0` (/Registry (TeX), /Ordering (`<tfm>-builtin`),
>   /Supplement 0) and carries the DSC header and trailer
>   (`%!PS-Adobe-3.0 Resource-CMap` … `%%EOF`) as pdfTeX writes them.
> - With an encoding file, the CMap keeps this backend's own name and
>   header: pdfTeX names it after the encoding file, whose name the
>   protocol does not carry (an NTPF 1.5 candidate).
>
> Below minor version 4, and in XeTeX mode, the /ToUnicode is as before:
> the codes the document shows. Fixtures `tests/fixtures/ntpf141`
> (TeX Live 2026): cmr10, cmmi10, cmsy10 and cmex10 byte for byte;
> ptmr8r, ecrm1000 and five constructed encodings by what they map.

Backend test: `tounicode_as_pdftex`.

### 4.3 §3.12 (with item 2): a builtin encoding has no /Encoding in 1.4

> In the jobs of item 2 (minor version 4 or later, pdfTeX mode, a
> document job), a Type 1 font drawn with its program's own encoding has
> no /Encoding in its dictionary: the program, whole or subset, keeps the
> codes it shows. A font with an encoding file keeps its /Encoding with
> /Differences. Below 1.4 and in XeTeX mode such a font keeps the
> /Encoding it had.

Checked by the backend test
`font_attr_keys_as_pdftex` (pdfTeX's key lists, measured, have no /Encoding).

### 4.4 §3.12 (with item 2): FONT_ATTR on a line of its own in 1.4

> In the jobs of item 2, a FONT_ATTR's text goes into the font dictionary
> after all of the backend's own keys, as it is and with nothing removed
> (a /ToUnicode in it follows the backend's own), on a line of its own:
> one newline before it, then ` >>`. An empty text still gives the
> newline. The rest of the dictionary keeps its layout. Below 1.4 and in
> XeTeX mode the text follows the last key after one space, as before.

Backend test: `font_attr_keys_as_pdftex`, against key lists measured
from pdfTeX (TeX Live 2026).

## 5. Changes

- 1.5 (draft): NATIVE's exact size, extend, slant and embolden (§1); TYPE1's and TYPE1_NAMED's encoding file name (§2); PAGE's paper and \mag in XeTeX mode (§3); the 1.4.1 errata (§4).
