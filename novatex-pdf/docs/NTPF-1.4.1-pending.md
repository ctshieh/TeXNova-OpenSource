# NTPF 1.4.1 erratum: held items

Not yet part of the protocol text. NTPF 1.4 stays frozen at e995503
(NTPF-1.4.md sha256 566c663c…). These items go to review together once
the 1.4 encoder is delivered.

## 1. §3.11: `last` 0 (applies to every minor from 1.1)

Add after "SETTINGS' `last` turns the numbering on for the job; …":

> A `last` of 0 is a job that numbers nothing, as if SETTINGS had no
> `last` (a job that numbers gives each page a resources and a contents
> number, so its `last` is never 0); its PAGEs may still carry the
> fields, as resources 0, contents 0 and no node, and the backend ignores
> them.

Backend: commit 522b1fa; test
`last_zero_numbers_nothing` (a XeTeX-mode job with cmr10 at minor 1 and 3).

## 2. §3.12 (new subsection): a Type 1 font's /ToUnicode in 1.4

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

Backend: commit b8cd7d1; test `tounicode_as_pdftex`.

## 3. §3.12 (with item 2): a builtin encoding has no /Encoding in 1.4

> In the jobs of item 2 (minor version 4 or later, pdfTeX mode, a
> document job), a Type 1 font drawn with its program's own encoding has
> no /Encoding in its dictionary: the program, whole or subset, keeps the
> codes it shows. A font with an encoding file keeps its /Encoding with
> /Differences. Below 1.4 and in XeTeX mode such a font keeps the
> /Encoding it had.

Backend: commit a147e14; checked by
`font_attr_keys_as_pdftex` (CR-041's key lists have no /Encoding).

## 4. §3.12 (with item 2): FONT_ATTR on a line of its own in 1.4

> In the jobs of item 2, a FONT_ATTR's text goes into the font dictionary
> after all of the backend's own keys, as it is and with nothing removed
> (a /ToUnicode in it follows the backend's own), on a line of its own:
> one newline before it, then ` >>`. An empty text still gives the
> newline. The rest of the dictionary keeps its layout. Below 1.4 and in
> XeTeX mode the text follows the last key after one space, as before.

Backend: commit 5857937; test `font_attr_keys_as_pdftex`
against CR-041's expected key lists (gen3 cleanroom/specs/CR-041).
