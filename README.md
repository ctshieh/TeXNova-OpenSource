# TeXNova-OpenSource

The GPL-licensed parts that TeXNova, a macOS LaTeX editor, ships or uses.
Everything in this repository outside `texmf-gpl/` is under the **GNU General
Public License, version 2 or (at your option) any later version**
([COPYING](COPYING)). `texmf-gpl/` holds TeX packages that third parties wrote,
each under its own license, named in
[texmf-gpl/PACKAGES.tsv](texmf-gpl/PACKAGES.tsv).
The TeXNova app itself, its NovaTeX engine and its other components are
**not** covered by this licence: they are separate programs that only run
`novatex-pdf` as its own process, and are closed source.

[繁體中文說明在下方](#繁體中文)

## Contents

| Directory | What it is | Used by |
|---|---|---|
| [`novatex-pdf/`](novatex-pdf) | TeXNova's PDF backend: a separate program that writes PDF from pages NovaTeX has typeset (pdfTeX mode) and from XeTeX pages. It ports parts of pdfTeX and dvipdfmx/xdvipdfmx, both GPL. | Shipped inside TeXNova.app as `Contents/MacOS/novatex-pdf` |
| [`ttf2type1/`](ttf2type1) | A TrueType (TTF/TTC) to Type 1 converter for pdfLaTeX's CJKutf8: one Type 1 subfont per Unicode plane, with TFM, map and `.fd` files. Its cwTeX Q preset and `build-cwtexq-package.sh` make the `cwtex-q-*` font packages that TeXNova's Library downloads. See [ttf2type1/README.md](ttf2type1/README.md). | The cwTeX Q packages of TeXNova's Library (Bundle Manager), version 0.42-2; the reference for TeXNova's font conversion |
| [`texmf-gpl/`](texmf-gpl) | The complete, unmodified source of the GPL and LGPL TeX packages (pgfplots, xypic, cm-super and others) whose files TeXNova ships. Third parties wrote them. See [texmf-gpl/README.md](texmf-gpl/README.md). | Shipped inside TeXNova.app as `Contents/Resources/texmf-gpl` |

### Versions

Each TeXNova release has a GitHub release here whose attached
`novatex-pdf-<version>-<commit>-src.tar.gz` is the exact source of the
`novatex-pdf` in that release, byte for byte the archive inside the app
(`Contents/Resources/Licenses/novatex-pdf/`). The app's Help ▸
Acknowledgements window and that folder's `NOTICE.txt` name the archive and
its SHA-256. Release tags are named `texnova-<app version>`; the source of
each backend version is also tagged `novatex-pdf-<version>-<commit>`.

For releases after Beta 0.1.3, the source of the TeX packages is the folder
`texmf-gpl/` at the release's tag.

| TeXNova | Release | novatex-pdf | Source commit | Source tag |
|---|---|---|---|---|
| TeXNova Beta 0.1.3 (website edition) | `texnova-0.1.3` | 0.1.0 | TeXNova-macOS `a2c6854ed6c4ad2e095438b10d976c0d46596a55` | `novatex-pdf-0.1.0-a2c6854` |

### Updating novatex-pdf/

`sh tools/export-novatex-pdf.sh PRIVATE_REPO COMMIT` replaces `novatex-pdf/`
with the crate at that commit and runs `tools/check-public.sh`, which fails
while the tree still names internal process references; reword them
(comments and docs only), run `sh tools/check-public.sh` again, then commit.

## Building

### novatex-pdf

Needs Rust (stable). From `novatex-pdf/`:

```sh
cargo build --locked --release
target/release/novatex-pdf --version
```

`Cargo.lock` pins the dependencies (ttf-parser, miniz_oxide, adler2; all
MIT/Apache-2.0-compatible). See [`novatex-pdf/README.md`](novatex-pdf/README.md)
for the command line. TeXNova builds the same source with
`cargo build --locked --release --target aarch64-apple-darwin` (or
`x86_64-apple-darwin`) and `MACOSX_DEPLOYMENT_TARGET=14.0`.

To use a modified `novatex-pdf` with TeXNova, replace
`TeXNova.app/Contents/MacOS/novatex-pdf` with your build (then re-sign the
app ad hoc: `codesign --force --deep --sign - TeXNova.app`).

### ttf2type1

Needs Python 3.9 or later (standard library only). Any TrueType font:

```sh
python3 -I ttf2type1/ttf2type1.py OUTDIR --font FONT.ttf [--family NAME]
```

The full guide, with installation into a TeX tree, a CJKutf8 example, the cwTeX Q
preset and troubleshooting, is [`ttf2type1/README.md`](ttf2type1/README.md)
(Traditional Chinese and English).

## Getting the source on request

If you cannot download a release, write to the TeXNova developer (address on
the TeXNova website) and you will be sent the same archive, for at least three
years after that version was last distributed, at no more than the cost of
sending it.

---

## 繁體中文

這個 repository 收錄 TeXNova（macOS LaTeX 編輯器）隨附或使用的 GPL 授權部分。除了 `texmf-gpl/`，內容都依 **GNU 通用公共授權第 2 版或（由你選擇）任何更新版本**（[COPYING](COPYING)）授權。`texmf-gpl/` 是別人寫的 TeX 套件，各自保有自己的授權，列在 [texmf-gpl/PACKAGES.tsv](texmf-gpl/PACKAGES.tsv)。TeXNova App 本身、NovaTeX 引擎與其他元件**不**適用此授權：它們是另外的程式，只以獨立行程執行 `novatex-pdf`，不公開原始碼。

### 內容

| 目錄 | 說明 | 用在哪裡 |
|---|---|---|
| [`novatex-pdf/`](novatex-pdf) | TeXNova 的 PDF 後端，獨立程式，把 NovaTeX 排好的頁面（pdfTeX 模式）與 XeTeX 頁面寫成 PDF。移植了 pdfTeX 與 dvipdfmx／xdvipdfmx 的部分程式碼（皆為 GPL）。 | 隨 TeXNova.app 出貨，位置 `Contents/MacOS/novatex-pdf` |
| [`ttf2type1/`](ttf2type1) | TrueType（TTF／TTC）轉 Type 1 的工具，供 pdfLaTeX 的 CJKutf8 使用：每個 Unicode 平面一個 Type 1 子字型，附 TFM、map 與 `.fd`。其 cwTeX Q 預設與 `build-cwtexq-package.sh` 產生 TeXNova 資源庫下載的 `cwtex-q-*` 字型套件。用法見 [ttf2type1/README.md](ttf2type1/README.md)。 | TeXNova 資源庫（Bundle Manager）的 cwTeX Q 套件，版本 0.42-2；TeXNova 字型轉換的參考實作 |
| [`texmf-gpl/`](texmf-gpl) | TeXNova 內附檔案的 GPL 與 LGPL TeX 套件（pgfplots、xypic、cm-super 等）的完整原始檔，沒有修改過，都是別人寫的。說明見 [texmf-gpl/README.md](texmf-gpl/README.md)。 | 隨 TeXNova.app 出貨，位置 `Contents/Resources/texmf-gpl` |

### 版本

每個 TeXNova 版本在這裡都有一個 GitHub release，附上的 `novatex-pdf-<版本>-<commit>-src.tar.gz` 就是該版 `novatex-pdf` 的完整原始碼，與 App 內 `Contents/Resources/Licenses/novatex-pdf/` 的封存檔逐位元組相同。App 的「輔助說明 ▸ 致謝與開放原始碼授權」與該資料夾的 `NOTICE.txt` 列出檔名與 SHA-256。release 的 tag 為 `texnova-<App 版號>`，每個後端版本的原始碼另有 tag `novatex-pdf-<版本>-<commit>`；對照表見上方英文段落。Beta 0.1.3 之後的版本，內附 TeX 套件的原始檔是該版 tag 的 `texmf-gpl/` 資料夾。

### 建置

- **novatex-pdf**：需要 Rust（stable）。在 `novatex-pdf/` 執行 `cargo build --locked --release`。依賴由 `Cargo.lock` 固定。要讓 TeXNova 改用你修改後的版本，替換 `TeXNova.app/Contents/MacOS/novatex-pdf`，再以 `codesign --force --deep --sign - TeXNova.app` 重新簽章。
- **ttf2type1**：需要 Python 3.9 以上（只用標準函式庫），可轉任何 TrueType 字型：`python3 -I ttf2type1/ttf2type1.py OUTDIR --font 字型.ttf`。安裝、CJKutf8 範例、cwTeX Q 預設與疑難排解見 [`ttf2type1/README.md`](ttf2type1/README.md)。

### 來信索取原始碼

無法下載 release 時，可寫信給 TeXNova 開發者（地址見 TeXNova 網站）索取同一份封存檔。自該版本最後一次散布起至少三年內有效，費用不超過寄送成本。
