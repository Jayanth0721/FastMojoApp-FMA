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

        self.assertIn("text", by_kind)
        text_el = by_kind["text"]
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


if __name__ == "__main__":
    unittest.main()
