from pathlib import Path
from fontTools.fontBuilder import FontBuilder
from fontTools.pens.ttGlyphPen import TTGlyphPen

# CC0-1.0. These minimal geometric fixtures are generated from scratch for the DeckCraft text
# shaping regression. They contain only square outlines and the code points listed below.
out = Path(__file__).resolve().parent

def glyph():
    pen = TTGlyphPen(None)
    pen.moveTo((80, 0))
    pen.lineTo((80, 700))
    pen.lineTo((620, 700))
    pen.lineTo((620, 0))
    pen.closePath()
    return pen.glyph()

def build(filename, family, style, weight, chars):
    names = [".notdef", *[f"uni{ord(c):04X}" for c in chars]]
    fb = FontBuilder(1000, isTTF=True)
    fb.setupGlyphOrder(names)
    cmap = {ord(c): f"uni{ord(c):04X}" for c in chars}
    fb.setupCharacterMap(cmap)
    fb.setupGlyf({name: TTGlyphPen(None).glyph() if name == ".notdef" else glyph() for name in names})
    fb.setupHorizontalMetrics({name: (700, 80) for name in names})
    fb.setupHorizontalHeader(ascent=800, descent=-200)
    fb.setupNameTable({"familyName": family, "styleName": style, "uniqueFontIdentifier": f"{family} {style}", "fullName": f"{family} {style}", "psName": f"{family.replace(' ', '')}-{style.replace(' ', '')}"})
    fb.setupOS2(usWeightClass=weight, sTypoAscender=800, sTypoDescender=-200, usWinAscent=800, usWinDescent=200)
    fb.setupPost()
    fb.font["head"].created = 0
    fb.font["head"].modified = 0
    fb.save(out / filename)

build("approximation-primary-bold.ttf", "Approximation Primary", "Bold", 700, "0123456789.,/ ")
build("approximation-fallback-regular.ttf", "Approximation Fallback", "Regular", 400, "≈0123456789.,/ ")
