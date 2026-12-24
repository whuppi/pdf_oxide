#!/usr/bin/env python3
"""Builds the bundled ZapfDingbats face, src/compliance/fonts/PdfManipulatorDingbats-Regular.ttf.

    python3 tools/dingbats_face.py SYMBOLS2.ttf SYMBOLS.ttf ZapfDingbats.afm OUT.ttf
    brotli -q 11 OUT.ttf -o src/compliance/fonts/PdfManipulatorDingbats-Regular.ttf.br

SYMBOLS2 is NotoSansSymbols2-Regular.ttf of release NotoSansSymbols2-v2.008 and
SYMBOLS is NotoSansSymbols-Regular.ttf of release NotoSansSymbols-v2.003 (both
from github.com/notofonts/symbols, the `full` build, SIL OFL 1.1). A shape is
taken from SYMBOLS2, and from SYMBOLS where SYMBOLS2 has none. ZapfDingbats.afm
is Adobe's Core 14 metrics file, which gives each code its advance and the box
its glyph sits in: every shape is scaled evenly into that box and takes that
advance, so it lands where a file laid out for ZapfDingbats expects it. The face
is renamed; it claims no Noto name. Needs fontTools.
"""

import re
import sys

from fontTools.fontBuilder import FontBuilder
from fontTools.pens.boundsPen import BoundsPen
from fontTools.pens.recordingPen import DecomposingRecordingPen
from fontTools.pens.transformPen import TransformPen
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.ttLib import TTFont

FAMILY = "PdfManipulator Dingbats"
COPYRIGHT = "Copyright 2022 The Noto Project Authors (https://github.com/notofonts/symbols)"
LICENCE = "This Font Software is licensed under the SIL Open Font License, Version 1.1."


def unicode_of(code):
    """ISO 32000-2, Table D.6: the Unicode character of a ZapfDingbats code."""
    runs = [
        (0x20, 0x20, 0x20), (0x21, 0x24, 0x2701), (0x25, 0x25, 0x260E), (0x26, 0x29, 0x2706),
        (0x2A, 0x2A, 0x261B), (0x2B, 0x2B, 0x261E), (0x2C, 0x47, 0x270C), (0x48, 0x48, 0x2605),
        (0x49, 0x6B, 0x2729), (0x6C, 0x6C, 0x25CF), (0x6D, 0x6D, 0x274D), (0x6E, 0x6E, 0x25A0),
        (0x6F, 0x72, 0x274F), (0x73, 0x73, 0x25B2), (0x74, 0x74, 0x25BC), (0x75, 0x75, 0x25C6),
        (0x76, 0x76, 0x2756), (0x77, 0x77, 0x25D7), (0x78, 0x7E, 0x2758), (0x80, 0x8D, 0x2768),
        (0xA1, 0xA7, 0x2761), (0xA8, 0xA8, 0x2663), (0xA9, 0xA9, 0x2666), (0xAA, 0xAA, 0x2665),
        (0xAB, 0xAB, 0x2660), (0xAC, 0xB5, 0x2460), (0xB6, 0xD3, 0x2776), (0xD4, 0xD4, 0x2794),
        (0xD5, 0xD5, 0x2192), (0xD6, 0xD7, 0x2194), (0xD8, 0xEF, 0x2798), (0xF1, 0xFE, 0x27B1),
    ]
    for first, last, start in runs:
        if first <= code <= last:
            return start + code - first
    return None


def metrics(afm):
    """code -> (advance, box) from the AFM; the space has no box."""
    out = {}
    line_re = re.compile(r"C (\d+) ; WX (\d+) ; N \S+ ; B (-?\d+) (-?\d+) (-?\d+) (-?\d+) ;")
    with open(afm, encoding="ascii") as f:
        for line in f:
            m = line_re.match(line)
            if m:
                code, width, *box = (int(g) for g in m.groups())
                out[code] = (width, None if code == 0x20 else box)
    return out


def shape(font, char, box):
    """The glyph of `char` in `font`, scaled evenly and centred into `box`."""
    name = font.getBestCmap()[char]
    glyphs = font.getGlyphSet()
    record = DecomposingRecordingPen(glyphs)
    glyphs[name].draw(record)
    bounds = BoundsPen(glyphs)
    record.replay(bounds)
    x0, y0, x1, y1 = bounds.bounds
    left, bottom, right, top = box
    scale = min((right - left) / (x1 - x0), (top - bottom) / (y1 - y0))
    dx = (left + right - scale * (x0 + x1)) / 2
    dy = (bottom + top - scale * (y0 + y1)) / 2
    pen = TTGlyphPen(None)
    record.replay(TransformPen(pen, (scale, 0, 0, scale, dx, dy)))
    return pen.glyph()


def main(symbols2_path, symbols_path, afm_path, out_path):
    sources = [TTFont(symbols2_path), TTFont(symbols_path)]
    assert all(f["head"].unitsPerEm == 1000 for f in sources)
    table = metrics(afm_path)

    order, cmap, glyphs, widths = [".notdef"], {}, {".notdef": TTGlyphPen(None).glyph()}, {}
    widths[".notdef"] = (278, 0)
    missing = []
    for code in sorted(table):
        char = unicode_of(code)
        assert char is not None, f"code {code:#04x} has metrics and no character"
        width, box = table[code]
        name = f"uni{char:04X}"
        if box is None:
            glyph = TTGlyphPen(None).glyph()
        else:
            source = next((f for f in sources if char in f.getBestCmap()), None)
            if source is None:
                missing.append(code)
                continue
            glyph = shape(source, char, box)
        order.append(name)
        cmap[char] = name
        glyphs[name] = glyph
        widths[name] = (width, 0)

    fb = FontBuilder(1000, isTTF=True)
    fb.setupGlyphOrder(order)
    fb.setupCharacterMap(cmap)
    fb.setupGlyf(glyphs)
    glyf = fb.font["glyf"]
    for name in order:
        glyf[name].recalcBounds(glyf)
        widths[name] = (widths[name][0], getattr(glyf[name], "xMin", 0))
    fb.setupHorizontalMetrics(widths)
    fb.setupHorizontalHeader(ascent=820, descent=-143)
    fb.setupNameTable(
        {
            "familyName": FAMILY,
            "styleName": "Regular",
            "uniqueFontIdentifier": "PdfManipulatorDingbats-Regular",
            "fullName": FAMILY,
            "psName": "PdfManipulatorDingbats",
            "version": "Version 1.000",
            "copyright": COPYRIGHT,
            "licenseDescription": LICENCE,
            "licenseInfoURL": "https://scripts.sil.org/OFL",
        }
    )
    # fsType 0: the OFL lets the face be embedded without limit, and a PDF/A
    # conversion embeds it.
    fb.setupOS2(
        sTypoAscender=820,
        sTypoDescender=-143,
        usWinAscent=820,
        usWinDescent=143,
        achVendID="NONE",
        fsType=0,
    )
    fb.setupPost(keepGlyphNames=False)
    fb.font["head"].created = fb.font["head"].modified = 0
    fb.font.recalcTimestamp = False
    fb.save(out_path)
    print(f"{out_path}: {len(cmap)} codes; codes without a glyph: {[hex(c) for c in missing]}")


if __name__ == "__main__":
    if len(sys.argv) != 5:
        sys.exit(__doc__)
    main(*sys.argv[1:])
