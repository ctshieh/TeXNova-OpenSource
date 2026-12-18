# TeXNova-OpenSource

The GPL-licensed parts that TeXNova, a macOS LaTeX editor, ships or uses.
Everything in this repository is under the **GNU General Public License,
version 2 or (at your option) any later version** ([COPYING](COPYING)).
The TeXNova app itself, its NovaTeX engine and its other components are
**not** covered by this licence: they are separate programs that only run
`novatex-pdf` as its own process, and are closed source.

[繁體中文說明在下方](#繁體中文)

## Contents

| Directory | What it is | Used by |
|---|---|---|
| [`novatex-pdf/`](novatex-pdf) | TeXNova's PDF backend: a separate program that writes PDF from pages NovaTeX has typeset (pdfTeX mode) and from XeTeX pages. It ports parts of pdfTeX and dvipdfmx/xdvipdfmx, both GPL. | Shipped inside TeXNova.app as `Contents/MacOS/novatex-pdf` |
| [`cwtexq-tools/`](cwtexq-tools) | The scripts that convert the cwTeX Q v0.42 TrueType fonts (GPL-2.0-or-later with a font embedding exception, and OFL 1.1 for the ZH families) to the Type 1 subfonts of the `cwtex-q-*` font packages that TeXNova's Library downloads. | The cwTeX Q packages of TeXNova's Library (Bundle Manager), version 0.42-2 |

### Versions

Each TeXNova release has a GitHub release here whose attached
`novatex-pdf-<version>-<commit>-src.tar.gz` is the exact source of the
`novatex-pdf` in that release, byte for byte the archive inside the app
(`Contents/Resources/Licenses/novatex-pdf/`). The app's Help ▸
Acknowledgements window and that folder's `NOTICE.txt` name the archive and
its SHA-256. Release tags are named `texnova-<app version>`; the source of
each backend version is also tagged `novatex-pdf-<version>-<commit>`.

| TeXNova | Release | novatex-pdf | Source commit | Source tag |
|---|---|---|---|---|
| TeXNova Beta 0.1.3 (Gen-3 website edition) | `texnova-0.1.3` | 0.1.0 | TeXNova-macOS `a2c6854ed6c4ad2e095438b10d976c0d46596a55` | `novatex-pdf-0.1.0-a2c6854` |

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

### cwtexq-tools

Needs Python 3 (standard library only) and the `ttf/` folder of
[cwtex-q-fonts-TTFs v0.42](https://github.com/l10n-tw/cwtex-q-fonts-TTFs/releases/tag/v0.42)
(its parent folder holds `copying.txt`, `license.txt`, `OFL.txt`, `README.md`).

```sh
CWTEXQ_TOOL=cwtexq-tools/cwtexq-type1.py CWTEXQ_NOTES=cwtexq-tools/cwtexq-fonts.md \
    sh cwtexq-tools/build-cwtexq-package.sh path/to/cwtex-q-fonts-TTFs-0.42/ttf out
```

This writes the `cwtex-q-base` and `cwtex-q-<family>` packages to `out/`.
The converter alone: `python3 -I cwtexq-tools/cwtexq-type1.py OUTDIR --ttf-dir TTF_DIR [--zh]`.
The tool checks each TTF against v0.42's SHA-256. Its notes (in Traditional
Chinese) are in [`cwtexq-fonts.md`](cwtexq-tools/cwtexq-fonts.md).

## Getting the source on request

If you cannot download a release, write to the TeXNova developer (address on
the TeXNova website) and you will be sent the same archive, for at least three
years after that version was last distributed, at no more than the cost of
sending it.

---

## 繁體中文

這個 repository 收錄 TeXNova（macOS LaTeX 編輯器）隨附或使用的 GPL 授權部分。內容全部依 **GNU 通用公共授權第 2 版或（由你選擇）任何更新版本**（[COPYING](COPYING)）授權。TeXNova App 本身、NovaTeX 引擎與其他元件**不**適用此授權：它們是另外的程式，只以獨立行程執行 `novatex-pdf`，不公開原始碼。

### 內容

| 目錄 | 說明 | 用在哪裡 |
|---|---|---|
| [`novatex-pdf/`](novatex-pdf) | TeXNova 的 PDF 後端，獨立程式，把 NovaTeX 排好的頁面（pdfTeX 模式）與 XeTeX 頁面寫成 PDF。移植了 pdfTeX 與 dvipdfmx／xdvipdfmx 的部分程式碼（皆為 GPL）。 | 隨 TeXNova.app 出貨，位置 `Contents/MacOS/novatex-pdf` |
| [`cwtexq-tools/`](cwtexq-tools) | 把 cwTeX Q v0.42 TrueType 字型（一般版 GPL-2.0-or-later 加字型嵌入例外，ZH 版 OFL 1.1）轉成 Type 1 子字型、打包成 `cwtex-q-*` 字型套件的腳本。 | TeXNova 資源庫（Bundle Manager）下載的 cwTeX Q 套件，版本 0.42-2 |

### 版本

每個 TeXNova 版本在這裡都有一個 GitHub release，附上的 `novatex-pdf-<版本>-<commit>-src.tar.gz` 就是該版 `novatex-pdf` 的完整原始碼，與 App 內 `Contents/Resources/Licenses/novatex-pdf/` 的封存檔逐位元組相同。App 的「輔助說明 ▸ 致謝與開放原始碼授權」與該資料夾的 `NOTICE.txt` 列出檔名與 SHA-256。release 的 tag 為 `texnova-<App 版號>`，每個後端版本的原始碼另有 tag `novatex-pdf-<版本>-<commit>`；對照表見上方英文段落。

### 建置

- **novatex-pdf**：需要 Rust（stable）。在 `novatex-pdf/` 執行 `cargo build --locked --release`。依賴由 `Cargo.lock` 固定。要讓 TeXNova 改用你修改後的版本，替換 `TeXNova.app/Contents/MacOS/novatex-pdf`，再以 `codesign --force --deep --sign - TeXNova.app` 重新簽章。
- **cwtexq-tools**：需要 Python 3（只用標準函式庫）與 cwtex-q-fonts-TTFs v0.42 的 `ttf/` 資料夾，指令見上方英文段落。工具會核對每個 TTF 的 v0.42 SHA-256。說明文件為 [`cwtexq-fonts.md`](cwtexq-tools/cwtexq-fonts.md)。

### 來信索取原始碼

無法下載 release 時，可寫信給 TeXNova 開發者（地址見 TeXNova 網站）索取同一份封存檔。自該版本最後一次散布起至少三年內有效，費用不超過寄送成本。
