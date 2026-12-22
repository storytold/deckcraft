#!/usr/bin/env python3
"""Generate the original two-slide #2125 native smoke deck (no third-party assets).

Provenance: all XML, wording, shapes and colours authored here for this regression;
licensed under this repository's MIT OR Apache-2.0 licence. No application output,
embedded fonts, images or media. Input: this script only. Output is intentionally
not checked in. Usage: python3 make_hover_actions.py /tmp/hover-actions-2125.pptx
The public ECMA-376 DrawingML hlinkMouseOver and PresentationML action URIs are
used in the same form as this repository's existing PPTX corpus generators.
"""

import argparse
from xml.sax.saxutils import escape
from zipfile import ZIP_DEFLATED, ZipFile

P = "http://schemas.openxmlformats.org/presentationml/2006/main"
A = "http://schemas.openxmlformats.org/drawingml/2006/main"
R = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
NS = f'xmlns:p="{P}" xmlns:a="{A}" xmlns:r="{R}"'
XML = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'


def emu(n):
    return round(n * 12700)


def transform(x, y, w, h, rotation=0):
    return (f'<a:xfrm rot="{round(rotation * 60000)}"><a:off x="{emu(x)}" y="{emu(y)}"/>'
            f'<a:ext cx="{emu(w)}" cy="{emu(h)}"/></a:xfrm>')


def action(jump, click=False):
    tag = "hlinkClick" if click else "hlinkMouseOver"
    return f'<a:{tag} r:id="" action="ppaction://hlinkshowjump?jump={jump}"/>'


def run(text, hover=False, bold=False):
    over = '<a:hlinkMouseOver r:id="rIdHover"/>' if hover else ''
    return (f'<a:r><a:rPr sz="2400" b="{int(bold)}"><a:solidFill><a:srgbClr val="102030"/>'
            f'</a:solidFill>{over}</a:rPr><a:t>{escape(text)}</a:t></a:r>')


def shape(i, name, box, color, text='', over='', click='', runs=None, rotation=0):
    content = ''.join(runs) if runs is not None else run(text)
    return (f'<p:sp><p:nvSpPr><p:cNvPr id="{i}" name="{escape(name)}">{over}{click}</p:cNvPr>'
            f'<p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr>{transform(*box, rotation)}'
            f'<a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:solidFill><a:srgbClr val="{color}"/>'
            f'</a:solidFill><a:ln><a:noFill/></a:ln></p:spPr><p:txBody><a:bodyPr/><a:lstStyle/>'
            f'<a:p>{content}</a:p></p:txBody></p:sp>')


def group():
    child = shape(8, "Grouped hover target", (0, 0, 130, 45), "80C090", "Grouped entry", over=action("nextslide"))
    return (f'<p:grpSp><p:nvGrpSpPr><p:cNvPr id="7" name="Rotated scaled group"/><p:cNvGrpSpPr/>'
            f'<p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm rot="1200000"><a:off x="{emu(520)}" y="{emu(350)}"/>'
            f'<a:ext cx="{emu(260)}" cy="{emu(90)}"/><a:chOff x="0" y="0"/>'
            f'<a:chExt cx="{emu(130)}" cy="{emu(45)}"/></a:xfrm></p:grpSpPr>{child}</p:grpSp>')


ROOT_GROUP = ('<p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr>'
              '<p:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/>'
              '<a:chOff x="0" y="0"/><a:chExt cx="0" cy="0"/></a:xfrm></p:grpSpPr>')


def slide(shapes):
    return (XML + f'<p:sld {NS}><p:cSld><p:spTree>{ROOT_GROUP}{shapes}</p:spTree></p:cSld>'
            '<p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sld>')


def rels(items):
    return XML + '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">' + ''.join(
        f'<Relationship Id="{i}" Type="{R}/{kind}" Target="{target}"{extra}/>' for i, kind, target, extra in items
    ) + '</Relationships>'


