# texmf-gpl: source of the GPL and LGPL TeX packages in TeXNova

[繁體中文說明在下方](#繁體中文)

TeXNova.app ships files of these TeX Live packages, unmodified, in
`Contents/Resources/texmf-gpl`. This folder has the complete source of each
package at the revision the app ships.

Third parties wrote these packages, and each keeps its own license, named in
[`PACKAGES.tsv`](PACKAGES.tsv). NovaTeX and TeXNova's own code are closed
source and are not here.

| File | What it holds |
|---|---|
| [`PACKAGES.tsv`](PACKAGES.tsv) | Each package: version, TeX Live revision, license, origin, archive and its SHA-256 |
| `packages/` | One archive for each package: run-time files, documentation and sources, unmodified |
| [`SOURCES.tsv`](SOURCES.tsv) | Every file in the archives with its SHA-256 |
| `LICENSES/` | The license texts, as the app ships them |

- An archive named `NAME-rREVISION.tar.gz` holds the package as TeX Live has it
  at that revision. An archive named `NAME-VERSION.tar.gz` is the upstream
  source archive.
- To rebuild a package's files, run its `.ins` or `.dtx` file through `tex` or
  `latex`, or its own makefile, as its documentation says. Where
  `source_files` is 0, the run-time files are the source: macro files, Type 1
  fonts and hyphenation patterns.
- The app ships one file of `beamer`: `xmpmulti.sty`, which is under the GPL.
- `hyph-utf8` (MIT) is here because its scripts made some files of the `hyphen-*`
  packages. The app ships nothing under its name.
- To use changed files with TeXNova, put them in your `TEXMFHOME` or beside the
  document.
- The source for a TeXNova release is this folder at the tag
  `texnova-<app version>`.

## 繁體中文

TeXNova.app 的 `Contents/Resources/texmf-gpl` 內附這些 TeX Live 套件的檔案，沒有修改過。這個資料夾是每個套件的完整原始檔，版本和 App 內附的相同。

這些套件都是別人寫的，各自保有自己的授權，列在 [`PACKAGES.tsv`](PACKAGES.tsv)。NovaTeX 和 TeXNova 自己的程式碼是閉源，不在這裡。

- `packages/`：每個套件一個壓縮檔，含執行檔案、說明文件和原始檔。`名稱-r修訂號.tar.gz` 是 TeX Live 該修訂號的完整套件，`名稱-版本.tar.gz` 是上游的原始壓縮檔。
- [`SOURCES.tsv`](SOURCES.tsv)：壓縮檔內每個檔案的 SHA-256。
- `LICENSES/`：授權全文，和 App 內附的相同。
- 某個 TeXNova 版本對應的原始檔，是這個資料夾在 tag `texnova-<App 版號>` 的內容。
