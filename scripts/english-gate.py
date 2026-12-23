#!/usr/bin/env python3
"""English-only shipped-product gate for unified v0.1.

Owner rule (2026-12-22): the shipped product is fully English. Neither the
Linux tarball nor the Windows NSIS setup may contain Persian/Arabic script
-- not one letter. Internal, non-shipped documents (for example
BUILD-REPORT-FA.md, README-FA.md, docs/USER-GUIDE-FA.md and research notes)
are out of scope for this gate as long as they are never packaged; the
packaging scripts and this gate enforce that exclusion.

What is scanned
---------------
Default (no arguments, or --source): the shipped source surfaces only:
  README.md, docs/USER-GUIDE-EN.md, installer/README.md,
  installer/install.sh, installer/uninstall.sh, installer/package-linux.sh,
  installer/windows/unified.nsi, installer/windows/package-windows.ps1,
  packaging/*.sh, release/*.sh, .github/workflows/*.yml,
  companion/* (extension UI, English only),
  scripts/english-gate.py (Arabic-script check only; it necessarily names
  the forbidden patterns below, so it is exempt from that one check).
  Text surfaces fail on ANY Arabic-script character (Unicode ranges
  U+0600-06FF, U+0750-077F, U+08A0-08FF, U+FB50-FDFF, U+FE70-FEFF),
  reported as file:line. They also fail on shipped-language leftovers:
  references to *-FA.md documents, an NSIS Farsi language, or a fa/en /
  lang=fa product-language setting.

Explicit paths (files, directories, .tar.gz/.tgz/.tar/.zip archives):
  every entry name is checked (Arabic script, *-FA.* names), text members
  are checked line by line as above, and binary members/files (the unified
  binary, unified.exe, the NSIS setup) are checked by extracting
  Arabic-script word clusters from UTF-8 and UTF-16LE strings. A binary
  finding is a cluster of Arabic words within 512 bytes totalling at
  least two words or seven letters; this keeps isolated random byte
  sequences in compressed data (for example the solid-LZMA NSIS payload,
  whose contents cannot be string-scanned directly) from failing the
  gate, while real compiled-in text -- UI strings, keyword/province
  lists, embedded guides -- clusters and is reported with its offset.
  UTF-16LE runs that are merely sequential Unicode classification
  tables shipped by the Rust runtime are recognised and ignored.
  Known non-text binary sections are excluded from the string scan:
  ELF .gcc_except_table/.eh_frame/.eh_frame_hdr/.debug_*/.rela.*/.rel.*
  and PE .pdata/.xdata/.reloc/.debug. Their encoded offsets/lengths
  (LSDA/CFI/unwind data) can accidentally form a short Arabic-script
  UTF-16LE-looking byte sequence -- proven 2026-12-23 on a fresh debug
  build: the single finding at 0xcf6526 was LSDA bytes inside
  .gcc_except_table, not a string, and the release/dist artifacts
  passed. String-bearing sections (.rodata/.rdata/.text/...) are
  scanned exactly as before; an unparseable binary is scanned whole.
  Because the NSIS payload is compressed, the setup executable alone
  cannot prove the absence of Arabic script; the source gate over
  unified.nsi plus the gate over its uncompressed inputs (unified.exe
  and installer/README.md) is the enforceable check, and CI runs both.

Processing Arabic-script news content at runtime is data handling, not
shipped text: test fixtures containing such text must stay out of the
packages (the packagers stage an explicit file list, never fixtures),
and any such text compiled into the binary will fail this gate.

Exit status: 0 = clean, 1 = findings, 2 = usage or I/O error.
Usage:
  python3 scripts/english-gate.py [--source] [--dist [DIR]] [--all] [PATH ...]
  sh scripts/english-gate.sh [same arguments]
"""

import os
import re
import struct
import sys
import tarfile
import zipfile

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))

ARABIC = re.compile(
    "[\\u0600-\\u06ff\\u0750-\\u077f\\u08a0-\\u08ff"
    "\\ufb50-\\ufdff\\ufe70-\\ufeff]"
)
# Shipped-language leftovers that must not appear on shipped surfaces.
FORBIDDEN = [
    (re.compile(r"-FA\.(?:md|txt)\b"), "reference to a non-English (-FA) document"),
    (re.compile(r"LANG_FARSI|MUI_LANGUAGE\s+\"Farsi\""), "NSIS Farsi installer language"),
    (re.compile(r"fa/en|lang=fa|--lang=fa|\"lang\"\s*:\s*\"fa\"|lang\$\":\s*\$\\\"fa"),
     "fa product-language setting"),
]
FA_NAME = re.compile(r"-FA(?:\.[^.]+)?$", re.IGNORECASE)
TEXT_EXT = {
    ".md", ".txt", ".sh", ".ps1", ".nsi", ".yml", ".yaml", ".json",
    ".toml", ".ini", ".cfg", ".py", ".html", ".css", ".js",
}

