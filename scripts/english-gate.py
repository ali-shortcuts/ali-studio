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
  reported as file:line. UTF-16 text (BOM or BOM-less) is decoded as
  UTF-16 first, so it cannot hide Arabic script from the check. They
  also fail on shipped-language leftovers:
  references to *-FA.md documents, an NSIS Farsi language, or a fa/en /
  lang=fa product-language setting.

Explicit paths (files, directories, .tar.gz/.tgz/.tar/.zip archives):
  every entry name is checked (Arabic script, *-FA.* names), text members
  are checked line by line as above, and binary members/files (the unified
  binary, unified.exe, the NSIS setup) are checked by extracting
  Arabic-script word clusters from UTF-8 and UTF-16LE strings. A binary
  finding is a cluster of Arabic words within 512 bytes totalling at
  least two words or seven letters, a single delimited word of at
  least four letters, or a short (2-3 letter) letter-only word delimited
  on both sides like a real string (UTF-8 and UTF-16LE); this keeps
  isolated random byte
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
  For ELF binaries with a parseable section table the scan is limited
  to string-bearing sections (.rodata/.data/...): compiled-in text
  lives there, and scanning tens of MB of .text/eh_frame is what made
  the gate time out. PE binaries are scanned whole except an identified NSIS
  compressed overlay (NullsoftInst signature after the last section;
  chance bytes there are not strings -- see _non_text_ranges).
  Findings printed
  per file are capped (the count stays exact), archive members are
  size/count capped fail-closed, and UTF-16 string expansion is
  bounded, so a pathological artifact cannot hang the gate.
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
    "LICENSE-MIT",
    "LICENSE-APACHE",
    "THIRD-PARTY-NOTICES.md",
    "installer/README.md",
    "installer/install.sh",
    "installer/uninstall.sh",
    "installer/package-linux.sh",
    "installer/live-test.sh",
    "installer/windows/unified.nsi",
    "installer/windows/package-windows.ps1",
    "scripts/english-gate.py",
    "scripts/english-gate.sh",
    "companion/popup.html",
    "companion/popup.js",
    "companion/background.js",
    "companion/background.test.mjs",
    "companion/manifest.json",
    # Web-chat assets ship in both packages (tarball + NSIS setup).
    "webchat/index.html",
    "webchat/style.css",
    "webchat/logic.js",
    "webchat/app.js",
    "webchat/README.md",
]
# (directory, extensions) walked recursively: a new shipped script or
# workflow (.yml or .yaml) is covered without editing this list.
SOURCE_GLOBS = [("packaging", (".sh",)), ("release", (".sh", ".py")),
                (os.path.join(".github", "workflows"), (".yml", ".yaml"))]

# Binary word patterns (bytes). Core Arabic block U+0600-06FF is two-byte
# UTF-8 D8-DB 80-BF; the extended/presentation ranges are three-byte.
UTF8_WORD = re.compile(rb"(?:[\xd8-\xdb][\x80-\xbf]){2,}")
UTF8_WORD_EXT = re.compile(rb"(?:\xe0\xa2[\xa0-\xbf]|\xef[\xad-\xb7][\x80-\xbf]){2,}")
# UTF-16LE core Arabic block U+0600-06FF (Persian/Arabic letters). The
# presentation-form ranges (U+FB50-FEFF) are deliberately not matched in
# binaries: Unicode shaping tables are full of them and drown the gate in
# false positives; text surfaces still fail on any Arabic-script char.
UTF16_WORD = re.compile(rb"(?:[^\x00]\x06){2,}")
# A short (2-6 letter) Arabic word in a binary is only reported when it
# stands alone as a string: delimited on both sides by NUL / whitespace /
# quote / angle-bracket bytes. Undelimited short byte runs occur by chance
# in compressed/code data; a real shipped short word (e.g. a two-letter
# label) is string-delimited. Longer words keep the cluster rule below.
_DELIM = frozenset(b"\x00 \t\r\n\"'<>`=()[]{}|/\\:;,.!?#@$%^&*+~")
_MAX_MEMBER = 512 * 1024 * 1024   # fail closed, never OOM/hang on archives
_MAX_MEMBERS = 100000

findings = 0
per_file = {}


_MAX_REPORTS_PER_FILE = 50

