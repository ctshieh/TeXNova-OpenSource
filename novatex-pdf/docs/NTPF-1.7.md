# NTPF 1.7

NTPF 1.7 is NTPF 1.6 (NTPF-1.6.md) plus the parts below. HELLO_REPLY says
minor version 7. No message or reply of a job of minor version 6 or earlier
has another form than from a 1.6 backend, but its PDF or error can differ, by
what holds in every minor version:

- the form specials of part 3;
- encrypted files as pictures (part 5) and the errors of pictures (part 6);
- Type 1 fonts (part 7);
- XeTeX mode, minor version 4 and later: the images of one PDF file share what
  is copied from it, as in pdfTeX mode since 1.4 and as by the XDV driver.
  Here a file is one by its bytes, whatever its names; one with fonts that the
  job replaces is copied for each image, as before;
- limits on included PDF files, where 1.6 had none or a wider one. The work of
  reading a file is counted for all its pages in the job together, not for
  each page. The parsed values of a file take at most 1 GiB, else ERROR 9.
  With `--max-pdf-bytes <n>` those of all files together take at most n or
  64 MiB, whichever is more, else ERROR 6. The name tree that a named
  destination is looked for in has at most 2^20 nodes and 2^24 names.

## 1. Forms in XeTeX mode

`OBJECT 4` and the mark of tag 6 work in engine 1 too, in render mode 0;
before 1.7 they were ignored there. The fields are those of 1.3:

    number u32, 4 u8, handle u32, attr bytes, resources bytes, index i32,
    width sp, height sp, depth sp, resources number u32, immediate flag,
    list<mark>

- The form's origin is its reference point: the marks have h to the right
  and v down from there. Tag 6's (h, v) is where the origin goes. (Engine 0
  keeps 1.3's coordinates.)
- `handle` is not used: 0. `attr` holds dictionary entries, without
  `<< >>`; `resources` the entries of further resources. `index` is the *n*
  of /Fm*n*; no two forms of a job, and no image with 1.5's resource prefix
  1, may have the same one.
- The resources number is 0 (the /Resources are inside the form's
  dictionary) or a number of the job that nothing else has.
- A form is written when a page in the range or a written form shows it
  with tag 6, when `immediate` is 1, or when something names it as `n 0 R`:
  an object of the job, SETTINGS' catalog, names, info or pages attributes,
  a page's attributes, an annotation or a special of those pages, or a
  written form. `immediate` is a hint only. It is written once.
- It is written with `/Type/XObject /Subtype/Form /FormType 1`, `/BBox
  [0 -depth width height]`, `/Matrix [1 0 0 1 0 0]`, then `attr`, whose
  entries replace these except /Type and /Subtype. /Length, /Filter and
  /DecodeParms in it are dropped; its /Resources are merged with the
  form's own.
- The content starts in black. Colors, coordinates (`pdf:bcontent`) and
  saves in it do not reach the page, nor the page's the form. Every tag 4
  color stack starts at its initial value.
- Marks: all but tags 7, 8 and 9, which are ignored. `pdf:ann` and
  `pdf:dest` in a tag 3 are dropped. A `pdf:put @resources` is for the
  form's resources.
- It is shown as `q 1 0 0 1 x y cm /Fmn Do Q`. To scale or turn it: tag 4
  save, setmatrix at the same (h, v), tag 6, restore.
- Marks inside a tag 6 are ignored: a form's marks are its OBJECT 4's.
  A tag 6 of an object that is no form, or was not sent, shows nothing.
- ERROR 14: a form that shows itself, also through others; forms more than
  32 deep; an `attr` or `resources` that are not dictionary entries; a
  resources number that is not free: over the job's highest, that of an
  object, of another form's resources, of a part or font of an image, or of
  a font file; two forms, or a form and an image of prefix 1,
  with one `index`.
- The specials of all forms and pages are executed, also those of a form
  that is not written and of a page outside the range: their `pdf:obj` and
  `pdf:stream` are written, their `pdf:put @name` works, and what they name
  as `n 0 R` counts as named.

