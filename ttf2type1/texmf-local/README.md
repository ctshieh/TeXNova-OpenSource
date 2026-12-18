# cwTeX Q → MacTeX / TeX Live 的 CJKutf8 字型

讓一般 MacTeX（TeX Live）的 pdfLaTeX 用 CJKutf8 排 cwTeX Q 五套字型。裝在 `texmf-local`，MacTeX 年度更新後仍然保留。這裡只有腳本，**不含字型**：字型由你自己從 cwTeX Q TTF v0.42 轉換。

| 字族 | 字型 | TTF |
|---|---|---|
| `cwming` | 明體 | cwTeXQMing-Medium.ttf |
| `cwkai` | 楷書 | cwTeXQKai-Medium.ttf |
| `cwhei` | 黑體 | cwTeXQHei-Bold.ttf |
| `cwyuan` | 圓體 | cwTeXQYuan-Medium.ttf |
| `cwfs`（同 `cwfangsong`） | 仿宋 | cwTeXQFangsong-Medium.ttf |

## 步驟

```sh
sh build-cwtex-texmf.sh ~/Downloads/cwtex-q-fonts-TTFs-0.42/ttf   # 產生 ./texmf（約 90 MB）
sudo sh install-cwtex.sh                                           # 複製到 texmf-local，mktexlsr，updmap-sys
```

`install-cwtex.sh` 把 `Map cwtexq-cjk.map` 寫進 `texmf-local/web2c/updmap.cfg`（不是當年度的 `texmf-config`），所以換新年度的 MacTeX 不必重裝。移除：`sudo sh uninstall-cwtex.sh`。

名稱用 `cwtexq-cjk`，避開舊版 cwTeX 系統已用的 `cwtex.map` 與 `cwtex` 資料夾。

## 使用

```latex
% !TEX TS-program = pdflatex
\documentclass{article}
\usepackage{CJKutf8}
\begin{document}
\begin{CJK}{UTF8}{cwkai}楷書：中文測試，\emph{強調}，\textbf{粗體}。\end{CJK}
\end{document}
```

TeXShop 的 pdflatex 是引擎選單裡的「LaTeX」；若預設引擎是 XeLaTeX，請改選 LaTeX 或在第一行加 `% !TEX TS-program = pdflatex`。斜體、小型大寫等字形以正體代替，不會掉到 CJK 預設的 `song`（Cyberbit）。

## English

Scripts that make the five cwTeX Q families (`cwming`, `cwkai`, `cwhei`, `cwyuan`, `cwfs` = `cwfangsong`) usable from CJKutf8 with pdfLaTeX in MacTeX / TeX Live, installed in `texmf-local` so they survive yearly upgrades. No fonts are included: `build-cwtex-texmf.sh TTF_DIR` converts your own copy of cwTeX Q TTF v0.42 with `../ttf2type1.py` into `./texmf`; `sudo sh install-cwtex.sh` copies it into `/usr/local/texlive/texmf-local`, runs `mktexlsr`, records `Map cwtexq-cjk.map` in `texmf-local/web2c/updmap.cfg` and runs `updmap-sys`; `sudo sh uninstall-cwtex.sh` undoes it. Italic, slanted and small-caps shapes fall back to upright instead of CJK's default `song` (Cyberbit). The `cwtexq-cjk` names keep clear of the original cwTeX system's `cwtex.map`.
