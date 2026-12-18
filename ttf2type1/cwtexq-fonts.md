# cwTeX Q TTF → CJKutf8 Type 1 子字型

> 2026-12-18：工具已通用化，`--font FILE [--face N] [--family NAME]` 可轉任何 TrueType 字型（TTF／TTC），不檢查雜湊；本文件說明的 cwTeX Q 轉換是預設的 `--preset cwtexq`，輸出與先前逐位元組相同。通用用法見工具開頭的說明或 TeXNova-OpenSource 的 `ttf2type1/README.md`。

`tools/cwtexq-type1.py` 把 cwTeX Q v0.42 的五個 TTF 轉成 CJKutf8 用的 Unicode 平面 Type 1 子字型。NovaTeX Gen-2 與 pdflatex 讀同一組產物，排出的 PDF 相同。只用 Python 標準函式庫，執行時不連網，也不需要 FontForge、fontTools 或 t1utils。

```
python3 -I tools/cwtexq-type1.py OUTDIR [--ttf-dir DIR] [--license-dir DIR] [--zh] [--planes 4e,ff,...] [--measure] [ming kai hei yuan fangsong]
```

## 字族與檔名

字族名沿用 Gen-1 與 TeXNova 新文件的寫法（`\begin{CJK*}{UTF8}{cwming}`），舊稿不必修改就能編譯。別名依 Gen-1 的對照表：`research/novatex/src/article.rs` 的 `converted_cwtex_family`，以及 `macos/NovaCJKInput.swift` 的 `legacyFonts`。

| 鍵 | 來源 TTF | `\CJKfamily` | 也可寫成 | 子字型（每平面一個） |
|---|---|---|---|---|
| ming | cwTeXQMing-Medium.ttf 明 | `cwming` | `tnming` | `cwmingu<hh>` |
| kai | cwTeXQKai-Medium.ttf 楷 | `cwkai` | `tnkai` | `cwkaiu<hh>` |
| hei | cwTeXQHei-Bold.ttf 粗黑 | `cwhei` | `tnhei` | `cwheiu<hh>` |
| yuan | cwTeXQYuan-Medium.ttf 圓 | `cwyuan` | `tnyuan` | `cwyuanu<hh>` |
| fangsong | cwTeXQFangsong-Medium.ttf 仿宋 | `cwfangsong` | `tnfangsong` | `cwfangsongu<hh>` |

`--zh` 改讀 OFL 授權的 ZH 版（`cwTeXQMingZH-Medium.ttf` 等），字族為 `cwmingzh`、`cwkaizh`、`cwheizh`、`cwyuanzh`、`cwfangsongzh`。Windows 交接稿的 `shenming`、`shenhei`、`shenfs` 是 `cwmingzh`、`cwheizh`、`cwfangsongzh` 的別名，與 Gen-1 對到 ZH 檔的方式相同。別名就是另一個 `c70<別名>.fd`，指向同一組子字型與 map，不另外產生字型檔。

舊的 cwTeX（非 Q）Type 1 字族 `cwm`、`cwk`、`cwf`、`cwr`、`cwbb` 仍由 `tools/cwtex-cjkutf8.py` 的虛擬字型提供。兩者的名稱與檔案都不衝突，可以並存。

### ZH 版與一般版

- 一般版（GPLv2+，加字型嵌入例外）：13,971–26,521 字形，含拉丁字母、韓文（明、楷、黑）、全形標點，以及平面 00、20 的 “ ” ‘ ’ — … ·。
- ZH 版（OFL 1.1）：13,245–13,786 字形，是一般版的子集，只有漢字與平面 30、ff 的標點。沒有 “ ” ‘ ’ — …，也沒有 ·。CJKutf8 遇到這些字元時會去找 `<prefix>20` 或 `<prefix>00`，ZH 版沒有這兩個平面，pdflatex 會因為找不到 TFM 而停止。
- 字形：明、楷、圓兩版的輪廓與字寬完全相同。黑有 1,755 個字形輪廓不同，仿宋有 6,988 個，字寬只有仿宋 2 個不同。
- 建議 CJKutf8 預設對到一般版（`cwming` 等），因為字元較完整，Gen-1 的 `cw*`／`tn*` 也是對到一般版。只有 `shen*` 對到 ZH 版。

每個平面 `hh`（U+hh00–hhFF）有三個檔：

- `<prefix><hh>.pfb`：Type 1 程式。字形名 `uniXXXX`，第 `ll` 格是 U+hhll，用內建編碼（`dup ll /uniXXXX put`），所以不需要 `.enc`，pdfTeX／NovaTeX 依字形名產生 ToUnicode。
- `<prefix><hh>.tfm`：設計大小 10pt，1em 等於設計大小。字寬取 TTF 的 advance，高、深取輪廓外框。TFM 最多存 15 種高、15 種深，超出時依 PLtoTF 的方式合併成中點。
- `<prefix><hh>.afm`：與 TFM 同一組數字，執行時不需要。