## 2. ActualText in XeTeX mode

A mark of tag 11 is a tag 10 with its text:

    h sp, v sp, font key u64, list<(glyph u16, cluster u16, x sp, y sp)>,
    text list<u16>

- `text` is UTF-16, 1 to 65535 units; ERROR 14 for another number. For
  glyphs without a text, or a longer one, tag 10 is sent.
- The glyphs may be none. Clusters need not increase, and not every unit
  needs a glyph.
- The glyphs are written between `/Span << /ActualText (…) >> BDC` and
  `EMC`. The string is in PDFDocEncoding when all units are in 1..0x17,
  0x20..0x7E, 0xA1..0xAC or 0xAE..0xFF and it does not start as a byte order
  mark does; else UTF-16BE. (xdvipdfmx takes PDFDocEncoding also for 0x18 to
  0x1F, 0x7F, 0xAD and such starts, which readers take for other
  characters.) A surrogate without its pair is written as it is.

## 3. Specials in XeTeX mode (tag 3)

- `n 0 R` inside `pdf:put`, `pdf:obj` and `pdf:stream` is object *n* of
  the job. One that is over the job's highest number, or has another
  generation than 0, is null.
- Two `pdf:put @resources` for one category are merged also when one gives
  it as `n 0 R` (an object of kind 1 that is a dictionary); the first entry
  of a name stays.
- `pdf:content ops` writes `q 1 0 0 1 x y cm ops Q`, (x, y) the
  current point; no `cm` at (0, 0).
- `@name` is as in 1.6: known from its `pdf:obj` or `pdf:stream` on.
- `pdf:bxobj @name width w height h depth d` (or `bbox llx lly urx ury`, in
  bp), `pdf:exobj <<...>>` and `pdf:uxobj @name ...` make and show a form as
  in xdvipdfmx, in every minor version and in .xdv files. All marks between
  the two are the form's. Differences to xdvipdfmx:
  - a form can be shown only after its `pdf:exobj`;
  - one that its page or form does not close is lost, with what is in it
    (xdvipdfmx writes no PDF);
  - past 32 forms in each other, the inner ones show nothing;
  - a height or depth at `pdf:uxobj` is divided by the bounding box's
    height (xdvipdfmx's result can depend on where on its page the form was
    made).

## 4. Spaces between words in pdfTeX mode

Three kinds of whatsit (tag 4) after 5. Below minor 7 they are ERROR 14.

    6  \pdfinterwordspaceon    font u32
    7  \pdfinterwordspaceoff
    8  \pdffakespace           font u32

- `font` is 0, the back end's own space font `/F0`: a Type 3 font whose one
  character, 32, has no mark. Its descriptor gives an ascent and a descent,
  without which PDFKit takes no space from it. Other values are reserved: ERROR 14. The font
  is in the PDF only when a space is written.
- On and off hold from their place in the marks on, over pages and, where
  they are written, forms.
- While on, a space goes in before a glyph when the glyph is in the text
  object and on the line of the one before it, its font's interword space
  (fontdimen 2) is over 1 bp, and the gap is over that space less its
  shrink (fontdimen 4) and 0.1 bp. None follows a fake space.
- A fake space is written at the mark's point, on or off.
- No glyph moves: a new `Td` follows each space.
- Measured on pdfTeX, which differs in one thing: in a font that itself has
  the glyph `space` at 32 it writes that glyph and not its space font.
- In XeTeX mode the three do nothing.

## 5. Encrypted PDF files as pictures

In every minor version and both engine modes, an included PDF that is
encrypted with the standard security handler and an empty user password is
read as pdfTeX reads it, and its content is written decrypted. No other
password is tried and none can be sent. The versions and revisions are V 1
and 2 (RC4, 40 to 128 bits), V 4 (RC4 or AES-128 crypt filters, /Crypt
filters of single streams, /EncryptMetadata false) and V 5 with R 5 and 6
(AES-256).

