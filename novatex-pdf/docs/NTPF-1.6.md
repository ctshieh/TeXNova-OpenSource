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
virtual font are used. It keys the local fonts by the virtual font's FONT
id, the amount and the local FONT id. They depend on the job's messages
alone: a resident backend and a fresh one write the same bytes.

Both render modes draw virtual fonts (mode 1 since 1.6).

Limits:
- The font lists of the expanded virtual fonts of a job, one for each pair
  of a virtual font and an amount, have at most 16384 entries. FONT_EXPANDs
  are served in the order of their ids; a virtual font whose list no longer
  fits is drawn at the given positions with its local fonts unexpanded, and
  the backend says so on stderr.
- The packets of a job execute at most 64 commands for each mark, and
  2^20 more; packets nest at most 10 deep. Beyond: ERROR 10.

## Every minor version

- A virtual font's character in a form is drawn as on a page (it was
  ERROR 2).
- Forms nest at most 128 deep, inline and by OBJECT 4. Beyond: ERROR 14.
