"""Office preview extraction tests for DOCX/PPTX edge cases."""

import tempfile
import unittest
import zipfile
from pathlib import Path

from backend.routers.fs_manager import _extract_office_preview_sync


def _write_zip(path: Path, entries: dict[str, str]) -> None:
    with zipfile.ZipFile(path, "w", compression=zipfile.ZIP_DEFLATED) as zf:
        for name, body in entries.items():
            zf.writestr(name, body)


class OfficePreviewEdgeCaseTests(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.root = Path(self._tmp.name)

    def tearDown(self) -> None:
        self._tmp.cleanup()

    def test_docx_omml_equations_and_nested_tables(self) -> None:
        document = """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document
  xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"
  xmlns:m="http://schemas.openxmlformats.org/officeDocument/2006/math">
  <w:body>
    <w:p>
      <w:r><w:t xml:space="preserve">Energy </w:t></w:r>
      <m:oMath>
        <m:f>
          <m:num><m:r><m:t>a+b</m:t></m:r></m:num>
          <m:den><m:r><m:t>c</m:t></m:r></m:den>
        </m:f>
      </m:oMath>
      <w:r><w:t xml:space="preserve"> and </w:t></w:r>
      <m:oMath>
        <m:sSup>
          <m:e><m:r><m:t>x</m:t></m:r></m:e>
          <m:sup><m:r><m:t>2</m:t></m:r></m:sup>
        </m:sSup>
      </m:oMath>
    </w:p>
    <w:tbl>
      <w:tr>
        <w:tc>
          <w:p><w:r><w:t>Outer</w:t></w:r></w:p>
          <w:tbl>
            <w:tr>
              <w:tc><w:p><w:r><w:t>Inner A</w:t></w:r></w:p></w:tc>
              <w:tc><w:p><w:r><w:t>Inner B</w:t></w:r></w:p></w:tc>
            </w:tr>
          </w:tbl>
        </w:tc>
      </w:tr>
    </w:tbl>
  </w:body>
</w:document>
"""
        path = self.root / "equations.docx"
        _write_zip(path, {"word/document.xml": document})

        data = _extract_office_preview_sync(str(path))
        self.assertEqual(data["kind"], "docx")
        section = data["sections"][0]
        self.assertEqual(section["blocks"][0]["text"], "Energy (a+b)/c and x^2")
        math_runs = [
            run["text"]
            for run in section["blocks"][0]["runs"]
            if run["font_family"] == "Cambria Math"
        ]
        self.assertEqual(math_runs, ["(a+b)/c", "x^2"])

        self.assertTrue(section["rows"])
        cell = section["rows"][0][0]
        self.assertIn("Outer", cell)
        self.assertIn("Nested table:", cell)
        self.assertIn("Inner A | Inner B", cell)

    def test_pptx_chart_smartart_math_and_layout_metrics(self) -> None:
        slide = """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sld
  xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
  xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"
  xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart"
  xmlns:dgm="http://schemas.openxmlformats.org/drawingml/2006/diagram"
  xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"
  xmlns:a14="http://schemas.microsoft.com/office/drawing/2010/main"
  xmlns:m="http://schemas.openxmlformats.org/officeDocument/2006/math">
  <p:cSld>
    <p:spTree>
      <p:sp>
        <p:spPr>
          <a:xfrm>
            <a:off x="952500" y="952500"/>
            <a:ext cx="5715000" cy="1905000"/>
          </a:xfrm>
          <a:prstGeom prst="roundRect"/>
        </p:spPr>
        <p:txBody>
          <a:bodyPr wrap="none"/>
          <a:lstStyle/>
          <a:p>
            <a:pPr algn="ctr"><a:lnSpc><a:spcPct val="150000"/></a:lnSpc></a:pPr>
            <a:r><a:rPr lang="en-US" sz="2400" b="1"/><a:t>Title</a:t></a:r>
            <a14:m>
              <m:oMath><m:r><m:t>x^2</m:t></m:r></m:oMath>
            </a14:m>
          </a:p>
        </p:txBody>
      </p:sp>
      <p:graphicFrame>
        <p:xfrm>
          <a:off x="952500" y="2857500"/>
          <a:ext cx="5715000" cy="2857500"/>
        </p:xfrm>
        <a:graphic>
          <a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/chart">
            <c:chart r:id="rId2"/>
          </a:graphicData>
        </a:graphic>
      </p:graphicFrame>
      <p:graphicFrame>
        <p:xfrm>
          <a:off x="6667500" y="952500"/>
          <a:ext cx="3800000" cy="2857500"/>
        </p:xfrm>
        <a:graphic>
          <a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/diagram">
            <dgm:relIds r:dm="rId3"/>
          </a:graphicData>
        </a:graphic>
      </p:graphicFrame>
    </p:spTree>
  </p:cSld>
</p:sld>
"""
        rels = """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/chart" Target="../charts/chart1.xml"/>
  <Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/diagramData" Target="../diagrams/data1.xml"/>
</Relationships>
"""
        chart = """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<c:chartSpace
  xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart"
  xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <c:chart>
    <c:title>
      <c:tx><c:rich><a:p><a:r><a:t>Sales 2026</a:t></a:r></a:p></c:rich></c:tx>
    </c:title>
    <c:plotArea>
      <c:barChart>
        <c:ser>
          <c:tx><c:strRef><c:strCache><c:pt idx="0"><c:v>Q1</c:v></c:pt></c:strCache></c:strRef></c:tx>
          <c:cat><c:strRef><c:strCache>
            <c:pt idx="0"><c:v>Jan</c:v></c:pt>
            <c:pt idx="1"><c:v>Feb</c:v></c:pt>
          </c:strCache></c:strRef></c:cat>
          <c:val><c:numRef><c:numCache>
            <c:pt idx="0"><c:v>10</c:v></c:pt>
            <c:pt idx="1"><c:v>20</c:v></c:pt>
          </c:numCache></c:numRef></c:val>
        </c:ser>
      </c:barChart>
    </c:plotArea>
  </c:chart>
</c:chartSpace>
"""
        diagram = """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<dgm:dataModel
  xmlns:dgm="http://schemas.openxmlformats.org/drawingml/2006/diagram"
  xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <dgm:ptLst>
    <dgm:pt modelId="1"><dgm:t><a:p><a:r><a:t>Idea</a:t></a:r></a:p></dgm:t></dgm:pt>
    <dgm:pt modelId="2"><dgm:t><a:p><a:r><a:t>Build</a:t></a:r></a:p></dgm:t></dgm:pt>
    <dgm:pt modelId="3"><dgm:t><a:p><a:r><a:t>Launch</a:t></a:r></a:p></dgm:t></dgm:pt>
  </dgm:ptLst>
</dgm:dataModel>
"""
        path = self.root / "deck.pptx"
        _write_zip(
            path,
            {
                "ppt/slides/slide1.xml": slide,
                "ppt/slides/_rels/slide1.xml.rels": rels,
                "ppt/charts/chart1.xml": chart,
                "ppt/diagrams/data1.xml": diagram,
            },
        )

        data = _extract_office_preview_sync(str(path))
        self.assertEqual(data["kind"], "pptx")
        section = data["sections"][0]
        by_kind = {el["kind"]: el for el in section["elements"]}

        text_el = by_kind.get("text") or by_kind.get("rect")
        self.assertIsNotNone(text_el, f"Expected text/rect element in {list(by_kind.keys())}")
        self.assertIn("Title", text_el["text"])
        self.assertIn("x^2", text_el["text"])
        self.assertTrue(text_el["no_wrap"])
        self.assertAlmostEqual(text_el["line_spacing"], 1.5)
        self.assertEqual(text_el["align"], "center")

        self.assertIn("chart", by_kind)
        self.assertEqual(
            by_kind["chart"]["text"],
            "Chart: Sales 2026\nQ1: Jan = 10, Feb = 20",
        )

        self.assertIn("diagram", by_kind)
        self.assertEqual(by_kind["diagram"]["text"], "Idea\nBuild\nLaunch")
        self.assertTrue(
            any("Sales 2026" in block["text"] for block in section["blocks"])
        )

    def test_pptx_placeholder_geometry_and_master_theme_inheritance(self) -> None:
        presentation = """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:presentation
  xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">
  <p:sldSz cx="12192000" cy="6858000"/>
</p:presentation>
"""
        theme = """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<a:theme
  xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"
  name="Office Theme">
  <a:themeElements>
    <a:clrScheme name="Office">
      <a:dk1><a:sysClr val="windowText" lastClr="111827"/></a:dk1>
      <a:lt1><a:sysClr val="window" lastClr="FFFFFF"/></a:lt1>
      <a:dk2><a:srgbClr val="1F2937"/></a:dk2>
      <a:lt2><a:srgbClr val="F3F4F6"/></a:lt2>
      <a:accent1><a:srgbClr val="2563EB"/></a:accent1>
      <a:accent2><a:srgbClr val="7C3AED"/></a:accent2>
      <a:accent3><a:srgbClr val="059669"/></a:accent3>
      <a:accent4><a:srgbClr val="D97706"/></a:accent4>
      <a:accent5><a:srgbClr val="DC2626"/></a:accent5>
      <a:accent6><a:srgbClr val="0891B2"/></a:accent6>
      <a:hlink><a:srgbClr val="2563EB"/></a:hlink>
      <a:folHlink><a:srgbClr val="7C3AED"/></a:folHlink>
    </a:clrScheme>
    <a:fontScheme name="Office">
      <a:majorFont><a:latin typeface="Aptos Display"/></a:majorFont>
      <a:minorFont><a:latin typeface="Aptos"/></a:minorFont>
    </a:fontScheme>
  </a:themeElements>
</a:theme>
"""
        master = """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sldMaster
  xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
  xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <p:cSld>
    <p:spTree>
      <p:sp>
        <p:nvSpPr>
          <p:cNvPr id="2" name="Title Placeholder"/>
          <p:cNvSpPr/>
          <p:nvPr><p:ph type="title"/></p:nvPr>
        </p:nvSpPr>
        <p:spPr>
          <a:xfrm>
            <a:off x="914400" y="457200"/>
            <a:ext cx="10363200" cy="914400"/>
          </a:xfrm>
        </p:spPr>
        <p:txBody><a:bodyPr/><a:p><a:r><a:t>Master title</a:t></a:r></a:p></p:txBody>
      </p:sp>
      <p:sp>
        <p:nvSpPr>
          <p:cNvPr id="3" name="Body Placeholder"/>
          <p:cNvSpPr/>
          <p:nvPr><p:ph type="body" idx="1"/></p:nvPr>
        </p:nvSpPr>
        <p:spPr>
          <a:xfrm>
            <a:off x="609600" y="1371600"/>
            <a:ext cx="10972800" cy="4572000"/>
          </a:xfrm>
        </p:spPr>
        <p:txBody><a:bodyPr/><a:p><a:r><a:t>Master body</a:t></a:r></a:p></p:txBody>
      </p:sp>
    </p:spTree>
  </p:cSld>
  <p:txStyles>
    <p:titleStyle>
      <a:lvl1pPr algn="ctr">
        <a:defRPr sz="4400" b="1">
          <a:latin typeface="+mj-lt"/>
          <a:solidFill><a:schemeClr val="tx1"/></a:solidFill>
        </a:defRPr>
      </a:lvl1pPr>
    </p:titleStyle>
    <p:bodyStyle>
      <a:lvl1pPr algn="l">
        <a:lnSpc><a:spcPct val="120000"/></a:lnSpc>
        <a:defRPr sz="2400">
          <a:latin typeface="+mn-lt"/>
          <a:solidFill><a:schemeClr val="tx1"/></a:solidFill>
        </a:defRPr>
      </a:lvl1pPr>
    </p:bodyStyle>
    <p:otherStyle>
      <a:lvl1pPr><a:defRPr sz="1800"/></a:lvl1pPr>
    </p:otherStyle>
  </p:txStyles>
</p:sldMaster>
"""
        layout = """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sldLayout
  xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
  xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <p:cSld>
    <p:spTree>
      <p:sp>
        <p:nvSpPr>
          <p:cNvPr id="2" name="Title 1"/>
          <p:cNvSpPr/>
          <p:nvPr><p:ph type="title"/></p:nvPr>
        </p:nvSpPr>
        <p:spPr>
          <a:xfrm>
            <a:off x="914400" y="457200"/>
            <a:ext cx="10363200" cy="914400"/>
          </a:xfrm>
        </p:spPr>
        <p:txBody>
          <a:bodyPr/>
          <a:lstStyle>
            <a:lvl1pPr algn="ctr">
              <a:defRPr sz="4000" b="1">
                <a:latin typeface="+mj-lt"/>
                <a:solidFill><a:schemeClr val="accent1"/></a:solidFill>
              </a:defRPr>
            </a:lvl1pPr>
          </a:lstStyle>
          <a:p><a:r><a:t>Layout title prompt</a:t></a:r></a:p>
        </p:txBody>
      </p:sp>
      <p:sp>
        <p:nvSpPr>
          <p:cNvPr id="3" name="Content Placeholder 2"/>
          <p:cNvSpPr/>
          <p:nvPr><p:ph type="body" idx="1"/></p:nvPr>
        </p:nvSpPr>
        <p:spPr/>
        <p:txBody><a:bodyPr/><a:p><a:r><a:t>Layout body prompt</a:t></a:r></a:p></p:txBody>
      </p:sp>
    </p:spTree>
  </p:cSld>
</p:sldLayout>
"""
        slide = """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sld
  xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
  xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <p:cSld>
    <p:spTree>
      <p:sp>
        <p:nvSpPr><p:cNvPr id="2" name="Fallback"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr>
        <p:spPr/>
        <p:txBody><a:bodyPr/><a:p><a:r><a:t>Fallback card</a:t></a:r></a:p></p:txBody>
      </p:sp>
      <p:sp>
        <p:nvSpPr>
          <p:cNvPr id="3" name="Title 1"/>
          <p:cNvSpPr/>
          <p:nvPr><p:ph type="title"/></p:nvPr>
        </p:nvSpPr>
        <p:spPr/>
        <p:txBody>
          <a:bodyPr/>
          <a:p><a:r><a:t>Quarterly Review</a:t></a:r></a:p>
        </p:txBody>
      </p:sp>
      <p:sp>
        <p:nvSpPr>
          <p:cNvPr id="4" name="Content Placeholder 2"/>
          <p:cNvSpPr/>
          <p:nvPr><p:ph idx="1"/></p:nvPr>
        </p:nvSpPr>
        <p:spPr/>
        <p:txBody>
          <a:bodyPr/>
          <a:p><a:r><a:t>First point</a:t></a:r></a:p>
        </p:txBody>
      </p:sp>
    </p:spTree>
  </p:cSld>
</p:sld>
"""
        layout_rels = """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideMaster" Target="../slideMasters/slideMaster1.xml"/>
</Relationships>
"""
        slide_rels = """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout" Target="../slideLayouts/slideLayout1.xml"/>
</Relationships>
"""
        path = self.root / "placeholders.pptx"
        _write_zip(
            path,
            {
                "ppt/presentation.xml": presentation,
                "ppt/theme/theme1.xml": theme,
                "ppt/slideMasters/slideMaster1.xml": master,
                "ppt/slideLayouts/slideLayout1.xml": layout,
                "ppt/slideLayouts/_rels/slideLayout1.xml.rels": layout_rels,
                "ppt/slides/slide1.xml": slide,
                "ppt/slides/_rels/slide1.xml.rels": slide_rels,
            },
        )

        data = _extract_office_preview_sync(str(path))
        self.assertEqual(data["kind"], "pptx")
        self.assertAlmostEqual(data["slide_w"], 1280.0)
        self.assertAlmostEqual(data["slide_h"], 720.0)
        section = data["sections"][0]
        by_text = {el["text"]: el for el in section["elements"]}

        fallback = by_text["Fallback card"]
        self.assertAlmostEqual(fallback["x"], 56.0 * 1280.0 / 960.0, places=2)
        self.assertAlmostEqual(fallback["y"], 56.0 * 720.0 / 540.0, places=2)
        self.assertAlmostEqual(fallback["w"], 848.0 * 1280.0 / 960.0, places=2)
        self.assertAlmostEqual(fallback["h"], 110.0 * 720.0 / 540.0, places=2)

        title = by_text["Quarterly Review"]
        self.assertAlmostEqual(title["x"], 96.0, places=2)
        self.assertAlmostEqual(title["y"], 48.0, places=2)
        self.assertAlmostEqual(title["w"], 1088.0, places=2)
        self.assertAlmostEqual(title["h"], 96.0, places=2)
        self.assertAlmostEqual(title["font_size"], 40.0 * 96.0 / 72.0, places=2)
        self.assertEqual(title["font_family"], "Aptos Display")
        self.assertEqual(title["color"], "#2563EB")
        self.assertTrue(title["bold"])
        self.assertEqual(title["align"], "center")

        body = by_text["First point"]
        self.assertAlmostEqual(body["x"], 64.0, places=2)
        self.assertAlmostEqual(body["y"], 144.0, places=2)
        self.assertAlmostEqual(body["w"], 1152.0, places=2)
        self.assertAlmostEqual(body["h"], 480.0, places=2)
        self.assertAlmostEqual(body["font_size"], 32.0, places=2)
        self.assertEqual(body["font_family"], "Aptos")
        self.assertEqual(body["color"], "#111827")
        self.assertEqual(body["align"], "left")
        self.assertAlmostEqual(body["line_spacing"], 1.2, places=2)

        self.assertEqual(
            [b["text"] for b in section["blocks"]],
            ["Fallback card", "Quarterly Review", "First point"],
        )


if __name__ == "__main__":
    unittest.main()
