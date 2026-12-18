# ttf2type1：TrueType → CJKutf8 Type 1 子字型

[English below](#english)

`ttf2type1.py` 把一個 TrueType 字型（`.ttf`，或 `.ttc` 字型集中的一款）轉成 pdfLaTeX 的 CJKutf8 套件能直接使用的 Type 1 子字型。每個用到的 Unicode 平面（U+hh00–hhFF）產生一個子字型，連同 TFM、pdfTeX map 檔與 CJKutf8 的 `.fd` 字族定義。不需要 FontForge、ttf2tfm、fontTools 或 t1utils，只用 Python 標準函式庫，執行時不連網。

cwTeX Q 是其中一個範例：`--preset cwtexq` 依 cwTeX Q v0.42 的檔名與 SHA-256 一次轉五款字族，TeXNova 資源庫的 `cwtex-q-*` 套件就是這樣做出來的（見[cwTeX Q 預設](#cwtex-q-預設)）。

授權：GPL-2.0-or-later（[COPYING](COPYING)）。轉出的字型仍受原字型授權約束，見[授權與 fsType](#授權與-fstype)。

## 輸出

以字族名 `arplming` 為例，輸出目錄裡會有：

| 檔案 | 用途 |
|---|---|
| `arplmingu<hh>.pfb` | Type 1 字型程式，每個平面一個（如 `arplmingu4e.pfb` 是 U+4E00–4EFF）。字形名 `uniXXXX`、內建編碼，不需要 `.enc`；pdfTeX 依字形名產生 ToUnicode，PDF 可搜尋與複製 |
| `arplmingu<hh>.tfm` | TeX 字型度量。設計大小 10pt，1em = 設計大小 |
| `arplmingu<hh>.afm` | 同一組度量的 AFM，TeX 執行時用不到 |
| `arplming.map` | pdfTeX map，每個子字型一行 |
| `c70arplming.fd` | CJKutf8（C70 編碼）字族定義，含 `m/n` 與 `bx/n`（`\CJKbold` 假粗體）；pdfTeX 輸出 PDF 時它會自己用 `\pdfmapfile` 載入 `arplming.map` |
| `c70<別名>.fd` | 每個 `--alias` 一個，指向同一組子字型 |
| `cwtexq-manifest.json` | 每個檔案的大小與 SHA-256、來源字型雜湊、平面清單與統計 |
| 授權檔 | `--license` 指定的檔案原樣複製 |

只轉 BMP（U+0020–FFFF，不含控制字元）。輪廓：TrueType 二次曲線以升階精確轉成三次曲線，座標縮放到 1000 units/em 後取整數（這是唯一的誤差，`--measure` 可量），方向改成 PostScript 慣例，不加 hints。

## 需求

- Python 3.9 以上（macOS 的 `/usr/bin/python3` 即可）。
- 使用輸出時需要 TeX Live 或 MacTeX 的 pdfLaTeX 與 `cjk` 套件（CJKutf8）。

## 轉換任一 TrueType 字型

以下用 TeX Live 內附的文鼎 PL 明體 `bsmi00lp.ttf`（Arphic Public License，可嵌入）示範；換成你的字型路徑即可。

```sh
FONT=$(kpsewhich bsmi00lp.ttf)
LICENSE=$(kpsewhich -var-value TEXMFDIST)/doc/fonts/arphic-ttf/ARPHICPL.txt
python3 -I ttf2type1/ttf2type1.py out-arplming --font "$FONT" --family arplming --license "$LICENSE"
```

輸出 `arplming: 13967 glyphs in 101 planes, … s`。這個字型的 OS/2 fsType 是「僅限預覽與列印嵌入」，所以會先印出一行警告（見下方）。

### 選項

| 選項 | 說明 |
|---|---|
| `OUTDIR` | 輸出目錄（第一個參數，不存在就建立；已有的 manifest 會合併） |
| `--font FILE` | TrueType 字型：`.ttf`、`.ttc`，或以 TrueType 輪廓（glyf）做的 `.otf`。CFF 輪廓的 OpenType（多數 `.otf`）不轉 |
| `--face N` | 字型集（`.ttc`）中第幾款，從 0 算，預設 0。範圍外或用在非字型集上會報錯 |
| `--family NAME` | CJK 字族名，也就是 `\begin{CJK}{UTF8}{NAME}`、子字型前綴 `NAMEu<hh>` 與 `NAME.map`。只能用小寫英文字母與數字。省略時取字型的 PostScript 名（name ID 6），沒有就取字族名（ID 1），轉小寫並只留字母數字 |
| `--weight W` | Type 1 的 `/Weight`，預設取字型的子字族名（ID 2，如 Regular、Light） |
| `--alias NAME` | 另一個 CJK 字族名，多產生一個 `c70NAME.fd` 指向同一組子字型。可重複 |
| `--license FILE` | 要和輸出放在一起的授權檔，可重複。沒有給時會警告 |
| `--planes HH,HH,…` | 只產生這些平面（十六進位，如 `4e,ff`）。每個平面仍是完整的，部分建置的檔案與完整建置逐位元組相同 |
| `--measure` | 取樣量測每段曲線取整後的誤差，寫進 manifest 並印出最大值與 RMS（單位 1/1000 em） |

`.ttc` 的例子（字型集第 2 款，只轉 U+4E00–4EFF）：

```sh
python3 -I ttf2type1/ttf2type1.py out-ttc --font "/path/to/Font.ttc" --face 1 --planes 4e
```

### 會拒絕的字型

- 可變字型（有 `fvar` 表）：請先取出靜態字重再轉。
- 沒有可用的 Unicode cmap（格式 4 或 12 的 (3,10)、(0,4)、(3,1)、(0,3) 子表）。
- OS/2 fsType 為 Restricted License embedding（不允許嵌入）。
- CFF 輪廓的 OpenType、不是 TrueType 的檔案、缺必要表格的檔案。

以上都會印出原因並以結束碼 1 停止，不會留下半套輸出。

## 安裝到 TeX 樹

最簡單是放進個人的 `TEXMFHOME`（macOS 的 MacTeX 預設是 `~/Library/texmf`），放進去就找得到，不必跑 `mktexlsr`：

```sh
TEXMFHOME=$(kpsewhich -var-value TEXMFHOME)
mkdir -p "$TEXMFHOME/fonts/type1/ttf2type1/arplming" "$TEXMFHOME/fonts/tfm/ttf2type1/arplming" \
    "$TEXMFHOME/fonts/map/pdftex/ttf2type1" "$TEXMFHOME/tex/latex/ttf2type1" "$TEXMFHOME/doc/fonts/arplming"
cp out-arplming/*.pfb "$TEXMFHOME/fonts/type1/ttf2type1/arplming/"
cp out-arplming/*.tfm "$TEXMFHOME/fonts/tfm/ttf2type1/arplming/"
cp out-arplming/arplming.map "$TEXMFHOME/fonts/map/pdftex/ttf2type1/"
cp out-arplming/c70*.fd "$TEXMFHOME/tex/latex/ttf2type1/"
cp out-arplming/ARPHICPL.txt out-arplming/cwtexq-manifest.json "$TEXMFHOME/doc/fonts/arplming/"
kpsewhich c70arplming.fd arplming.map arplmingu4e.tfm arplmingu4e.pfb
```

最後一行應印出四個路徑。

**map 檔：** 用 pdfLaTeX 直接輸出 PDF 時不必做任何事，`.fd` 會在用到字族時自己 `\pdfmapfile{+arplming.map}`。若要讓 dvips、DVI 流程或所有文件都預先認得這些字型，再登記 map：

```sh
updmap-user --enable Map=arplming.map
```

`updmap-user` 會改用個人的 map 設定（它會印出警告說明這點），之後 TeX Live 更新系統 map 時要再跑 `updmap-user`。系統層級安裝則改放 `TEXMFLOCAL`，執行 `mktexlsr` 與 `updmap-sys --enable Map=arplming.map`。

## CJKutf8 範例

```latex
\documentclass{article}
\usepackage{CJKutf8}
\begin{document}
\begin{CJK}{UTF8}{arplming}
繁體中文測試：文鼎明體轉成 Type 1。
\end{CJK}
\end{document}
```

```sh
pdflatex test.tex
pdffonts test.pdf
```

`pdffonts` 會列出 `XXXXXX+arplmingu4e` 等 `Type 1`、`emb yes`、`sub yes`、`uni yes` 的字型，表示已嵌入子集並帶 ToUnicode。

## cwTeX Q 預設

cwTeX Q 是 TeXNova 用的繁中字型。下載 [cwtex-q-fonts-TTFs v0.42](https://github.com/l10n-tw/cwtex-q-fonts-TTFs/releases/tag/v0.42) 並解開，`ttf/` 有十個 TTF，上一層有 `copying.txt`、`license.txt`、`OFL.txt`、`README.md`。

```sh
TTF=~/Downloads/cwtex-q-fonts-TTFs-0.42/ttf
python3 -I ttf2type1/ttf2type1.py out-cwtex --preset cwtexq --ttf-dir "$TTF"
python3 -I ttf2type1/ttf2type1.py out-cwtex-zh --preset cwtexq --ttf-dir "$TTF" --zh
```

- 第一行轉五款一般版（GPL-2.0-or-later 加字型嵌入例外）：字族 `cwming`、`cwkai`、`cwhei`、`cwyuan`、`cwfangsong`，別名 `tnming` 等。
- `--zh` 轉五款 ZH 版（OFL 1.1，只有漢字與平面 30、ff 的標點）：字族 `cwmingzh` 等，別名 `shenming`、`shenhei`、`shenfs`。
- 可在最後列出字族鍵只轉部分：`ming kai hei yuan fangsong`。
- 沒有 `--font` 時預設就是這個 preset，`--preset cwtexq` 可省略。
- `--license-dir DIR`：授權檔不在 TTF 目錄或其上一層時，指定 v0.42 解開的資料夾（也可設 `CWTEXQ_LICENSE_DIR`）。一般版缺 `copying.txt`、`license.txt`，或 ZH 版缺 `OFL.txt` 時停止。
- 省略 `--ttf-dir` 時依序找 `$CWTEXQ_TTF_DIR`、`~/Library/Application Support/TeXNova/CJK Fonts`、`~/Library/Fonts`、`/Library/Fonts`、`~/Downloads/cwtex-q-fonts-TTFs-0.42*/ttf`。

**SHA-256 檢查：** preset 會核對每個 TTF 是否為 v0.42 的原檔。不符時印出 `…: SHA-256 … is not cwTeX Q v0.42's (--any-version converts it anyway)` 並以結束碼 1 停止，不產生該字族。確定要轉其他版本時加 `--any-version`。通用模式（`--font`）不檢查雜湊。

**打包成 TeXNova 資源庫套件：** `build-cwtexq-package.sh` 把兩次轉換的結果分成 `cwtex-q-base` 與五個 `cwtex-q-<字族>` texmf 樹，每個附 `manifest.json`、NOTICE、授權檔，一般版另附原始 TTF（GPL-2 §3(a)）：

```sh
CWTEXQ_TOOL=ttf2type1/ttf2type1.py CWTEXQ_NOTES=ttf2type1/cwtexq-fonts.md \
    sh ttf2type1/build-cwtexq-package.sh ~/Downloads/cwtex-q-fonts-TTFs-0.42/ttf out-packages
```

完整十款約需一兩分鐘。`cwtexq-fonts.md` 是 cwTeX Q 轉換的詳細說明（字族、別名、字形差異、授權）。

## 授權與 fsType

- 工具本身：GPL-2.0-or-later。
- 轉出的字型是原字型的衍生物，**依原字型授權**散布。用 `--license` 把原授權檔放在輸出旁邊，散布時一起附上。改名、保留字型名稱（如 OFL 的 Reserved Font Name）等條件請自行核對。
- OS/2 fsType 的嵌入權限：
  - Restricted License（`0x0002`）：拒絕轉換。
  - Preview & Print（`0x0004`）、Editable（`0x0008`）、No subsetting（`0x0100`）、Bitmap only（`0x0200`）：轉換，但印出警告。本工具與 pdfTeX 都會嵌入子集，No subsetting 的字型嚴格來說只允許完整嵌入。
  - Installable（`0x0000`）：不警告。
- fsType 只是字型內的旗標，實際權利以字型授權條款為準。

## 疑難排解

| 現象 | 原因與處理 |
|---|---|
| `pdfTeX warning: … fontmap entry for 'arplmingu00' already exists, duplicates ignored` | 同一份文件用了主字族和別名（兩個 `.fd` 都載入同一個 map），或已用 `updmap-user` 登記過。無害，可忽略 |
| ``LaTeX Font Warning: Font shape `C70/arplming/m/n' undefined``，接著 `Font cyberb65 at 600 not found` | 找不到 `c70arplming.fd`，CJK 改用預設字族 cyberbit 又找不到。用 `kpsewhich c70arplming.fd` 確認安裝位置，以及文件裡的字族名與 `--family` 一致 |
| `! Font C70/arplming/m/n/10/4e=arplmingu4e at 10.0pt not loadable: Metric (TFM) file not found`，編譯中止 | TFM 沒裝到 `fonts/tfm` 下；或文件用到字型完全沒有的平面（如明體裡的韓文 `/d5`），或 BMP 以外的字（如 U+20000 會找 `arplmingu0200`）。改用涵蓋這些字的字型，或把這些字放進另一個字族的 CJK 環境 |
| log 有 `Missing character: There is no ^^B in font arplmingu4e!`，PDF 中那個字不見 | 字型有這個平面，但沒有這個字。換字型或用別的字族補 |
| `!pdfTeX error: … (file arplmingu4e.pfb): cannot open Type 1 font file` | `.pfb` 沒裝到 `fonts/type1` 下 |
| 轉換時 `a variable font (fvar table)` | 可變字型；用字型廠商提供的靜態字重，或先用其他工具取出 instance |
| `CFF (PostScript) outlines` | `.otf` 的輪廓是 CFF，不是本工具的範圍 |
| `family name '…': use lower-case ASCII letters and digits` | 自動推得的名字或 `--family` 含其他字元；用 `--family` 指定 |
| `license files … not found`（preset） | 用 `--license-dir` 指定 v0.42 解開的資料夾 |
| `SHA-256 … is not cwTeX Q v0.42's`（preset） | TTF 不是 v0.42 原檔；換回原檔，或加 `--any-version` |
| 粗體看起來不像粗體 | `bx` 是 CJK 套件的假粗體（`\CJKbold`），不是另一套字重；要真粗體請另轉粗體字型為另一個字族 |

## 限制

- 只轉 BMP，超出 U+FFFF 的字元（如 CJK 擴充 B）不轉。
- 沒有 hints、字距調整、連字或 OpenType 排版功能；TFM 的參數是 CJK 預設（字間空白 1/3 em），用於 CJKutf8，不適合當西文主字型。
- 只用於 pdfLaTeX／CJKutf8。XeLaTeX、LuaLaTeX 可以直接用 TTF。

## 相關

- [`texmf-local/`](texmf-local/)：把 cwTeX Q 五套字型（`cwming` `cwkai` `cwhei` `cwyuan` `cwfs`）建成 texmf 樹，並用 sudo 腳本裝進 MacTeX 的 `texmf-local`。

這支腳本是 TeXNova 字型轉換的參考實作：App 內現有的 cwTeX Q 轉換器（Swift）與 cwTeX Q preset 逐位元組相同，規劃中的 Rust 工具 novatex-fonttool 也將以它為準移植。

---

## English

`ttf2type1.py` converts a TrueType font (a `.ttf`, or one face of a `.ttc` collection) into Type 1 subfonts that pdfLaTeX's CJKutf8 package can use directly: one subfont per Unicode plane it covers (U+hh00–hhFF), each with a TFM, plus a pdfTeX map file and CJKutf8 `.fd` family definitions. It uses only the Python standard library and does not go online. No FontForge, ttf2tfm, fontTools or t1utils.

cwTeX Q is one example: `--preset cwtexq` converts its five families by the v0.42 file names and SHA-256s; TeXNova's `cwtex-q-*` Library packages are made this way ([cwTeX Q preset](#cwtex-q-preset)).

Licence: GPL-2.0-or-later ([COPYING](COPYING)). The converted fonts stay under the original font's licence; see [Licences and fsType](#licences-and-fstype).

### Output

For the family `arplming`: `arplmingu<hh>.pfb` (one Type 1 program per plane, glyphs named `uniXXXX` in a builtin encoding, so no `.enc` is needed and pdfTeX's ToUnicode makes the PDF searchable), `arplmingu<hh>.tfm` (10pt design size, 1em = design size), `arplmingu<hh>.afm`, `arplming.map`, `c70arplming.fd` (`m/n`, and `bx/n` as CJK's fake bold; it loads `arplming.map` itself with `\pdfmapfile` when pdfTeX writes PDF), one `c70<alias>.fd` per `--alias`, `cwtexq-manifest.json` (sizes, SHA-256s, source hash, planes) and the `--license` files. Only the BMP (U+0020–FFFF, control characters excluded) is converted. Quadratic curves become cubic ones exactly (degree elevation); coordinates are scaled to 1000 units per em and rounded, which is the only change (`--measure` reports it); no hints.

### Requirements

Python 3.9 or later (macOS's `/usr/bin/python3` will do). To use the output: TeX Live or MacTeX pdfLaTeX with the `cjk` package (CJKutf8).

### Converting any TrueType font

The example uses Arphic's PL Mingti `bsmi00lp.ttf` from TeX Live (Arphic Public License, embeddable):

```sh
FONT=$(kpsewhich bsmi00lp.ttf)
LICENSE=$(kpsewhich -var-value TEXMFDIST)/doc/fonts/arphic-ttf/ARPHICPL.txt
python3 -I ttf2type1/ttf2type1.py out-arplming --font "$FONT" --family arplming --license "$LICENSE"
```

It prints `arplming: 13967 glyphs in 101 planes, … s`, after a warning: this font's OS/2 fsType is Preview & Print embedding.

| Option | Meaning |
|---|---|
| `OUTDIR` | output directory (first argument; created if missing; an existing manifest is merged) |
| `--font FILE` | a `.ttf`, `.ttc`, or `.otf` with TrueType (glyf) outlines. CFF-outline OpenType is not converted |
| `--face N` | the face in a `.ttc`, from 0 (default 0). Out of range, or not 0 for a single font: an error |
| `--family NAME` | the CJK family (`\begin{CJK}{UTF8}{NAME}`), subfont prefix `NAMEu<hh>` and `NAME.map`; lower-case ASCII letters and digits. Default: the PostScript name (name ID 6), else the family name (ID 1), lower-cased, letters and digits only |
| `--weight W` | the Type 1 `/Weight` (default: the subfamily name, ID 2) |
| `--alias NAME` | another CJK family name for the same subfonts: one more `c70NAME.fd`. Repeatable |
| `--license FILE` | a licence file copied beside the output. Repeatable; without one you get a warning |
| `--planes HH,HH,…` | only these planes (hex, e.g. `4e,ff`); each still complete, byte-identical to a full build's |
| `--measure` | sample each curve's rounding error into the manifest and print max and RMS (1/1000 em) |

A collection: `python3 -I ttf2type1/ttf2type1.py out-ttc --font "/path/to/Font.ttc" --face 1 --planes 4e`.

Refused, with the reason and exit status 1: variable fonts (`fvar`; convert a static instance), fonts without a usable Unicode cmap (format 4 or 12 in (3,10), (0,4), (3,1) or (0,3)), OS/2 fsType Restricted License embedding, CFF-outline OpenType, non-TrueType files, and files missing required tables.

### Installing into a TeX tree

Copy into your personal `TEXMFHOME` (`~/Library/texmf` with MacTeX); no `mktexlsr` is needed there:

```sh
TEXMFHOME=$(kpsewhich -var-value TEXMFHOME)
mkdir -p "$TEXMFHOME/fonts/type1/ttf2type1/arplming" "$TEXMFHOME/fonts/tfm/ttf2type1/arplming" \
    "$TEXMFHOME/fonts/map/pdftex/ttf2type1" "$TEXMFHOME/tex/latex/ttf2type1" "$TEXMFHOME/doc/fonts/arplming"
cp out-arplming/*.pfb "$TEXMFHOME/fonts/type1/ttf2type1/arplming/"
cp out-arplming/*.tfm "$TEXMFHOME/fonts/tfm/ttf2type1/arplming/"
cp out-arplming/arplming.map "$TEXMFHOME/fonts/map/pdftex/ttf2type1/"
cp out-arplming/c70*.fd "$TEXMFHOME/tex/latex/ttf2type1/"
cp out-arplming/ARPHICPL.txt out-arplming/cwtexq-manifest.json "$TEXMFHOME/doc/fonts/arplming/"
kpsewhich c70arplming.fd arplming.map arplmingu4e.tfm arplmingu4e.pfb
```

The map file needs nothing more for pdfLaTeX writing PDF: the `.fd` adds it. For dvips/DVI, or to have every document know the fonts, register it with `updmap-user --enable Map=arplming.map` (this switches you to per-user maps, as its warning says; rerun it after TeX Live updates). System-wide: use `TEXMFLOCAL`, then `mktexlsr` and `updmap-sys --enable Map=arplming.map`.

### CJKutf8 example

```latex
\documentclass{article}
\usepackage{CJKutf8}
\begin{document}
\begin{CJK}{UTF8}{arplming}
繁體中文測試：文鼎明體轉成 Type 1。
\end{CJK}
\end{document}
```

`pdflatex test.tex`, then `pdffonts test.pdf` lists `XXXXXX+arplmingu4e` and the others as `Type 1`, `emb yes`, `sub yes`, `uni yes`.

### cwTeX Q preset

Download and unpack [cwtex-q-fonts-TTFs v0.42](https://github.com/l10n-tw/cwtex-q-fonts-TTFs/releases/tag/v0.42) (ten TTFs in `ttf/`; `copying.txt`, `license.txt`, `OFL.txt`, `README.md` one level up):

```sh
TTF=~/Downloads/cwtex-q-fonts-TTFs-0.42/ttf
python3 -I ttf2type1/ttf2type1.py out-cwtex --preset cwtexq --ttf-dir "$TTF"
python3 -I ttf2type1/ttf2type1.py out-cwtex-zh --preset cwtexq --ttf-dir "$TTF" --zh
```

The first converts the five GPL families (`cwming`, `cwkai`, `cwhei`, `cwyuan`, `cwfangsong`, aliases `tnming` …); `--zh` the five OFL ZH families (`cwmingzh` …, aliases `shenming`, `shenhei`, `shenfs`). Family keys at the end (`ming kai hei yuan fangsong`) limit the run. Without `--font` the preset is the default. `--license-dir DIR` (or `CWTEXQ_LICENSE_DIR`) names the unpacked release when the licence files are elsewhere; missing `copying.txt`/`license.txt` (or `OFL.txt` for `--zh`) stops the run. Without `--ttf-dir` it looks in `$CWTEXQ_TTF_DIR`, `~/Library/Application Support/TeXNova/CJK Fonts`, `~/Library/Fonts`, `/Library/Fonts` and `~/Downloads/cwtex-q-fonts-TTFs-0.42*/ttf`.

**SHA-256 check:** each TTF must be the v0.42 original. Otherwise the tool prints `…: SHA-256 … is not cwTeX Q v0.42's (--any-version converts it anyway)` and exits 1 without converting it; `--any-version` converts other versions. The general mode (`--font`) checks no hashes.

**TeXNova Library packages:**

```sh
CWTEXQ_TOOL=ttf2type1/ttf2type1.py CWTEXQ_NOTES=ttf2type1/cwtexq-fonts.md \
    sh ttf2type1/build-cwtexq-package.sh ~/Downloads/cwtex-q-fonts-TTFs-0.42/ttf out-packages
```

writes `cwtex-q-base` and five `cwtex-q-<family>` texmf trees with `manifest.json`, NOTICE and licences (and the GPL families' source TTF, GPL-2 §3(a)); a minute or two for all ten. `cwtexq-fonts.md` (Traditional Chinese) documents the cwTeX Q conversion in detail.

### Licences and fsType

The tool is GPL-2.0-or-later. Converted fonts are derivatives of the original and are distributed under **its** licence: ship its licence file (`--license`) with them, and check conditions such as Reserved Font Names. OS/2 fsType: Restricted License (`0x0002`) is refused; Preview & Print (`0x0004`), Editable (`0x0008`), No subsetting (`0x0100`) and Bitmap only (`0x0200`) convert with a warning (this tool and pdfTeX embed subsets); Installable (`0x0000`) is silent. fsType is a flag in the font; the font's licence decides.

### Troubleshooting

- `fontmap entry for '…u00' already exists, duplicates ignored`: a family and its alias in one document both load the map, or it was registered with `updmap-user`. Harmless.
- ``Font shape `C70/arplming/m/n' undefined``, then `Font cyberb65 at 600 not found`: `c70arplming.fd` is not found and CJK's default family is missing too; check with `kpsewhich` and the family name.
- `Font C70/arplming/m/n/10/4e=arplmingu4e … not loadable: Metric (TFM) file not found`, and the run stops: the TFMs are not under `fonts/tfm`, or the document uses a plane the font lacks entirely (e.g. Hangul, `/d5`) or a character beyond the BMP (U+20000 asks for `arplmingu0200`). Use a font that has them, or another family for them.
- `Missing character: There is no ^^B in font arplmingu4e!` and the character is missing from the PDF: the font has that plane but not that character.
- `cannot open Type 1 font file`: the `.pfb` files are not under `fonts/type1`.
- `a variable font (fvar table)` / `CFF (PostScript) outlines`: not convertible; use a static TrueType instance.
- `family name '…': use lower-case ASCII letters and digits`: pass `--family`.
- Preset: `license files … not found` → `--license-dir`; `SHA-256 … is not cwTeX Q v0.42's` → use the original or `--any-version`.
- Bold looks fake: `bx` is CJK's `\CJKbold`; convert a real bold face as another family.

### Limits

BMP only; no hints, kerning, ligatures or OpenType layout; TFM parameters are CJK defaults (interword space 1/3 em), for CJKutf8, not for a Latin main font. pdfLaTeX/CJKutf8 only: XeLaTeX and LuaLaTeX use TTFs directly.

### Related

- [`texmf-local/`](texmf-local/): build the five cwTeX Q families (`cwming` `cwkai` `cwhei` `cwyuan` `cwfs`) as a texmf tree and install it into MacTeX's `texmf-local` with a sudo script.

This script is the reference implementation of TeXNova's font conversion: the app's current cwTeX Q converter (Swift) matches the cwTeX Q preset byte for byte, and the planned Rust tool, novatex-fonttool, is to be ported from it.