SOURCE_SURFACES = [
    "README.md",
    "docs/USER-GUIDE-EN.md",
    "installer/README.md",
    "installer/install.sh",
    "installer/uninstall.sh",
    "installer/package-linux.sh",
    "installer/windows/unified.nsi",
    "installer/windows/package-windows.ps1",
    "scripts/english-gate.py",
    "companion/popup.html",
    "companion/popup.js",
    "companion/background.js",
    "companion/manifest.json",
]
SOURCE_GLOBS = [("packaging", ".sh"), ("release", ".sh"),
                (os.path.join(".github", "workflows"), ".yml")]

# Binary word patterns (bytes). Core Arabic block U+0600-06FF is two-byte
# UTF-8 D8-DB 80-BF; the extended/presentation ranges are three-byte.
UTF8_WORD = re.compile(rb"(?:[\xd8-\xdb][\x80-\xbf]){3,}")
UTF8_WORD_EXT = re.compile(rb"(?:\xe0\xa2[\xa0-\xbf]|\xef[\xad-\xb7][\x80-\xbf]){3,}")
UTF16_WORD = re.compile(rb"(?:[^\x00]\x06){3,}")

findings = 0
per_file = {}


def report(where, detail):
    global findings
    findings += 1
    per_file[where.split(":")[0]] = per_file.get(where.split(":")[0], 0) + 1
    print("FAIL %s: %s" % (where, detail))


def scan_text(label, text, forbidden=True):
    for lineno, line in enumerate(text.splitlines(), 1):
        m = ARABIC.search(line)
        if m:
            report("%s:%d" % (label, lineno),
                   "Arabic-script character U+%04X in shipped text: %s"
                   % (ord(m.group()), line.strip()[:100]))
        if forbidden:
            for pat, what in FORBIDDEN:
                if pat.search(line):
                    report("%s:%d" % (label, lineno),
                           "%s: %s" % (what, line.strip()[:100]))


def scan_name(label, name):
    if ARABIC.search(name):
        report(label, "Arabic-script character in shipped file name: %s" % name)
    base = os.path.basename(name.rstrip("/"))
    if FA_NAME.search(base):
        report(label, "non-English (-FA) file must not be shipped: %s" % name)


def _utf16_string_at(data, start, end):
    """Expand a UTF-16LE Arabic word to its containing printable string."""
    def unit(i):
        return data[i] | (data[i + 1] << 8) if i + 1 < len(data) else None

    def printable(u):
        return u is not None and (
            0x20 <= u <= 0x7E or 0x0600 <= u <= 0x06FF or u == 0x200C)

    lo = start
    while lo >= 2 and printable(unit(lo - 2)):
        lo -= 2
    hi = end
    while hi + 1 < len(data) and printable(unit(hi)):
        hi += 2
    return data[lo:hi].decode("utf-16-le", errors="ignore"), lo


# Non-text sections whose encoded integers can mimic UTF-16LE Arabic
# script (see module docstring). String sections are never listed here.
_NON_TEXT_SECTIONS = {
    ".gcc_except_table", ".eh_frame", ".eh_frame_hdr",
    ".pdata", ".xdata", ".reloc", ".debug",
}
_NON_TEXT_PREFIXES = (".debug_", ".rela.", ".rel.")