def report(where, detail):
    global findings
    findings += 1
    key = where.split(":")[0]
    per_file[key] = per_file.get(key, 0) + 1
    # Cap printed findings per file: a pathological binary must not flood
    # CI logs / time out printing thousands of lines. The count is exact.
    if per_file[key] <= _MAX_REPORTS_PER_FILE:
        print("FAIL %s: %s" % (where, detail))
    elif per_file[key] == _MAX_REPORTS_PER_FILE + 1:
        print("FAIL %s: further findings suppressed (counted below)" % key)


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
            0x20 <= u <= 0x7E or 0x0600 <= u <= 0x06FF
            or 0x0750 <= u <= 0x077F or 0x08A0 <= u <= 0x08FF
            or 0xFB50 <= u <= 0xFEFF or u == 0x200C)

    # Bounded expansion: an unbounded walk per regex match is quadratic
    # on a large binary (long printable-looking code runs re-expanded for
    # every match) and made the gate time out on the real tarball.
    lo = start
    while lo >= 2 and start - lo < 8192 and printable(unit(lo - 2)):
        lo -= 2
    hi = end
    while hi + 1 < len(data) and hi - end < 8192 and printable(unit(hi)):
        hi += 2
    return data[lo:hi].decode("utf-16-le", errors="ignore"), lo, hi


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
            overlay_start = 0
            for i in range(nsects):
                off = table + 40 * i
                name = data[off:off + 8].split(b"\x00")[0].decode(
                    "ascii", "ignore")
                raw_size, raw_off = struct.unpack_from("<II", data, off + 16)
                if raw_size and raw_off + raw_size <= len(data):
                    overlay_start = max(overlay_start, raw_off + raw_size)
                    if name in _NON_TEXT_SECTIONS:
                        ranges.append((raw_off, raw_off + raw_size))
            # NSIS setup overlay (wave 21): bytes after the last PE
            # section carrying the NullsoftInst signature are the
            # LZMA-compressed install payload. String-scanning
            # compressed data cannot prove absence of Arabic script
            # (the module docstring already states this) and yields
            # chance-byte false positives -- a delimited 2-letter
            # sequence in dist-wave21's setup failed verify-strict
            # while the raw unified.exe and Linux tarball passed.
            # Exclude only this identified compressed overlay; PE
            # headers/sections and any non-NSIS overlay stay scanned,
            # and the enforceable check remains the gate over the
            # uncompressed inputs (unified.exe, installer README,
            # unified.nsi source).
            if 0 < overlay_start < len(data) and \
                    data[overlay_start + 8:overlay_start + 20] == \
                    b"NullsoftInst":
                ranges.append((overlay_start, len(data)))
            return ranges
    except (struct.error, IndexError, OverflowError):
        return []
    return []


_STRING_SECTIONS = (".rodata", ".data.rel.ro", ".data", ".dynstr",
                    ".comment", ".note", ".interp")

def _elf_string_ranges(data):
    """Ranges of string-bearing ELF sections, or None to scan whole.

    Compiled-in text lives in .rodata/.data; scanning the (tens of MB)
    .text/eh_frame/rela bulk is what made the gate time out and produced
    chance-byte false positives. Only used when the section table parses
    cleanly and a .rodata section exists; otherwise fail-closed whole
    scan. PE binaries keep the whole-file scan (minus NSIS overlay).
    """
    try:
        if data[:4] != b"\x7fELF" or len(data) < 64:
            return None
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
            return None
        if shoff + shentsize * shnum > len(data):
            return None
        def section(i):
            off = shoff + i * shentsize
            if is64:
                name, _t = struct.unpack_from(endian + "II", data, off)
                offset, size = struct.unpack_from(endian + "QQ", data, off + 0x18)
            else:
                name, _t = struct.unpack_from(endian + "II", data, off)
                offset, size = struct.unpack_from(endian + "II", data, off + 0x10)
            return name, offset, size
        _n, str_off, str_size = section(shstrndx)
        if str_off + str_size > len(data):
            return None
        strtab = data[str_off:str_off + str_size]
        ranges = []
        have_rodata = False
        for i in range(shnum):
            name_off, offset, size = section(i)
            if not size or offset + size > len(data):
                continue
            end = strtab.find(b"\x00", name_off)
            if end < 0:
                return None
            name = strtab[name_off:end].decode("ascii", "ignore")
            if name.startswith(_STRING_SECTIONS):
                ranges.append((offset, offset + size))
                have_rodata = have_rodata or name.startswith(".rodata")
        return sorted(ranges) if have_rodata and ranges else None
    except (struct.error, IndexError, OverflowError):
        return None