每個字族另有 map 與 fd：

- `<family>.map`：每平面一行 `<prefix><hh> <prefix><hh> <<prefix><hh>.pfb`。
- `c70<family>.fd`（以及每個別名的 `c70<別名>.fd`）：`m/n` 與 `bx/n`（`CJKb`，即 `\CJKbold` 的假粗體，與 TeX Live 的 `c70bsmi.fd` 相同）。PDF 模式下以 `\pdfmapfile{+<family>.map}` 加入 map；pdfTeX 在 DVI 模式不接受 `\pdfmapfile`，所以用 `\pdfoutput>0` 判斷。

## 轉換方式

- TrueType 的二次曲線以升階轉成三次曲線（`c1 = p0 + 2/3(q − p0)`，`c2 = p2 + 2/3(q − p2)`），在數學上完全相同。唯一的誤差來自座標換算：從 1024 units/em 縮放到 1000 後取整數。`--measure` 會逐條曲線取 17 個點，計算距離。
- 輪廓方向反轉成 PostScript 慣用的逆時針。每個 contour 的最後一段都明確畫回起點再 `closepath`，所以不論直譯器怎麼解讀 `closepath` 後的目前點，下一個 `rmoveto` 都相同。
- 不加 hints：`BlueValues []`，四個慣用的 Subrs 沒有用到。
- eexec 與 charstring 加密的隨機位元組取 0，相同輸入產生逐位元組相同的輸出。
- `--planes` 只產生指定的平面，但每個平面仍然完整。部分建置的檔案與完整建置逐位元組相同，測試就靠這一點。

## 授權

本機與 GitHub `l10n-tw/cwtex-q-fonts-TTFs` v0.42 的 `ttf/` 有兩組字型：

- 非 ZH 五款：GPLv2 或更新版，加上字型嵌入例外（`copying.txt`、`license.txt`）。涵蓋拉丁字母、全形標點，以及平面 00、20 的“”‘’—…·。
- ZH 五款：SIL OFL 1.1（`OFL.txt`），保留字型名 "cwTeX Q MingZH Medium" 等。只有漢字與平面 30、ff 的標點，沒有平面 20 的彎引號、破折號、省略號，也沒有平面 00 的間隔號。

產生的檔名與 FontName（`cwmingu4e` 等）不含保留字型名。`/Notice` 註明來源檔名、版本與原著作權聲明。工具依序在 TTF 目錄、其上一層、`--license-dir`、`$CWTEXQ_LICENSE_DIR` 與 `~/Downloads/cwtex-q-fonts-TTFs-0.42*` 尋找授權檔，複製到輸出目錄：GPL 組必須有 `copying.txt` 與 `license.txt`，ZH 組必須有 `OFL.txt`，缺少就停止。App 發行時要附上這些檔案。GPL 組另須能提供對應原始碼，即原 TTF 與本工具。

每個 TTF 必須符合 v0.42 的 SHA-256，這些值寫在工具的 `SHA256` 表中，否則停止；要轉換其他版本時加上 `--any-version`。

## 數據（Apple Silicon Mac，/usr/bin/python3，2026-12-16）

| 字族 | 字形 | 平面 | 產生時間 | PFB | 曲線／直線段 | 最大誤差 | RMS |
|---|---|---|---|---|---|---|---|
| cwming 明 | 26,521 | 150 | 19.4 s | 26.8 MB | 3,893,298 | 0.707 | 0.318 |
| cwkai 楷 | 26,378 | 147 | 17.5 s | 24.6 MB | 3,434,300 | 0.707 | 0.313 |
| cwhei 黑 | 26,287 | 150 | 7.6 s | 12.7 MB | 1,864,516 | 0.707 | 0.344 |
| cwyuan 圓 | 14,031 | 99 | 8.0 s | 12.3 MB | 1,709,549 | 0.707 | 0.322 |
| cwfangsong 仿宋 | 13,971 | 98 | 9.7 s | 14.4 MB | 2,051,856 | 0.707 | 0.315 |

誤差的單位是 1/1000 em：0.707 等於 √0.5，即兩個座標都差半個單位；在 10pt 下是 0.007pt，在 144 DPI 下是 0.014 px。