def _non_text_ranges(data):
    """File ranges of known non-text ELF/PE sections, or [].

    Any parse inconsistency returns [] so the binary is scanned whole
    (fail-closed: a parser bug must never hide shipped text).
    """
    try:
        ranges = []
        if data[:4] == b"\x7fELF" and len(data) >= 64:
            is64 = data[4] == 2
            endian = "<" if data[5] == 1 else ">"
            if is64:
                shoff = struct.unpack_from(endian + "Q", data, 0x28)[0]
                shentsize, shnum, shstrndx = struct.unpack_from(
                    endian + "HHH", data, 0x3A)
            else:
                shoff = struct.unpack_from(endian + "I", data, 0x20)[0]
                shentsize, shnum, shstrndx = struct.unpack_from(
                    endian + "HHH", data, 0x2E)
            if not shoff or not shnum or shstrndx >= shnum:
                return []
            if shoff + shentsize * shnum > len(data):
                return []

            def section(i):
                off = shoff + i * shentsize
                if is64:
                    name, _type = struct.unpack_from(endian + "II", data, off)
                    offset, size = struct.unpack_from(
                        endian + "QQ", data, off + 0x18)
                else:
                    name, _type = struct.unpack_from(endian + "II", data, off)
                    offset, size = struct.unpack_from(
                        endian + "II", data, off + 0x10)
                return name, offset, size

            _n, str_off, str_size = section(shstrndx)
            if str_off + str_size > len(data):
                return []
            strtab = data[str_off:str_off + str_size]
            for i in range(shnum):
                name_off, offset, size = section(i)
                if not size or offset + size > len(data):
                    continue
                end = strtab.find(b"\x00", name_off)
                if end < 0:
                    return []
                name = strtab[name_off:end].decode("ascii", "ignore")
                if name in _NON_TEXT_SECTIONS or \
                        name.startswith(_NON_TEXT_PREFIXES):
                    ranges.append((offset, offset + size))
            return ranges
        if data[:2] == b"MZ" and len(data) >= 0x40:
            pe_off = struct.unpack_from("<I", data, 0x3C)[0]
            if data[pe_off:pe_off + 4] != b"PE\x00\x00":
                return []
            nsects = struct.unpack_from("<H", data, pe_off + 6)[0]
            opt_size = struct.unpack_from("<H", data, pe_off + 20)[0]
            table = pe_off + 24 + opt_size
            if table + 40 * nsects > len(data):
                return []
            for i in range(nsects):
                off = table + 40 * i
                name = data[off:off + 8].split(b"\x00")[0].decode(
                    "ascii", "ignore")
                raw_size, raw_off = struct.unpack_from("<II", data, off + 16)
                if name in _NON_TEXT_SECTIONS and raw_size and \
                        raw_off + raw_size <= len(data):
                    ranges.append((raw_off, raw_off + raw_size))
            return ranges
    except (struct.error, IndexError, OverflowError):
        return []
    return []


def scan_binary(label, data):
    ranges = sorted(_non_text_ranges(data))
    if not ranges:
        _scan_binary_segment(label, data, 0)
        return
    pos = 0
    for start, end in ranges:
        if start > pos:
            _scan_binary_segment(label, data[pos:start], pos)
        pos = max(pos, end)
    if pos < len(data):
        _scan_binary_segment(label, data[pos:], pos)


def _scan_binary_segment(label, data, base):
    words = []  # (offset, letters, sample)
    for pat in (UTF8_WORD, UTF8_WORD_EXT):
        for m in pat.finditer(data):
            sample = m.group().decode("utf-8", errors="ignore")
            if pat is UTF8_WORD_EXT and len(sample) >= 12:
                # Sequential presentation-form runs are Unicode shaping
                # tables from text libraries, not shipped text.
                pres = sum(1 for c in sample if 0xFB50 <= ord(c) <= 0xFEFF)
                pairs = [(ord(a), ord(b)) for a, b in zip(sample, sample[1:])]
                rising = sum(1 for a, b in pairs if b >= a)
                if pres / len(sample) >= 0.85 or (pres / len(sample) >= 0.7 and pairs and rising / len(pairs) >= 0.7):
                    continue
            words.append((base + m.start(), len(m.group()) // (2 if pat is UTF8_WORD else 3),
                          sample))
    words.sort()
    # Cluster words whose gaps are at most 512 bytes.
    cluster = []
    def flush(cluster):
        if not cluster:
            return
        letters = sum(w[1] for w in cluster)
        if len(cluster) >= 2 or letters >= 7:
            sample = " ".join(w[2] for w in cluster[:4])
            report("%s:offset 0x%x" % (label, cluster[0][0]),
                   "Arabic-script string cluster in binary "
                   "(%d word(s), %d letters): %s"
                   % (len(cluster), letters, sample[:100]))
    for w in words:
        if cluster and w[0] - cluster[-1][0] > 512:
            flush(cluster)
            cluster = []
        cluster.append(w)
    flush(cluster)

    # UTF-16LE (NSIS Unicode strings, Windows resources). Sequential
    # Unicode classification tables are not text and are ignored.
    seen = set()
    for m in UTF16_WORD.finditer(data):
        s, lo = _utf16_string_at(data, m.start(), m.end())
        if lo in seen:
            continue
        seen.add(lo)
        arabic = [c for c in s if 0x0600 <= ord(c) <= 0x06FF]
        if len(arabic) < 3:
            continue
        if " " not in s and not re.search(r"[A-Za-z]", s):
            continue
        if len(s) >= 12:
            pairs = [(ord(a), ord(b)) for a, b in zip(s, s[1:])]
            rising = sum(1 for a, b in pairs if b >= a)
            if pairs and rising / len(pairs) >= 0.7:
                continue  # classification table, not a shipped string
        report("%s:offset 0x%x" % (label, base + lo),
               "Arabic-script UTF-16LE string in binary: %s" % s.strip()[:100])