- A file that needs a password, or has another handler or method, is an
  ERROR 9 whose text has "this PDF is protected (encrypted)".
- One whose permissions do not allow printing (bit 3 of /P) is an ERROR 9
  whose text has "this PDF does not allow printing". pdfTeX refuses it too;
  other permissions are not looked at, as in pdfTeX.
- xdvipdfmx refuses every encrypted file; XeTeX mode here does not, so that
  a picture works in both modes.
- No PDF is written with content that is still encrypted: an /Encrypt that
  names no object is the first of these errors; one that only an older
  trailer of the file has counts, and so does an encryption dictionary in a
  file that ends before its trailer; the key of R 5 and 6 is checked with
  /Perms. (pdfTeX copies such content as it is.)
- When none of the trailers in use has an /Encrypt but the file has one
  elsewhere, the file is the first of these errors if it is damaged, or if
  that /Encrypt names an encryption dictionary among the file's objects. A
  damaged file without encryption that has an encrypted PDF attached as it
  is can so be refused by mistake.
- The exceptions: a file with a sound cross-reference table whose newest
  section has neither /Encrypt nor a /Prev to one that does is copied as it
  is, still encrypted, when one of these holds:
  - its table leaves the encryption dictionary out, or the old /Encrypt is
    a direct dictionary (an attached PDF looks the same);
  - the old name is written with an escape, as /Encr#79pt;
  - the file has the name /Encrypt in more than 1024 places before.
- A /Crypt filter that is not the first of its stream's filters is left out
  when it names the filter that streams have anyway; if it names another,
  or there are two, that is the first of these errors.
- What is decrypted of one file, counted each time it is read, may be 512
  MiB and eight times the file's length. More is an ERROR 9 whose text has
  "encrypted data takes too long to read". The streams read last, up to 64
  MiB and the file's length, are kept and not counted again, so that many
  pages can share a long one.
- A stream with more than 16 filters is an error, encrypted or not.
- Only the empty user password counts: a file whose owner password is empty
  but whose user password is not is refused, as by pdfTeX.

## 6. Errors of pictures

In every minor version. The one field of every ERROR 9 names the picture,
by the file name and the number of its OBJECT 3:

    <what>: <file name> (image object <n>)

- `<what>` is the text that was the whole field before, as in "PDF
  inclusion: missing endstream". More can come.
- Control characters in the name are spaces, and bytes that are not UTF-8
  are U+FFFD. A name can have ": " or "(image object" in it: read the number
  from the end, and the name from the producer's own list.
- `<what>` has the word "too" for a limit of this back end, of which pdfTeX
  has no message: "too much data", "too many filters", "too much memory",
  "too long to read", "page tree too large". No other text has the word,
  but two quote the page name that OBJECT 3 asked for, as it was sent, so
  with any word or control character: "PDF inclusion: invalid destination
  <...>" and "PDF inclusion: destination is not a page <...>".

## 7. Type 1 fonts

In every minor version, in both modes.

- A program (TYPE1, a map font of an included PDF) may be a .pfa file, or a
  .pfb file whose parts are split, that has bytes after the end's mark or
  lacks the mark. Its clear text and an encoding file may have bytes that
  are not UTF-8; only an AFM text has to be UTF-8.
- An encoding file may have fewer than 256 names.
- pdfTeX mode: a character that the FONT has and the encoding has no name
  for is shown as .notdef, as by pdfTeX. (Up to 1.6 it was ERROR 4; now
  that is only a character the FONT itself lacks.) Part 8 names it.
- pdfTeX mode: an /Encoding of the program that copies parts of itself
  (`dup dup 161 10 getinterval 0 exch putinterval`, `dup dup 127 exch 196
  get put`) is followed. /Ascender, /CapHeight, /Descender and /XHeight of
  its clear text come before the TFM's heights.
