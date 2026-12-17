"""Build the symbol-bullet test font: Wingdings Test (contributor-original, CC0-1.0).

Usage: python make_symbol_font.py wingdings-test.ttf  (needs fontTools)

A legacy symbol font whose family starts with "Wingdings", so the bullet code treats it as
one. Its only mapped character is U+F0EA (a triangle) - deliberately no U+2605 or U+2022,
the Unicode look-alikes the bullet path would otherwise draw from a fallback face. Not
Microsoft's font: a stand-in built here from scratch.
"""
import sys

from fontTools.fontBuilder import FontBuilder
from fontTools.pens.ttGlyphPen import TTGlyphPen


def triangle():
    pen = TTGlyphPen(None)
    pen.moveTo((100, 0))
    pen.lineTo((600, 0))
    pen.lineTo((350, 700))
    pen.closePath()
    return pen.glyph()


def build(path):
    fb = FontBuilder(1000, isTTF=True)
    fb.setupGlyphOrder([".notdef", "F0EA"])
    fb.setupCharacterMap({0xF0EA: "F0EA"})
    fb.setupGlyf({".notdef": TTGlyphPen(None).glyph(), "F0EA": triangle()})
    fb.setupHorizontalMetrics({".notdef": (500, 0), "F0EA": (700, 100)})
    fb.setupHorizontalHeader(ascent=800, descent=-200)
    fb.setupNameTable(
        {
            "familyName": "Wingdings Test",
            "styleName": "Regular",
            "uniqueFontIdentifier": "Wingdings Test Regular",
            "fullName": "Wingdings Test",
            "psName": "WingdingsTest-Regular",
        }
    )
    fb.setupOS2(sTypoAscender=800, sTypoDescender=-200, usWinAscent=800, usWinDescent=200)
    fb.setupPost()
    fb.save(path)


build(sys.argv[1])
