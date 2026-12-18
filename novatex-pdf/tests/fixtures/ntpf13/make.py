#!/usr/bin/env python3
"""Runs each job here with `pdftex -ini` (TeX Live 2026) and writes
<job>.expected: the numbers the job writes to the terminal, then every
object in object-number order, a stream's data left out unless it is a
content stream (BT … ET) or a form's. Dates are pinned. A job with a
`.content` file (expand-ship: a pdfTeX snapshot) is left out. NTPF-1.3.md
cites these files. Usage: make.py [TEXLIVE_BIN]"""
import os, re, subprocess, sys, tempfile, shutil, glob
here = os.path.dirname(os.path.abspath(__file__))
bin_dir = sys.argv[1] if len(sys.argv) > 1 else ""
for job in sorted(glob.glob(os.path.join(here, "*.tex"))):
    name = os.path.basename(job)[:-4]
    if os.path.exists(os.path.join(here, name + ".content")):
        continue
    with tempfile.TemporaryDirectory() as d:
        shutil.copy(job, d)
        result = subprocess.run([os.path.join(bin_dir, "pdftex"), "-ini", "-interaction=nonstopmode", name + ".tex"],
                                cwd=d, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                                env=dict(os.environ, SOURCE_DATE_EPOCH="1797811200", FORCE_SOURCE_DATE="1"))
        terminal = result.stdout.decode("latin-1").split("\n")
        out = [line for line in terminal if re.match(r"^[a-z ]+: ?\d+$|^f[a-z]=", line)]
        data = open(os.path.join(d, name + ".pdf"), "rb").read().decode("latin-1")
        objects = sorted((int(m.group(1)), m.group(2).strip()) for m in re.finditer(r"(\d+) 0 obj\n(.*?)\nendobj", data, re.S))
        for number, body in objects:
            if "stream" in body and "BT\n" not in body and "/Subtype /Form" not in body:
                body = body.split("stream")[0] + "stream … endstream"
            out.append("%d 0 obj\n%s" % (number, body))
        open(os.path.join(here, name + ".expected"), "w").write("\n".join(out) + "\n")
        print(name, "ok")