- 五套完整建置：107,188 字形、644 個子字型，總時間 62.5 s，峰值記憶體 99 MB。加上 `--measure` 約慢 5 倍。測試只產生約 65 個平面，每個字族約 5 s。
- 檔案大小：PFB 90.8 MB（五個 TTF 共 53.9 MB；三次曲線每段多存控制點，且 charstring 經過加密，不易壓縮），TFM 0.7 MB，AFM 15.2 MB，map 與 fd 不到 25 kB。PDF 只嵌入用到的字形（子集化），所以文件大小與原 TTF 無關。
- ZH（OFL）五套：67,787 字形、436 個子字型，PFB 60.7 MB。
- 交叉檢查：fontTools（只在開發時用）讀回 PFB，與 TTF 比較 559 個字形，外框差距不超過 0.5 單位，輪廓方向確實反轉。t1lint 與 tftopl 都沒有回報錯誤。`--planes` 的部分建置與完整建置逐位元組相同。

## App 打包

NovaTeX 依名稱取得字型資源。TFM 以 `<name>.tfm`、`.fd` 以 `c70<family>.fd` 作為排版輸入檔（`InputFile`）提供。PDF 輸出時，文件字型要由呼叫端（App）對到 Type 1 程式。引擎雖然把 `.fd` 裡的 `\pdfmapfile{+cwqm.map}` 記在 `project.pdf()` 的設定中，但目前只在處理嵌入 PDF 的字型時查這張表。這些字族的 map 是恆等對應：字型 `cwmingu4e` 使用 `cwmingu4e.pfb`，採內建編碼，沒有 `.enc`，也沒有 VF。所以 App 只要寫：

```rust
Type1Font::from_font_file(&font, &pfb_bytes_of(format!("{name}.pfb")), None)
```

再把結果交給 `pdf::write_document`。不需要 `tests/texlive.rs` 裡給 `cw*` 虛擬字型用的 VF 解析程式。建議的 bundle 目錄：

```
Fonts/cwtexq/                          (Bundle Server 的一個套件，或 App Resources 內)
  cwtexq-manifest.json                 由工具產生，見下文
  LICENSES/OFL.txt copying.txt license.txt README.md
  tex/c70cwming.fd … c70cwfangsong.fd，以及別名 c70tnming.fd …（ZH：c70cwmingzh.fd、c70shenming.fd …）
  map/cwming.map …                     給 pdflatex 用，以及供 App 查表；這些字族可直接以 <name>.pfb 解析
  tfm/cwmingu00.tfm … cwfangsonguff.tfm
  type1/cwmingu00.pfb … cwfangsonguff.pfb
  afm/…                                選用：NovaTeX 與 pdfTeX 都不讀 AFM
```

`cwtexq-manifest.json`（工具每次執行都會合併更新）內容：

- `families.<family>`：`cjk_family`、`subfont_prefix`、`planes`（十六進位字串）、`glyphs`、來源 TTF 的檔名、SHA-256、版本與 units/em、`license`、各類檔案的總位元組數、產生秒數，以及使用 `--measure` 時的 `outline_error`。
- `files.<name>`：每個產物與授權檔的 `bytes` 與 `sha256`。Bundle Server 可以直接拿來做完整性檢查與按需下載。

App 可以依文件實際用到的平面按需提供 `tfm`/`pfb`：CJKutf8 每遇到一個新平面才載入一個子字型。

## 驗證

`tests/texlive.rs` 的 `latex_cjkutf8_cwtexq_{ming,kai,hei,yuan,fangsong}_matches_pdflatex` 每個字族各跑一次，字族名分別寫成 `cwming`（用 `CJK*` 環境）、`tnkai`、`cwhei`、`cwyuan`、`cwfangsong`。`latex_cjkutf8_cwtexq_zh_shenming_matches_pdflatex` 測試 ZH 版的 `shenming`，並略過含平面 00、20 字元的那一段。測試先以 `--planes` 產生文件用到的平面（約 65 個），再用同一份中英混排文件（含章節、註腳、數學、粗體、全形標點、彎引號、破折號、間隔號、省略號，共 2 頁）比較 pdflatex 兩次 PDF 模式執行與 NovaTeX 從 format 開始的第二次執行，比對以下各項：

- 頁數與頁框
- pdffonts（嵌入與 ToUnicode）
- `pdftotext -bbox` 的每個字框
- 144 DPI 像素
- NovaTeX PDF 的 `pdftotext` 是否包含原文字串（複製貼上）

TTF 目錄預設依序找 `$CWTEXQ_TTF_DIR`、`~/Library/Application Support/TeXNova/CJK Fonts`、`~/Library/Fonts`、`~/Library/Fonts/cwtexttf`、`/Library/Fonts`、`~/Downloads/cwtex-q-fonts-TTFs-0.42*/ttf`。`NOVATEX_PYTHON` 可以指定直譯器。