def generate(path):
    first = (
        shape(2, "Slide 1 heading", (30, 20, 900, 55), "FFFFFF", "Mouse Over: enter blue, land on slide 2")
        + shape(3, "Entry pad", (100, 100, 300, 150), "70B0E0", "Enter: next slide", over=action("nextslide"))
        + shape(4, "Opaque rotated cover", (250, 150, 150, 100), "F0B070", "Cover", rotation=30)
        + shape(5, "Two same-action text spans", (500, 100, 270, 210), "FFFFFF", runs=[
            run("First hover span ", True), run("continues bold and wraps", True, True),
            run(" gap "), run("second hover span", True)])
        + shape(6, "Shape overrides text", (100, 330, 300, 80), "C0C0F0", over=action("nextslide"), runs=[run("Shape wins over text", True)])
        + group()
    )
    second = (
        shape(2, "Slide 2 heading", (30, 20, 900, 55), "FFFFFF", "Slide 2: remain still, then click blue once")
        + shape(3, "Landing pad", (100, 100, 300, 150), "70B0E0", "Hover or click: previous", over=action("previousslide"), click=action("previousslide", True))
    )
    parts = {
        '_rels/.rels': rels([('rId1', 'officeDocument', 'ppt/presentation.xml', '')]),
        'ppt/presentation.xml': XML + f'<p:presentation {NS}><p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rIdMaster"/>'
            '</p:sldMasterIdLst><p:sldIdLst><p:sldId id="256" r:id="rId1"/><p:sldId id="257" r:id="rId2"/></p:sldIdLst>'
            f'<p:sldSz cx="{emu(960)}" cy="{emu(540)}"/><p:notesSz cx="6858000" cy="9144000"/></p:presentation>',
        'ppt/_rels/presentation.xml.rels': rels([('rIdMaster', 'slideMaster', 'slideMasters/slideMaster1.xml', ''),
            ('rId1', 'slide', 'slides/slide1.xml', ''), ('rId2', 'slide', 'slides/slide2.xml', '')]),
        'ppt/slideMasters/slideMaster1.xml': XML + f'<p:sldMaster {NS}><p:cSld><p:spTree>{ROOT_GROUP}</p:spTree></p:cSld>'
            '<p:clrMap accent1="accent1" accent2="accent2" accent3="accent3" accent4="accent4" accent5="accent5" accent6="accent6" '
            'bg1="lt1" bg2="lt2" folHlink="folHlink" hlink="hlink" tx1="dk1" tx2="dk2"/>'
            '<p:sldLayoutIdLst><p:sldLayoutId id="2147483649" r:id="rIdLayout"/></p:sldLayoutIdLst></p:sldMaster>',
        'ppt/slideMasters/_rels/slideMaster1.xml.rels': rels([('rIdLayout', 'slideLayout', '../slideLayouts/slideLayout1.xml', '')]),
        'ppt/slideLayouts/slideLayout1.xml': XML + f'<p:sldLayout {NS} type="blank"><p:cSld><p:spTree>{ROOT_GROUP}</p:spTree></p:cSld>'
            '<p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sldLayout>',
        'ppt/slideLayouts/_rels/slideLayout1.xml.rels': rels([('rIdMaster', 'slideMaster', '../slideMasters/slideMaster1.xml', '')]),
        'ppt/slides/slide1.xml': slide(first),
        'ppt/slides/slide2.xml': slide(second),
    }
    for n in (1, 2):
        parts[f'ppt/slides/_rels/slide{n}.xml.rels'] = rels([
            ('rIdLayout', 'slideLayout', '../slideLayouts/slideLayout1.xml', ''),
            ('rIdHover', 'hyperlink', 'https://example.org/hover-regression', ' TargetMode="External"'),
        ])
    kinds = {'presentation': 'presentation.main', 'slideMaster': 'slideMaster', 'slideLayout': 'slideLayout', 'slide': 'slide'}
    overrides = ''.join(
        f'<Override PartName="/{name}" ContentType="application/vnd.openxmlformats-officedocument.presentationml.{kinds[kind]}+xml"/>'
        for name, kind in [('ppt/presentation.xml', 'presentation'), ('ppt/slideMasters/slideMaster1.xml', 'slideMaster'),
            ('ppt/slideLayouts/slideLayout1.xml', 'slideLayout'), ('ppt/slides/slide1.xml', 'slide'), ('ppt/slides/slide2.xml', 'slide')]
    )
    parts['[Content_Types].xml'] = XML + '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">' + (
        '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
        '<Default Extension="xml" ContentType="application/xml"/>' + overrides + '</Types>')
    with ZipFile(path, 'w', ZIP_DEFLATED) as package:
        for name, content in parts.items():
            package.writestr(name, content)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('output')
    generate(parser.parse_args().output)