def scan_binary(label, data):
    string_ranges = _elf_string_ranges(data)
    if string_ranges is not None:
        for start, end in string_ranges:
            _scan_binary_segment(label, data[start:end], start)
        return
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
            letters = len(m.group()) // (2 if pat is UTF8_WORD else 3)
            if letters < 3:
                # Letters only: Arabic marks/signs/digits occur by chance
                # in compressed payloads (proven on the NSIS setup).
                if not all(0x0621 <= ord(c) <= 0x064A
                           or 0x066E <= ord(c) <= 0x06D3 for c in sample):
                    continue
                before = data[m.start() - 1] if m.start() > 0 else 0
                after = data[m.end()] if m.end() < len(data) else 0
                if before not in _DELIM or after not in _DELIM:
                    continue  # undelimited chance bytes, not a string
                report("%s:offset 0x%x" % (label, base + m.start()),
                       "short Arabic-script word in binary: %s" % sample)
                continue
            delimited = (
                (m.start() == 0 or data[m.start() - 1] in _DELIM)
                and (m.end() >= len(data) or data[m.end()] in _DELIM)
                and all(0x0621 <= ord(c) <= 0x064A
                        or 0x066E <= ord(c) <= 0x06D3 for c in sample))
            words.append((base + m.start(), letters, sample, delimited))
    words.sort()
    # Cluster words whose gaps are at most 512 bytes.
    cluster = []
    def flush(cluster):
        if not cluster:
            return
        letters = sum(w[1] for w in cluster)
        if len(cluster) >= 2 or letters >= 7 or (
                len(cluster) == 1 and letters >= 4 and cluster[0][3]):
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
    seen_until = -1
    for m in UTF16_WORD.finditer(data):
        if m.start() < seen_until:
            continue  # inside a string already expanded (timeout guard)
        s, lo, hi = _utf16_string_at(data, m.start(), m.end())
        seen_until = max(seen_until, hi)
        # Letters only: signs/marks/digits in U+0600-06FF occur by chance
        # in tables and code; Persian/Arabic letters are the signal.
        arabic = [c for c in s if 0x0621 <= ord(c) <= 0x064A
                  or 0x066E <= ord(c) <= 0x06D3]
        if len(arabic) < 2:
            continue
        if " " in s or re.search(r"[A-Za-z]", s):
            if len(arabic) < 3:
                continue  # mixed string: 2 chance letters are not text
        elif len(arabic) < 7:
            # Short pure-Arabic UTF-16 string: real shipped text only
            # when NUL/quote delimited on BOTH sides like other strings;
            # undelimited short runs are chance bytes in code/data.
            before = data[lo - 2:lo] if lo >= 2 else b"\x00\x00"
            after = data[hi:hi + 2]
            if before not in (b"\x00\x00", b'"\x00', b"'\x00") or \
                    after not in (b"\x00\x00", b'"\x00', b"'\x00", b""):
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


def decode_text(data):
    """Decode text honouring BOMs and UTF-16 (a UTF-16 .md/.json decoded
    as UTF-8-with-replacement garbles Arabic script into invisibility)."""
    if data.startswith(b"\xff\xfe"):
        return data.decode("utf-16", errors="replace")
    if data.startswith(b"\xfe\xff"):
        return data.decode("utf-16", errors="replace")
    if data.startswith(b"\xef\xbb\xbf"):
        return data.decode("utf-8-sig", errors="replace")
    # BOM-less UTF-16LE/BE heuristic: NULs on one side of ASCII text.
    sample = data[:4096]
    if len(sample) >= 4:
        even_nul = sum(1 for i in range(0, len(sample) - 1, 2)
                       if sample[i + 1] == 0 and 0x20 <= sample[i] <= 0x7E)
        odd_nul = sum(1 for i in range(0, len(sample) - 1, 2)
                      if sample[i] == 0 and 0x20 <= sample[i + 1] <= 0x7E)
        pairs = max(1, len(sample) // 2)
        if even_nul / pairs > 0.3:
            return data.decode("utf-16-le", errors="replace")
        if odd_nul / pairs > 0.3:
            return data.decode("utf-16-be", errors="replace")
    return data.decode("utf-8", errors="replace")


def scan_blob(label, name, data, forbidden=True):
    scan_name(label, name)
    if is_text(name, data) or data[:2] in (b"\xff\xfe", b"\xfe\xff"):
        scan_text(label, decode_text(data), forbidden=forbidden)
    else:
        scan_binary(label, data)


def scan_archive(path):
    label = os.path.relpath(path)
    if zipfile.is_zipfile(path):
        with zipfile.ZipFile(path) as zf:
            if len(zf.infolist()) > _MAX_MEMBERS:
                report(label, "archive has too many members; refusing to scan")
                return True
            for info in zf.infolist():
                if info.file_size > _MAX_MEMBER:
                    report("%s!%s" % (label, info.filename),
                           "archive member too large to scan safely")
                    continue
                if info.is_dir():
                    scan_name("%s!%s" % (label, info.filename), info.filename)
                    continue
                scan_blob("%s!%s" % (label, info.filename), info.filename,
                          zf.read(info))
        return True
    if tarfile.is_tarfile(path):
        with tarfile.open(path) as tf:
            members = tf.getmembers()
            if len(members) > _MAX_MEMBERS:
                report(label, "archive has too many members; refusing to scan")
                return True
            for member in members:
                if member.isfile() and member.size > _MAX_MEMBER:
                    report("%s!%s" % (label, member.name),
                           "archive member too large to scan safely")
                    continue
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
    for sub, exts in SOURCE_GLOBS:
        d = os.path.join(REPO, sub)
        if os.path.isdir(d):
            for dirpath, dirnames, filenames in os.walk(d):
                dirnames.sort()
                for f in sorted(filenames):
                    if f.endswith(exts):
                        surfaces.append(os.path.relpath(
                            os.path.join(dirpath, f), REPO))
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
