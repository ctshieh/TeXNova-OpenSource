#!/usr/bin/env python3
"""Runs each job here with `pdftex -ini` (TeX Live 2026) and writes
<job>.expected: every object that is a page's content stream, a resources
dictionary, a font dictionary, a font descriptor, an encoding or a widths
array, in object-number order (font programs and ToUnicode streams are
left out), or the job's error lines when pdfTeX produced no PDF.
NTPF-1.2.md cites these files. Usage: make.py [TEXLIVE_BIN]"""
import os, re, subprocess, sys, tempfile, shutil, glob
here = os.path.dirname(os.path.abspath(__file__))
bin_dir = sys.argv[1] if len(sys.argv) > 1 else ""
for job in sorted(glob.glob(os.path.join(here, "*.tex"))):
    name = os.path.basename(job)[:-4]
    with tempfile.TemporaryDirectory() as d:
        shutil.copy(job, d)
        subprocess.run([os.path.join(bin_dir, "pdftex"), "-ini", "-interaction=nonstopmode", name + ".tex"],
                       cwd=d, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        out = []
        pdf = os.path.join(d, name + ".pdf")
        if not os.path.exists(pdf):
            log = open(os.path.join(d, name + ".log"), errors="replace").read().split("\n")
            out = [line for line in log if line.startswith("!")]
        else:
            data = open(pdf, "rb").read().decode("latin-1")
            objects = sorted((int(m.group(1)), m.group(2).strip()) for m in re.finditer(r"(\d+) 0 obj\n(.*?)\nendobj", data, re.S))
            for number, body in objects:
                keep = ("BT\n" in body or "/Font <<" in body or "/Type /Font\n" in body or "/Type /FontDescriptor" in body
                        or "/Type /Encoding" in body or re.fullmatch(r"\[[\d. ]*\]", body))
                if keep:
                    out.append("%d 0 obj\n%s" % (number, body))
        open(os.path.join(here, name + ".expected"), "w").write("\n".join(out) + "\n")
        print(name, "ok" if os.path.exists(pdf) else "no PDF")
