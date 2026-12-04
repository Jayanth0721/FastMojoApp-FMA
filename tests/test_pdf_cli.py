import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from reportlab.pdfgen import canvas


def _make_sample_pdf(path: Path, text: str = "FastMojo Headless CLI") -> None:
    c = canvas.Canvas(str(path))
    c.drawString(72, 720, text)
    c.showPage()
    c.save()


class PdfCliTests(unittest.TestCase):
    def test_schema_inspect_compress_and_batch(self) -> None:
        schema_proc = subprocess.run(
            [sys.executable, "-m", "backend.pdf_cli", "schema"],
            capture_output=True,
            text=True,
            check=True,
        )
        schema = json.loads(schema_proc.stdout)
        self.assertIn("inspect", schema["commands"])
        self.assertIn("guided-pipeline", schema["commands"])

        with tempfile.TemporaryDirectory() as tmp:
            tmp_dir = Path(tmp)
            src = tmp_dir / "sample.pdf"
            out = tmp_dir / "compressed.pdf"
            manifest = tmp_dir / "batch.json"
            _make_sample_pdf(src)

            inspect_proc = subprocess.run(
                [sys.executable, "-m", "backend.pdf_cli", "inspect", str(src)],
                capture_output=True,
                text=True,
                check=True,
            )
            inspected = json.loads(inspect_proc.stdout)
            self.assertEqual(inspected["page_count"], 1)

            manifest.write_text(
                json.dumps([
                    {"op": "compress", "file": str(src), "out": str(out)},
                    {"op": "standards", "file": str(src), "fix": False},
                ]),
                encoding="utf-8",
            )
            batch_proc = subprocess.run(
                [sys.executable, "-m", "backend.pdf_cli", "batch", str(manifest)],
                capture_output=True,
                text=True,
                check=True,
            )
            batch_res = json.loads(batch_proc.stdout)
            self.assertTrue(batch_res["success"])
            self.assertEqual(batch_res["count"], 2)
            self.assertTrue(out.exists())


if __name__ == "__main__":
    unittest.main()
