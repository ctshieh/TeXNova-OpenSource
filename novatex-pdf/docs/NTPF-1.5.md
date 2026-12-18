# NTPF 1.5

NTPF 1.5 is NTPF 1.4 (NTPF-1.4.md) plus two trailing fields of OBJECT 3
(§1). It also states how a backend writes the records of a XeTeX-mode job
(SETTINGS engine 1), in every minor version (§2). The other candidates in
NTPF-1.5-draft.md are left to a later minor version.

## 1. OBJECT 3: the resource name and the form matrix (1.5)

A job of minor version 5 or later adds two fields after OBJECT 3's 1.4
fields (alpha group, suppress). They are required in such a job.

| Field | Type | Value |
|---|---|---|
| resource prefix | `u8` | 0: the image's resource name is `/Im`*n*; 1: `/Fm`*n* (*n* is the image index) |
| matrix | `u8` | 0: a PDF page's form has `/Matrix` only when the page has a non-zero `/Rotate` (pdfTeX); 1: it always has `/Matrix`, `[1 0 0 1 0 0]` without a rotation (the XDV driver) |

- Any other value is ERROR 14.
- PNG and JPEG images have no `/Matrix`, so the matrix field does nothing for them.
- A job of 1.4 or earlier lacks both fields and is read as prefix 0,
  matrix 0. A pdfTeX-mode job sends 0 and 0 and gets the 1.4 bytes.
- `/Matrix` for `/Rotate` r (taken mod 360) and page box
  `[x0 y0 x1 y1]`: 90 gives `[0 -1 1 0 x0−y0 x1+y0]`, 180 gives
  `[-1 0 0 -1 x0+x1 y0+y1]`, 270 gives `[0 1 -1 0 x0+y1 y0−x0]`.

## 2. XeTeX mode (engine 1), every minor version

The backend honours these records in engine 1 with the same meaning as
in engine 0:
- OBJECT 3 with the tag 5 marks;
- tag 7 with OBJECT 2;
- tag 8 with OBJECT 8;
- OBJECT 7;
- OBJECT 5 and 6 with SETTINGS' first outline;
- SETTINGS' info and catalog;
- tag 4: literals, color stacks, \pdfsetmatrix, \pdfsave and \pdfrestore.

It writes them as XeTeX's XDV driver does, in these ways:

- **Images.** No `/PTEX.*` keys, whatever suppress is. The page that
  shows an image has no page `/Group`. Positions are those of tag 5. The
  page's origin is TeX's (0, 0), as the driver places it.
- A PDF page's Form is placed at `cm [sx 0 0 sy (h − sx·x0·k) (v − sy·y0·k)]`,
  where (h, v) is tag 5's reference point and (x0, y0) is the lower-left
  corner of the selected box itself (also for a page with `/Rotate`).
  sx and sy are tag 5's width and height over the box's size as shown,
  each applied on its own. The engine sends the reference point; the
  backend subtracts the corner. In pdfTeX mode k = 1. In XeTeX mode
  k = 72/72.27, because the XDV driver takes the corner as points.
- Image XObjects in XeTeX mode: PNG samples and their `/SMask` are
  `/FlateDecode`; a JPEG is copied as it is, `/DCTDecode`.
- **Annotations.** A link (tag 7 kind 1) is `/Type /Annot /Subtype
  /Link`, its attr, `/Rect`, then `/A` and the action. A user action's
  text is the `/A` dictionary. An annotation of kind 0 is
  `<< ⟨text⟩ /Rect [..] >>`, and the backend adds no `/Type`.
- **Outlines.** The root has `/First /Last /Count` and no `/Type`. An
  entry whose action is an empty user action (`user` with empty text) has
  no `/A`; its attr carries `/Dest`. In engine 0 such an entry keeps
  `/A n 0 R`, as pdfTeX writes it.
- **/Info.** SETTINGS' info text as it is. `/Creator` is the XDV comment,
  `/CreationDate` the XeTeX-mode date, and `/Producer` SETTINGS' producer
  or else the backend's name. Each of these is left out when the text
  already names its key.
- **Tag 4.** A literal set at the current point is written between a
  translation to that point and one back. \pdfsetmatrix at (x, y) is
  `T(x, y) M T(−x, −y)`. These place everything where pdfTeX's moved
  origin puts it. Color stacks carry from page to page as in pdfTeX
  mode.
- **Catalog.** SETTINGS' catalog text follows `/Pages`. `/OpenAction`
  comes from that text only: the backend ignores SETTINGS' open action.
  The backend adds no `/PageMode`.

In every minor version and both engines, OBJECT 6 with action 0 is ERROR 14.
