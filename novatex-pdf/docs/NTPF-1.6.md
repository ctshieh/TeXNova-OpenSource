# NTPF 1.6

NTPF 1.6 is NTPF 1.5 (NTPF-1.5.md) plus the parts below. A job of minor
version 5 or earlier gets the bytes it got from a 1.5 backend.

## 1. FONT_EXPAND of a virtual font

`FONT_EXPAND id u32, base u32, amount i32` is as in 1.3, and `base` may
have a VF message. One FONT_EXPAND goes for the virtual font, none for its
local fonts: the backend expands them, those of nested virtual fonts too.
The VF message stays the base's. Before 1.6 this is ERROR 10.

As pdfTeX does:
- each local font is set expanded by the same amount, with its own
  dictionary and name and the text matrix scaled;
- moves and rules in a packet are not scaled; a character moves the point
  by its expanded width;
- a local font of an expanded virtual font is a font of its own, so an
  array of strings ends between it and the same font expanded directly.

The backend relies on the base FONT, its VF, the FONTs of its local fonts
and their TYPE1 being sent also when only expanded characters of the
virtual font are used. It makes one local font for each entry of the VF
message's font list at each amount, as pdfTeX does: a FONT id listed twice
gives two. They depend on the job's messages alone: a resident backend and
a fresh one write the same bytes.

Both render modes draw virtual fonts (mode 1 since 1.6).

Limits:
- The font lists of the expanded virtual fonts of a job, one for each pair
  of a virtual font and an amount, have at most 16384 entries. FONT_EXPANDs
  are served in the order of their ids; a virtual font whose list no longer
  fits is drawn at the given positions with its local fonts unexpanded, and
  the backend says so on stderr.
- The packets of a job execute at most 64 commands for each mark, and
  2^20 more; packets nest at most 10 deep. Beyond: ERROR 10.

## 2. BITMAP_FONT, kind 0x1E

The bitmaps of a FONT that has no outline program, in place of its TYPE1.
Both render modes.

`font u32, dpi u32, glyphs blob`

- `dpi`, 72 to 8000, is the base resolution (`\pdfpkresolution`): a pixel
  is 72.27/dpi pt at the size of this FONT. It is not the number in the PK
  file's name: bbm10 at 12pt reads `bbm10.720pk` and sends 600.
- The blob is `list<glyph>`, a glyph `code u8, width u32, height u32,
  left i32, top i32` and `height` rows of ceil(width / 8) bytes. It holds
  the whole font; the backend writes the characters shown.
  - 1 is ink, the first pixel is the high bit. The backend clears the
    spare bits of a row.
  - `left` is the leftmost pixel's column from the reference point, right
    positive: minus the PK file's horizontal offset. `top` is the uppermost
    pixel's row, up positive: the PK file's vertical offset.
  - An empty character has width 0 and height 0.
  - The order is the PK file's: pdfTeX writes the glyphs in it.
  - Of a code given twice the last glyph counts, as in both drivers
    (mathx10's PK file has such a code).
  - At most 256 glyphs; width and height at most 32767;
    `left` and `top` from -2^20 to 2^20; the blob ends with the last row.
- Widths are the FONT's, none of the PK file's are needed.
- A character shown that the blob lacks is an empty glyph of the FONT's
  width, not an error. (pdfTeX writes /Widths 0 for it, though it moves on
  by the TFM width.)
- pdfTeX makes a PDF font for each size, so two sizes of a TFM have
  different dictionaries and names. "Name" is here and below the number of
  the font's resource name, the `4` of `/F4`, never its TFM name.
- BITMAP_FONTs of one resource name must agree in size, dpi, bitmaps and
  dictionary, and no outline font has their resource name.
- Fonts with one TFM name and different resource names have nothing to do
  with each other. One size of cmr10 can be a BITMAP_FONT, another a TYPE1
  or TYPE1_NAMED, and a third a FONT without either, whose characters no
  page shows because the caller draws rules in their place. (pdfTeX does
  the first two when a map line for the font comes between them.)
- The FONT may be a virtual font's local font, the base of a FONT_EXPAND
  and have a FONT_ATTR (mode 0).

Errors: a breach of the above, an unknown font or blob: ERROR 14. A second
TYPE1, TYPE1_NAMED or BITMAP_FONT of a font: ERROR 5. More than 2^30 bytes
of bitmaps, counted once for each name: ERROR 6.

The font written is pdfTeX's Type 3 font in mode 0 (`/a49`, FontMatrix with
5 decimals) and the XDV driver's in mode 1 (`/x31`); it has no /ToUnicode.

## 3. PAGE's `pageattr` in XeTeX mode

PAGE's optional record (page width, page height, h origin, v origin,
`pageattr bytes`, `pageresources bytes`) in an engine 1 job:

- The entries of `pageattr` go into the page object. The other five fields
  are ignored, whatever they hold: the paper is still that of the page's
  specials.
- `pageattr` is PDF source, `/Key value` pairs. `/Type`, `/Parent`,
  `/Contents`, `/Resources` and `/Annots` are left out. `/MediaBox` takes
  the place of the backend's. Of a key given twice the last value counts;
  `#xx` in names is read first.
- `n 0 R` is the job's object n; a number the job has no object for, and a
  generation other than 0, become `null`.
