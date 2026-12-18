# novatex-pdf — NovaTeX's PDF backend

`novatex-pdf` writes PDF from pages that a TeX engine has already typeset.
It is a program of its own: the engine (NovaTeX) starts it and describes
each job in NTPF ([docs/NTPF.md](docs/NTPF.md)) over a pipe; nothing is
linked. It also reads XDV files, as xdvipdfmx does.

```sh
cargo build --release
target/release/novatex-pdf --serve            # the engine's protocol on stdin/stdout
target/release/novatex-pdf in.xdv -o out.pdf  # an XDV file (fonts via kpsewhich)
target/release/novatex-pdf in.ntpf -o out.pdf # a recorded NTPF stream
```

NovaTeX finds the program through `NOVATEX_PDF_BACKEND`, beside its own
executable, or — in a development checkout — in this crate's
`target/release` or `target/debug`, whichever is newer. Build this crate
before running `novatex-core`'s PDF tests.

## License

GPL-2.0-or-later (see [COPYING](COPYING)). The writer ports parts of:

- pdfTeX (pdftex.web, writefont.c, writet1.c, writeimg.c, writepng.c,
  writejpg.c, pdftoepdf.cc, mapfile.c, utils.c, tounicode.c) by Hàn Thế
  Thành and the pdfTeX team, GPL;
- dvipdfmx / xdvipdfmx by Mark A. Wicks, Jin-Hwan Cho, Shunsaku Hirata
  and the dvipdfmx project team, GPL;
- the virtual-font and TFM handling of TeX and pdfTeX (tex.web by Donald
  E. Knuth).

## Layout

| Path | What |
|---|---|
| `src/pdf.rs`, `src/pdf/` | the pdfTeX-mode writer: pages, fonts (Type 1 subsets, `epdf_font`), images |
| `src/pdf/xdv/` | the XeTeX-mode writer, a port of xdvipdfmx |
| `src/vf.rs` | virtual fonts' packets (do_vf_packet) |
| `src/wire.rs`, `src/server.rs` | NTPF framing and the job the backend keeps |
| `src/layout.rs`, `src/expand.rs`, `src/font.rs`, … | the page and document model NTPF decodes to |
| `src/xdv_cli.rs` | the command line's XDV input |
