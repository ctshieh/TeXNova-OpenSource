# NTPF 1.8

NTPF 1.8 is NTPF 1.7 (NTPF-1.7.md) plus the parts below. HELLO_REPLY says
minor version 8. A job of minor version 7 or earlier has the same messages,
replies and PDF as from a 1.7 backend.

## 1. SETTINGS: how the file is written

In a job of minor version 8 SETTINGS ends with three more required fields,
after those of 1.4, in both engines:

| Field | Type | Meaning |
|---|---|---|
| compress level | `u8` | 0 to 9: `\pdfcompresslevel`, brought into that range, as it is when the first page is shipped out |
| major version | `u8` | the PDF version's first number, 1 to 9 |
| minor version | `u8` | its second number, 0 to 9 |

A value out of its range is ERROR 14, and so is a SETTINGS that lacks one of
the three. The fields before them are required too: a job that numbers
nothing sends a `last` of 0, no ID, no banner and an empty producer.

- **Engine 0 (pdfTeX mode).** The file starts with `%PDF-<major>.<minor>`.
  Of the rest of the file only the samples of PNGs depend on it, see below.
  (pdfTeX leaves out /ProcSet in 2.0 and writes `/PTEX_` for `/PTEX.` in its keys.)
- With a level above 0 the streams that the backend makes itself are written
  with /FlateDecode, each only when that makes the file shorter, its
  `/Filter` entry included: page contents, form contents, /ToUnicode maps,
  the contents of Type 3 characters, and the contents of an included PDF
  page that are an array of streams, which the backend joins into one. With
  level 0 these are written as they are. (Before 1.8 Type 3 characters were
  compressed in every job, the others in none.) A form or included
  page whose attr names a /Filter or /DecodeParms is written as it is.
- So are the samples of a PNG that the backend unpacks (one with an alpha
  channel, a palette or a transparent color, an interlaced one, one of 16 bits
  without `\pdfimagehicolor`, and so on): the picture, its /SMask and its
  palette, each a stream of its own, with plain /FlateDecode and no
  predictor, as pdfTeX writes them. The picture and its /SMask are compressed
  at level 6 when the job's level is higher: 9 takes about three times as long
  and saves less than 1 %. An attr that names a /Filter or
  /DecodeParms leaves the picture and its /SMask as they are.
- As in pdfTeX, samples have 16 bits only from PDF 1.5 on, whatever
  `\pdfimagehicolor` is, and a picture has an /SMask only from 1.4 on. Below
  1.4 the alpha channel is dropped. (For a transparent color or palette
  pdfTeX leaves the alpha values between the samples there, which gives a
  damaged picture; this backend writes the colors only.)
- What is written counts for the PDF's ceiling (`--max-pdf-bytes`) as it is
  written. At a level above 0 there are two more limits, on what is unpacked
  to be compressed:
  - The samples of one PNG, its alpha channel included, are at most as long
    as the ceiling. An interlaced PNG is put together at its file's depth
    and counts with that size if it is larger. The joined contents of one
    included page have the same limit.
  - All of these in one render together are at most 16 times the ceiling. A
    PNG counts once, however many objects use it and whether an earlier
    render had it or not; one that is not kept and is unpacked again counts
    again.

  What is over a limit is ERROR 6; a PNG is refused before it is unpacked.
- Page and form contents have the short forms at every level. (Revised
  2026-12-28; no field changed. Before, they had the forms of 1.7.)
  - The characters shown are a string in parentheses, or hexadecimal where
    that is shorter. In parentheses a backslash stands before `(`, `)` and
    `\`, and all but printable ASCII (32 to 126) is `\` and three octal digits.
  - The backend's own numbers have no zeros at the end of their decimals:
    `0`, `733.09`. Their values are those of 1.7. The job's own literals are
    written as sent.
- The Type 1 programs that the backend compresses (they have /FlateDecode at
  every level) are compressed at the job's level; at level 0 they are
  packed as before 1.8.
- Pictures whose data is copied from their file (JPEG, other
  PNGs) and all else of an included PDF file are written as before at every
  level. So contents in one stream are copied with the filters they have.
- A `\pdfobj` stream is the job's own data: it is written as sent, at every
  level, and never gets a second filter. (Packages set level 0 around such an
  object, for example XMP metadata, and the message does not carry that.)
- **Engine 1 (XeTeX mode).** The three fields are read and checked, and
  otherwise ignored: the XDV driver's rules hold (part 2).
- RENDER mode 1 and the renders of a page range follow the same rules. The
  bytes of a PDF do not depend on earlier renders.
- The marks, numbers, lengths of the lists and all replies are those of 1.7.

SETTINGS' `last` (1.1) is at most 1048576, like the numbers of OBJECT and
PAGE; a larger one is ERROR 14. This backend refuses it in every minor
version.

## 2. XeTeX mode: the version specials

In a job of minor version 8, RENDER mode 0, the specials `pdf:majorversion
<n>` and `pdf:minorversion <n>` of the job's first page set the version in
the file's header, also when the range rendered begins later. The last of
each counts; without them they are 1 and 7. Specials on other pages are
ignored, as by the XDV driver.

Versions 1.5 to 1.9 and 2.0 are written. Any other leaves `%PDF-1.7`. That
includes 1.3 and 1.4, for which the XDV driver writes a file without object
streams and with a cross-reference table; this backend does not. Earlier
minor versions ignore both specials. Only the header changes; the XDV driver
also leaves out /CIDSet in 2.0.