- A program that is cut short or damaged is refused as `InvalidPfb`, by
  ERROR 13 with the font's id: one whose clear text does not reach `eexec`,
  or whose encrypted part has no /CharStrings or does not reach `closefile`
  after them. pdfTeX refuses these, too. A font that is not embedded whole is
  also refused when its glyphs or /Subrs are in a writing the backend cannot
  read. In XeTeX mode nothing after the last glyph is needed, as by the XDV
  driver. Up to 1.6 pdfTeX mode embedded such programs as they were, and viewers
  showed other letters or none.
- The same holds for a map font that replaces one of an included PDF; it is
  ERROR 9 with the picture's name.
- So is one with a glyph name that needs an escape in a PDF: a name with a
  delimiter, `#`, `\` or an ASCII control character, or one that is not
  UTF-8. Other names beyond ASCII are written as they are, as by pdfTeX. In
  an encoding file that has a byte that is not UTF-8 anywhere, also in a
  comment, all names beyond ASCII are refused.
- Of the names in the /CharSet of an included PDF's font that a map font
  replaces, only those of glyphs that the map font has are used and written.
- pdfTeX mode: /FontBBox, /ItalicAngle and /StemV of a program are cut to
  integers, as by pdfTeX (up to 1.6 the angle was rounded and the others
  kept their decimals). /StemV is the last /StdVW that starts a line, and
  without one a third of the period's width (it was 0). The /CharSet of a
  subset has the parts of its accented letters (seac), too.

## 8. Characters that are not drawn

A job of minor version 7 gets them at the end of every DONE, after the PDF or
its length, in both modes and engines:

    count u32, at most 256; then count entries:
        font    u8 = 1, then FONT id u32
              | u8 = 2, then file name bytes, face u32      (a NATIVE font)
        code    u32
        reason  u8
    total u32, at least count

All numbers are little-endian; `bytes` is a u32 length and the bytes. Nothing
follows `total`. Without such characters it is 8 bytes of zeros.

- What is listed: every different (font, code, reason) that the pages of the
  PDF just made ask for and that is not drawn. Pages kept from an earlier
  RENDER count like new ones. A RENDER of some of the pages lists what those
  pages ask for, no others.
- `total` is how many there are. The entries are the first of them, in order of
  first appearance: by page, then by position in the page's marks. A form's
  marks come where it is shown first, a virtual font's character is replaced by
  what its packet asks for. Last come those of the forms that are written but
  that no page of the PDF shows by a mark, such as an immediate form or an
  annotation's. The same job always gets the same list.
- `reason` 1: the encoding (the encoding file, else the program's own) has no
  name for the character, or .notdef. 2: the program or the BITMAP_FONT has no
  such glyph, or a NATIVE font no glyph of this number. 3: the virtual font has
  no packet for it. 4: a virtual font's packet asks for a character that the
  metrics of its base font do not have. A reader takes any other number as "not
  drawn".
- `code` is the character, 0 to 255, or a NATIVE font's glyph number, 0 to
  65535. With reason 4 it can be any number, for a packet can ask for any.
- `font`: a character that is asked for in a packet (reasons 1, 2 and 4) is
  named by the base FONT and its code there, not by the virtual font and what
  was typed; reason 3 has the virtual FONT and its own code. An expanded font
  is the FONT it expands. FONTs that share one PDF font (a TFM at two sizes)
  are each named by their own id. A NATIVE font's file name is that of NATIVE,
  cut to at most 1024 bytes at a character's start; bytes that are not UTF-8
  are replaced by U+FFFD. Fonts that are the same after that are one font.
- It is a warning: the PDF is what it is without it, with .notdef or nothing
  in the character's place.
- Not listed: what a TYPE1_NAMED font without an encoding file lacks (its
  program is the viewer's); glyph 0 of a NATIVE font, which the engine chose
  itself (it is listed when the font cannot be read at all); the fonts of an
  included PDF. A character of a page's or form's own
  marks that the FONT does not have stays ERROR 4 in pdfTeX mode.
- The caller's ceiling (`--max-pdf-bytes`) is for the PDF alone: a DONE can be
  longer by the list, at most 265,736 bytes.
- A job of minor version 6 or earlier gets the DONE of 1.6, without a word
  of these characters.