def is_text(name, data):
    if os.path.splitext(name)[1].lower() in TEXT_EXT:
        return True
    if b"\x00" in data[:8192]:
        return False
    try:
        data.decode("utf-8")
        return True
    except UnicodeDecodeError:
        return False


def scan_blob(label, name, data, forbidden=True):
    scan_name(label, name)
    if is_text(name, data):
        scan_text(label, data.decode("utf-8", errors="replace"),
                  forbidden=forbidden)
    else:
        scan_binary(label, data)


def scan_archive(path):
    label = os.path.relpath(path)
    if zipfile.is_zipfile(path):
        with zipfile.ZipFile(path) as zf:
            for info in zf.infolist():
                if info.is_dir():
                    scan_name("%s!%s" % (label, info.filename), info.filename)
                    continue
                scan_blob("%s!%s" % (label, info.filename), info.filename,
                          zf.read(info))
        return True
    if tarfile.is_tarfile(path):
        with tarfile.open(path) as tf:
            for member in tf.getmembers():
                if not member.isfile():
                    scan_name("%s!%s" % (label, member.name), member.name)
                    continue
                scan_blob("%s!%s" % (label, member.name), member.name,
                          tf.extractfile(member).read())
        return True
    return False


def scan_path(path):
    if os.path.isdir(path):
        for dirpath, dirnames, filenames in os.walk(path):
            dirnames.sort()
            for fn in sorted(filenames):
                scan_path(os.path.join(dirpath, fn))
        return
    if not os.path.isfile(path):
        print("english-gate: no such file: %s" % path, file=sys.stderr)
        raise SystemExit(2)
    if scan_archive(path):
        return
    with open(path, "rb") as fh:
        scan_blob(os.path.relpath(path), path, fh.read())


def scan_source():
    surfaces = list(SOURCE_SURFACES)
    for sub, ext in SOURCE_GLOBS:
        d = os.path.join(REPO, sub)
        if os.path.isdir(d):
            surfaces += [os.path.join(sub, f) for f in sorted(os.listdir(d))
                         if f.endswith(ext)]
    for rel in surfaces:
        path = os.path.join(REPO, rel)
        if not os.path.isfile(path):
            report(rel, "shipped surface is missing")
            continue
        with open(path, "rb") as fh:
            # The gate itself names the forbidden patterns; Arabic-script
            # check still applies to it, the pattern check does not.
            scan_blob(rel, rel, fh.read(),
                      forbidden=(rel != "scripts/english-gate.py"))


def main(argv):
    args = list(argv[1:])
    if not args:
        scan_source()
    else:
        i = 0
        while i < len(args):
            arg = args[i]
            if arg == "--source":
                scan_source()
            elif arg == "--all":
                scan_source()
                scan_path(os.path.join(REPO, "dist"))
            elif arg == "--dist":
                dist = os.path.join(REPO, "dist")
                if i + 1 < len(args) and not args[i + 1].startswith("-"):
                    dist = args[i + 1]
                    i += 1
                scan_path(dist)
            elif arg in ("-h", "--help"):
                print(__doc__)
                return 0
            elif arg.startswith("-"):
                print("english-gate: unknown option: %s" % arg, file=sys.stderr)
                return 2
            else:
                scan_path(arg)
            i += 1
    if findings:
        print("english-gate: FAIL %d finding(s) in %d file(s); "
              "shipped product must be English only"
              % (findings, len(per_file)))
        for name in sorted(per_file):
            print("  %s: %d" % (name, per_file[name]))
        return 1
    print("english-gate: PASS 0 findings; shipped surfaces are English only")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