- It changes nothing else: a page's content is the same with and without
  the record. (Up to 1.5 the record is not read, but the color stacks are
  restated at the start of its page.)
- `pdf:put @thispage` as a mark is ignored, as before.

Errors: a text that is not such pairs, is longer than 2^20 bytes or nests
arrays and dictionaries more than 64 deep: ERROR 14. Only the pages a
RENDER writes are read.

## 4. ERROR FONT_RESOURCE (code 13)

In a job of minor version 6 or later, the ERROR for Type 1 resources (TYPE1,
TYPE1_NAMED) the backend cannot read names all of them:

    field 0            the first one's reason, as in 1.5
    fields 1, 2, 3     the first font: FONT id (decimal), name, reason
    fields 4, 5, 6     the next font, and so on

- The name is the message's TFM name; else its font file (TYPE1) or
  PostScript name (TYPE1_NAMED); else empty. The id is what counts.
- Order: TYPE1s, then TYPE1_NAMEDs, each as sent. At most 256 fonts.
- A reason is a word such as `InvalidPfb`, or a text; more can come.
- Every resource sent is read, shown or not.
- The fields may be field 0 alone (a \pdfglyphtounicode text in mode 1).
- An expanded font or a virtual font is not named: its base or local FONT
  is. A bitmap font is not in the list: its errors are ERROR 14.
- XeTeX mode reads a program's glyphs only when it writes the font: a
  damaged one is then the same ERROR 13 (up to 1.5 ERROR NATIVE_FONT_FILE),
  with every FONT of that TFM name, one such TFM for each RENDER.
- pdfTeX mode embeds a program whose glyphs it cannot read whole, as in 1.5.

To go on, the producer sends the job again without these fonts' TYPE1 and
draws something else for them: a glyph of a FONT without a resource is
ERROR 2.

## Every minor version

- A virtual font's character in a form is drawn as on a page (it was
  ERROR 2).
- Forms nest at most 128 deep, inline and by OBJECT 4. Beyond: ERROR 14.
- A literal's mode above 2 and a color stack command above 3 are ERROR 14
  (in mode 0 they ended the process).
- A special's object nests arrays and dictionaries at most 128 deep; a
  deeper one is ignored. An included PDF's objects go at most 256 deep,
  with those read for them, and its page tree has at most 2^20 nodes, as
  has the name tree a named destination is looked up in; else
  it is an error of that image. (All could end the process before.)
- (Until 1.7's part 5.) An included PDF with an /Encrypt in its trailer is an ERROR 9 whose text
  has "this PDF is protected (encrypted)", in both engine modes, with a
  password or without. Its streams were copied encrypted before. (pdfTeX
  reads such a file when it opens without a password, else it stops.)
- What compressed streams of pictures and included PDFs unpack to is
  limited, and checked while unpacking; beyond a limit: ERROR 9 (IMAGE),
  whose text has the image's object number when it is found in RENDER.
  - A stream, a page's /Contents array, a PNG's rows: 2 GiB, or 100 times
    the compressed size up to 4 GiB. (A0 at 600 dpi in RGB is 1.7 GB.)
    Never more than 1032 times the compressed size and 64 MiB, Flate's own
    best ratio: this bounds a chain of filters.
  - An object or cross-reference stream: 256 MiB. A Type 1 font program in
    an included PDF, of a font that is replaced: 64 MiB.
  - All work for one included file together: 4 GiB and 16 times the file's
    length, for all of its pages that are included. A byte unpacked counts as
    one, in an object or cross-reference stream as 2, in a font program as
    8; a byte read as PDF syntax as 4, a value read as 256. What is read
    again counts again, and what turns out to be wrong counts as well.
  - A stream that is unpacked has at most 16 filters.
  - A cross-reference table: 2^23 objects, and 65536 more than the file has
    bytes.
  - A PNG with more pixels than its data can give at Flate's best ratio,
    1032, a side of 0 or over 1,000,000, or a color type, bit depth or
    interlace method PNG does not have is an ERROR 9 too.
  - The values parsed from one included PDF: 1 GiB of memory, about ten
    million numbers or names.
- A PDF over 4 GiB in a DONE message, or in XeTeX mode, is ERROR 6; written
  to a file in pdfTeX mode it may have 10^10 - 1 bytes.
- The caller can set a lower ceiling when it starts the server:

      novatex-pdf --serve --max-pdf-bytes <n>

  - n is a decimal number of bytes, 1 or more. A PDF over n bytes is
    ERROR 6 (no fields), in both engine modes, in a DONE message or written
    to a file; no file is written then.
  - It is checked before memory is taken for a picture, an included
    stream or an object. The process goes on and takes the next job.
  - Without the option the limits above hold. n does not raise them.
  - Any other argument after `--serve` ends the process with status 2. A
    backend from before this option ignores it.
  - n is a size, not a memory total. A job takes its messages and the PDF,
    and beside them:
    - for included PDFs, the values parsed from them, their
      cross-reference tables and the object streams kept: n together, or
      64 MiB if n is less; beyond, ERROR 6 too;
    - one included page's contents, unpacked and compressed again beside the
      PDF: with a page that unpacks to nearly n, a job takes about 2n;
    - at most one unpacked object stream (256 MiB) or the pixels of one
      picture again (an alpha channel or interlaced rows); in XeTeX mode every decoded picture.
