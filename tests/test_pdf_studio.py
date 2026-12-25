"""Unit & integration tests for File & PDF Studio endpoints."""

import io
import unittest
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont
from fastapi.testclient import TestClient
from pypdf import PdfReader

from app import app
from backend.config import CONVERT_DIR


def _sample_image_bytes(label: str) -> bytes:
    img = Image.new("RGB", (680, 180), "white")
    draw = ImageDraw.Draw(img)
    try:
        font = ImageFont.truetype("arial.ttf", 36)
    except Exception:
        font = ImageFont.load_default()
    draw.text((24, 56), label, fill="black", font=font)
    buf = io.BytesIO()
    img.save(buf, format="PNG")
    return buf.getvalue()


class PdfStudioEndpointTests(unittest.TestCase):
    """Covers Scan-to-PDF, Merge, Split/Rotate, Page Numbers, Stamps, Annotation & OCR."""

    def setUp(self) -> None:
        self.client = TestClient(app)
        self.created_files: list[str] = []

    def tearDown(self) -> None:
        for fname in self.created_files:
            (CONVERT_DIR / fname).unlink(missing_ok=True)

    def test_full_pdf_studio_pipeline(self) -> None:
        img_a = _sample_image_bytes("FASTMOJO PAGE ONE")
        img_b = _sample_image_bytes("FASTMOJO PAGE TWO")

        # 1. Multi-image Scan to PDF
        r_scan = self.client.post(
            "/api/pdf/images-to-pdf",
            files=[("files", ("a.png", img_a, "image/png")), ("files", ("b.png", img_b, "image/png"))],
            data={"scan_enhance": "true", "page_size": "a4", "output_name": "_ut_scan"},
        )
        self.assertEqual(r_scan.status_code, 200)
        d_scan = r_scan.json()
        self.assertTrue(d_scan["success"])
        self.assertEqual(d_scan["pages"], 2)
        self.created_files.append(d_scan["filename"])

        pdf_bytes = (CONVERT_DIR / d_scan["filename"]).read_bytes()

        # 2. Inspect PDF
        r_insp = self.client.post("/api/pdf/inspect", files={"file": ("doc.pdf", pdf_bytes, "application/pdf")})
        self.assertEqual(r_insp.json()["page_count"], 2)

        # 3. Merge PDFs
        r_merge = self.client.post(
            "/api/pdf/merge",
            files=[("files", ("1.pdf", pdf_bytes, "application/pdf")), ("files", ("2.pdf", pdf_bytes, "application/pdf"))],
            data={"output_name": "_ut_merge"},
        )
        self.assertTrue(r_merge.json()["success"])
        self.assertEqual(r_merge.json()["pages"], 4)
        self.created_files.append(r_merge.json()["filename"])

        # 4. Split / Reorder / Rotate
        r_org = self.client.post(
            "/api/pdf/organize",
            files={"file": ("doc.pdf", pdf_bytes, "application/pdf")},
            data={"pages_spec": "2", "rotate_deg": "90", "output_name": "_ut_org"},
        )
        self.assertTrue(r_org.json()["success"])
        self.assertEqual(r_org.json()["pages"], 1)
        self.created_files.append(r_org.json()["filename"])

        # 5. Page Numbers & Watermark
        r_num = self.client.post(
            "/api/pdf/page-numbers",
            files={"file": ("doc.pdf", pdf_bytes, "application/pdf")},
            data={
                "position": "bottom-center",
                "template": "Page {n} of {total}",
                "start_num": "1",
                "font_size": "10",
                "watermark": "INTERNAL",
                "output_name": "_ut_num",
            },
        )
        self.assertTrue(r_num.json()["success"])
        self.created_files.append(r_num.json()["filename"])
        reader = PdfReader(str(CONVERT_DIR / r_num.json()["filename"]))
        self.assertIn("Page 1 of 2", reader.pages[0].extract_text() or "")

        # 6. Signature / Image Stamp
        r_sig = self.client.post(
            "/api/pdf/stamp-image",
            files={"file": ("doc.pdf", pdf_bytes, "application/pdf"), "image": ("sig.png", img_a, "image/png")},
            data={"page_spec": "last", "x_pct": "60", "y_pct": "75", "width_pct": "24", "output_name": "_ut_sig"},
        )
        self.assertTrue(r_sig.json()["success"])
        self.assertEqual(r_sig.json()["pages_stamped"], 1)
        self.created_files.append(r_sig.json()["filename"])

        # 7. Annotate Text
        r_txt = self.client.post(
            "/api/pdf/annotate-text",
            files={"file": ("doc.pdf", pdf_bytes, "application/pdf")},
            data={"page_num": "1", "text": "Approved", "whiteout_bg": "true", "output_name": "_ut_ann"},
        )
        self.assertTrue(r_txt.json()["success"])
        self.created_files.append(r_txt.json()["filename"])

        # 8. Offline OCR
        r_ocr = self.client.post(
            "/api/pdf/ocr",
            files={"file": ("a.png", img_a, "image/png")},
            data={"output_format": "pdf", "output_name": "_ut_ocr"},
        )
        self.assertTrue(r_ocr.json()["success"])
        self.assertIn("FASTMOJO", r_ocr.json()["text"].upper())
        self.created_files.append(r_ocr.json()["filename"])


        # 9. PdfCraft Visual Card Workbench (Duplicate + Rotate + Reorder)
        r_cards = self.client.post(
            "/api/pdf/apply-cards",
            files={"file": ("doc.pdf", pdf_bytes, "application/pdf")},
            data={
                "cards_json": '[{"source_page": 2, "rotate": 90}, {"source_page": 1, "rotate": 0}, {"source_page": 2, "rotate": 0}]',
                "output_name": "_ut_cards",
            },
        )
        self.assertTrue(r_cards.json()["success"])
        self.assertEqual(r_cards.json()["pages"], 3)
        self.created_files.append(r_cards.json()["filename"])

        # 10. PdfCraft Markup (Highlight + Redact + Comment + Stamp)
        r_mark = self.client.post(
            "/api/pdf/markup",
            files={"file": ("doc.pdf", pdf_bytes, "application/pdf")},
            data={
                "items_json": '[{"kind":"highlight","page":1,"x_pct":10,"y_pct":20,"w_pct":40,"h_pct":5,"color":"#facc15","text":""},{"kind":"redact","page":1,"x_pct":10,"y_pct":35,"w_pct":30,"h_pct":6,"color":"#000000","text":""},{"kind":"comment","page":2,"x_pct":50,"y_pct":25,"w_pct":35,"h_pct":12,"color":"#fef3c7","text":"Check total"},{"kind":"stamp","page":2,"x_pct":55,"y_pct":70,"w_pct":30,"h_pct":10,"color":"#dc2626","text":"CONFIDENTIAL"}]',
                "output_name": "_ut_mark",
            },
        )
        self.assertTrue(r_mark.json()["success"])
        self.assertEqual(r_mark.json()["pages_stamped"], 2)
        self.created_files.append(r_mark.json()["filename"])

        # 11. PdfCraft Metadata & AES-256 Encryption + Unlock Inspect
        r_sec = self.client.post(
            "/api/pdf/security-meta",
            files={"file": ("doc.pdf", pdf_bytes, "application/pdf")},
            data={
                "title": "Contract 2026",
                "author": "FastMojo",
                "subject": "PdfCraft Workbench",
                "new_password": "secret123",
                "clean_rewrite": "true",
                "output_name": "_ut_sec",
            },
        )
        self.assertTrue(r_sec.json()["success"])
        self.created_files.append(r_sec.json()["filename"])
        enc_bytes = (CONVERT_DIR / r_sec.json()["filename"]).read_bytes()

        r_locked = self.client.post("/api/pdf/inspect", files={"file": ("enc.pdf", enc_bytes, "application/pdf")})
        self.assertTrue(r_locked.json()["encrypted"])
        self.assertEqual(r_locked.json()["page_count"], 0)

        r_unlocked = self.client.post(
            "/api/pdf/inspect",
            files={"file": ("enc.pdf", enc_bytes, "application/pdf")},
            data={"password": "secret123"},
        )
        self.assertTrue(r_unlocked.json()["encrypted"])
        self.assertEqual(r_unlocked.json()["page_count"], 2)
        self.assertEqual(r_unlocked.json()["title"], "Contract 2026")

        # 12. PdfCraft Split into ZIP
        import zipfile
        r_zip = self.client.post(
            "/api/pdf/split-zip",
            files={"file": ("doc.pdf", pdf_bytes, "application/pdf")},
            data={"chunk_size": "1", "output_name": "_ut_split"},
        )
        self.assertTrue(r_zip.json()["success"])
        self.assertEqual(r_zip.json()["pages"], 2)
        self.created_files.append(r_zip.json()["filename"])
        with zipfile.ZipFile(CONVERT_DIR / r_zip.json()["filename"]) as zf:
            self.assertEqual(len(zf.namelist()), 2)

        # 13. PyMuPDF Page Render & Batch Thumbnails
        r_ren = self.client.post(
            "/api/pdf/render-page",
            files={"file": ("num.pdf", (CONVERT_DIR / r_num.json()["filename"]).read_bytes(), "application/pdf")},
            data={"page_num": "1", "zoom": "1.2"},
        )
        self.assertTrue(r_ren.json()["success"])
        self.assertTrue(r_ren.json()["image"].startswith("data:image/png;base64,"))

        r_th = self.client.post(
            "/api/pdf/thumbnails",
            files={"file": ("num.pdf", (CONVERT_DIR / r_num.json()["filename"]).read_bytes(), "application/pdf")},
            data={"max_pages": "5"},
        )
        self.assertTrue(r_th.json()["success"])
        self.assertEqual(len(r_th.json()["thumbnails"]), 2)

        # 14. PyMuPDF Text Search & True Two-Phase Structural Redaction
        num_bytes = (CONVERT_DIR / r_num.json()["filename"]).read_bytes()
        r_srch = self.client.post(
            "/api/pdf/search",
            files={"file": ("num.pdf", num_bytes, "application/pdf")},
            data={"query": "Page 1 of 2"},
        )
        self.assertTrue(r_srch.json()["success"])
        self.assertGreaterEqual(len(r_srch.json()["matches"]), 1)
        hit = r_srch.json()["matches"][0]

        import json as _json
        r_red = self.client.post(
            "/api/pdf/markup",
            files={"file": ("num.pdf", num_bytes, "application/pdf")},
            data={
                "items_json": _json.dumps([{
                    "kind": "redact",
                    "page": hit["page"],
                    "x_pct": max(0.0, hit["x_pct"] - 1.0),
                    "y_pct": max(0.0, hit["y_pct"] - 1.0),
                    "w_pct": hit["w_pct"] + 2.0,
                    "h_pct": hit["h_pct"] + 2.0,
                    "color": "#000000",
                    "text": "",
                }]),
                "output_name": "_ut_redacted",
            },
        )
        self.assertTrue(r_red.json()["success"])
        self.created_files.append(r_red.json()["filename"])
        redacted_bytes = (CONVERT_DIR / r_red.json()["filename"]).read_bytes()
        r_after = self.client.post(
            "/api/pdf/search",
            files={"file": ("red.pdf", redacted_bytes, "application/pdf")},
            data={"query": "Page 1 of 2"},
        )
        self.assertEqual(len(r_after.json()["matches"]), 0)

        # 15. PyMuPDF Compress / Garbage-Collect Rewrite
        r_comp = self.client.post(
            "/api/pdf/compress",
            files={"file": ("num.pdf", num_bytes, "application/pdf")},
            data={"output_name": "_ut_compressed"},
        )
        self.assertTrue(r_comp.json()["success"])
        self.assertGreater(r_comp.json()["compressed_bytes"], 0)
        self.created_files.append(r_comp.json()["filename"])

        # 16. Compare Files (Identical vs Changed PDFs)
        ann_bytes = (CONVERT_DIR / r_txt.json()["filename"]).read_bytes()
        r_cmp = self.client.post(
            "/api/pdf/compare",
            files={
                "file_a": ("orig.pdf", pdf_bytes, "application/pdf"),
                "file_b": ("edited.pdf", ann_bytes, "application/pdf"),
            },
        )
        self.assertTrue(r_cmp.json()["success"])
        self.assertGreaterEqual(r_cmp.json()["changed_pages"], 1)
        self.assertTrue(r_cmp.json()["pages"][0]["left_image"].startswith("data:image/png;base64,"))

        # 17. Prepare a Form (Author Widgets -> Inspect -> Fill Values)
        r_form_new = self.client.post(
            "/api/pdf/forms/apply",
            files={"file": ("doc.pdf", pdf_bytes, "application/pdf")},
            data={
                "new_fields_json": _json.dumps([
                    {"name": "applicant", "kind": "text", "page": 1, "x_pct": 12, "y_pct": 25, "w_pct": 30, "h_pct": 5, "value": "Ada"},
                    {"name": "agreed", "kind": "checkbox", "page": 1, "x_pct": 12, "y_pct": 35, "w_pct": 4, "h_pct": 3.5, "value": "false"},
                ]),
                "output_name": "_ut_form_authored",
            },
        )
        self.assertTrue(r_form_new.json()["success"])
        self.assertEqual(r_form_new.json()["fields_added"], 2)
        self.created_files.append(r_form_new.json()["filename"])

        authored_bytes = (CONVERT_DIR / r_form_new.json()["filename"]).read_bytes()
        r_form_insp = self.client.post(
            "/api/pdf/forms/inspect",
            files={"file": ("form.pdf", authored_bytes, "application/pdf")},
        )
        self.assertTrue(r_form_insp.json()["success"])
        self.assertEqual(len(r_form_insp.json()["fields"]), 2)

        r_form_fill = self.client.post(
            "/api/pdf/forms/apply",
            files={"file": ("form.pdf", authored_bytes, "application/pdf")},
            data={
                "fill_values_json": _json.dumps({"applicant": "Grace Hopper", "agreed": "true"}),
                "output_name": "_ut_form_filled",
            },
        )
        self.assertTrue(r_form_fill.json()["success"])
        self.assertEqual(r_form_fill.json()["fields_updated"], 2)
        self.created_files.append(r_form_fill.json()["filename"])

        filled_bytes = (CONVERT_DIR / r_form_fill.json()["filename"]).read_bytes()
        r_form_check = self.client.post(
            "/api/pdf/forms/inspect",
            files={"file": ("filled.pdf", filled_bytes, "application/pdf")},
        )
        vals = {f["name"]: f["value"] for f in r_form_check.json()["fields"]}
        self.assertEqual(vals.get("applicant"), "Grace Hopper")
        self.assertEqual(vals.get("agreed"), "true")

        # 18. Use a Certificate (X.509 PKCS#7 Sign + ByteRange Integrity Inspect)
        r_cert = self.client.post(
            "/api/pdf/cert/sign",
            files={"file": ("doc.pdf", pdf_bytes, "application/pdf")},
            data={"signer_name": "Jayanth Studio", "reason": "Final Signoff", "location": "Local", "output_name": "_ut_cert"},
        )
        self.assertTrue(r_cert.json()["success"])
        self.created_files.append(r_cert.json()["filename"])
        cert_bytes = (CONVERT_DIR / r_cert.json()["filename"]).read_bytes()

        r_cert_insp = self.client.post(
            "/api/pdf/cert/inspect",
            files={"file": ("signed.pdf", cert_bytes, "application/pdf")},
        )
        self.assertTrue(r_cert_insp.json()["success"])
        self.assertEqual(r_cert_insp.json()["count"], 1)
        self.assertTrue(r_cert_insp.json()["signatures"][0]["intact"])
        self.assertEqual(r_cert_insp.json()["signatures"][0]["signer"], "Jayanth Studio")

        # 19. Apply PDF Standards (PDF/A Audit & Sanitize)
        r_std = self.client.post(
            "/api/pdf/standards",
            files={"file": ("doc.pdf", pdf_bytes, "application/pdf")},
            data={"fix_issues": "true", "output_name": "_ut_pdfa"},
        )
        self.assertTrue(r_std.json()["success"])
        self.assertTrue(r_std.json()["after"]["has_xmp"])
        self.assertTrue(r_std.json()["after"]["compliant"])
        self.created_files.append(r_std.json()["filename"])

        # 20. Use Guided Actions (Multi-Step Pipeline)
        r_pipe = self.client.post(
            "/api/pdf/guided-pipeline",
            files={"file": ("doc.pdf", pdf_bytes, "application/pdf")},
            data={
                "steps_json": _json.dumps([
                    {"op": "stamp", "text": "DRAFT"},
                    {"op": "page_numbers"},
                    {"op": "standards"},
                    {"op": "compress"},
                ]),
                "output_name": "_ut_guided",
            },
        )
        self.assertTrue(r_pipe.json()["success"])
        self.assertEqual(len(r_pipe.json()["steps_applied"]), 4)
        self.created_files.append(r_pipe.json()["filename"])

    def test_encrypted_metadata_edit_preserves_encryption(self) -> None:
        img = _sample_image_bytes("SECRET PAGE")
        r_scan = self.client.post(
            "/api/pdf/images-to-pdf",
            files=[("files", ("scan.png", img, "image/png"))],
            data={"output_name": "_ut_enc_scan"},
        )
        self.assertTrue(r_scan.json()["success"])
        self.created_files.append(r_scan.json()["filename"])
        clear_bytes = (CONVERT_DIR / r_scan.json()["filename"]).read_bytes()

        r_lock = self.client.post(
            "/api/pdf/security-meta",
            files={"file": ("scan.pdf", clear_bytes, "application/pdf")},
            data={"title": "Locked Title", "new_password": "lock-pass", "output_name": "_ut_enc_locked"},
        )
        self.assertTrue(r_lock.json()["success"])
        self.created_files.append(r_lock.json()["filename"])
        locked_bytes = (CONVERT_DIR / r_lock.json()["filename"]).read_bytes()

        # Metadata-only edit with current password must not silently strip encryption.
        r_edit = self.client.post(
            "/api/pdf/security-meta",
            files={"file": ("locked.pdf", locked_bytes, "application/pdf")},
            data={"title": "Edited Title", "current_password": "lock-pass", "output_name": "_ut_enc_edited"},
        )
        self.assertTrue(r_edit.json()["success"])
        self.created_files.append(r_edit.json()["filename"])
        edited_bytes = (CONVERT_DIR / r_edit.json()["filename"]).read_bytes()

        r_locked = self.client.post(
            "/api/pdf/inspect",
            files={"file": ("edited.pdf", edited_bytes, "application/pdf")},
        )
        self.assertTrue(r_locked.json()["encrypted"])
        self.assertEqual(r_locked.json()["page_count"], 0)

        r_unlocked = self.client.post(
            "/api/pdf/inspect",
            files={"file": ("edited.pdf", edited_bytes, "application/pdf")},
            data={"password": "lock-pass"},
        )
        self.assertTrue(r_unlocked.json()["encrypted"])
        self.assertEqual(r_unlocked.json()["page_count"], 1)
        self.assertEqual(r_unlocked.json()["title"], "Edited Title")

        r_audit = self.client.post(
            "/api/pdf/standards",
            files={"file": ("edited.pdf", edited_bytes, "application/pdf")},
            data={"fix_issues": "false", "password": "lock-pass"},
        )
        self.assertTrue(r_audit.json()["success"])
        self.assertFalse(r_audit.json()["before"]["encryption_free"])

        r_remove = self.client.post(
            "/api/pdf/security-meta",
            files={"file": ("edited.pdf", edited_bytes, "application/pdf")},
            data={"current_password": "lock-pass", "remove_password": "true", "output_name": "_ut_enc_unlocked"},
        )
        self.assertTrue(r_remove.json()["success"])
        self.created_files.append(r_remove.json()["filename"])
        unlocked_bytes = (CONVERT_DIR / r_remove.json()["filename"]).read_bytes()
        self.assertFalse(PdfReader(io.BytesIO(unlocked_bytes)).is_encrypted)

    def test_certificate_signing_preserves_catalog_and_prior_signatures(self) -> None:
        import pymupdf

        img = _sample_image_bytes("SIGNED PAGE")
        r_scan = self.client.post(
            "/api/pdf/images-to-pdf",
            files=[("files", ("scan.png", img, "image/png"))],
            data={"output_name": "_ut_sign_scan"},
        )
        self.assertTrue(r_scan.json()["success"])
        self.created_files.append(r_scan.json()["filename"])
        scan_bytes = (CONVERT_DIR / r_scan.json()["filename"]).read_bytes()

        doc = pymupdf.open(stream=scan_bytes, filetype="pdf")
        doc.set_metadata({"title": "Keep Title", "author": "Keep Author", "subject": "Keep Subject"})
        doc.set_toc([[1, "Chapter One", 1]])
        widget = pymupdf.Widget()
        widget.field_name = "existing_field"
        widget.field_type = pymupdf.PDF_WIDGET_TYPE_TEXT
        widget.rect = pymupdf.Rect(50, 50, 200, 80)
        widget.field_value = "hello"
        doc.load_page(0).add_widget(widget)
        fixture_bytes = doc.tobytes(garbage=3, deflate=True)
        doc.close()

        r_sign1 = self.client.post(
            "/api/pdf/cert/sign",
            files={"file": ("fixture.pdf", fixture_bytes, "application/pdf")},
            data={"signer_name": "Signer One", "reason": "First", "output_name": "_ut_sign_1"},
        )
        self.assertTrue(r_sign1.json()["success"])
        self.created_files.append(r_sign1.json()["filename"])
        signed1 = (CONVERT_DIR / r_sign1.json()["filename"]).read_bytes()

        r_sign2 = self.client.post(
            "/api/pdf/cert/sign",
            files={"file": ("signed1.pdf", signed1, "application/pdf")},
            data={"signer_name": "Signer Two", "reason": "Second", "output_name": "_ut_sign_2"},
        )
        self.assertTrue(r_sign2.json()["success"])
        self.created_files.append(r_sign2.json()["filename"])
        signed2 = (CONVERT_DIR / r_sign2.json()["filename"]).read_bytes()
        self.assertTrue(signed2.startswith(signed1), "second signature must append incrementally")

        r_insp = self.client.post(
            "/api/pdf/inspect",
            files={"file": ("signed2.pdf", signed2, "application/pdf")},
        )
        self.assertEqual(r_insp.json()["title"], "Keep Title")
        self.assertEqual([t["title"] for t in r_insp.json()["toc"]], ["Chapter One"])

        r_forms = self.client.post(
            "/api/pdf/forms/inspect",
            files={"file": ("signed2.pdf", signed2, "application/pdf")},
        )
        self.assertIn("existing_field", [f["name"] for f in r_forms.json()["fields"]])

        r_sigs = self.client.post(
            "/api/pdf/cert/inspect",
            files={"file": ("signed2.pdf", signed2, "application/pdf")},
        )
        self.assertEqual(r_sigs.json()["count"], 2)
        self.assertEqual(
            [(s["signer"], s["intact"]) for s in r_sigs.json()["signatures"]],
            [("Signer One", True), ("Signer Two", True)],
        )

    def test_inspect_full_properties(self):
        import pymupdf

        doc = pymupdf.open()
        page = doc.new_page(width=400, height=600)
        page.insert_text((40, 80), "Inspector properties test", fontsize=12)
        doc.set_metadata({"title": "Prop Doc", "author": "QA", "creator": "FastMojoTest", "producer": "PyMuPDF"})
        widget = pymupdf.Widget()
        widget.field_name = "user_name"
        widget.field_type = pymupdf.PDF_WIDGET_TYPE_TEXT
        widget.rect = pymupdf.Rect(40, 120, 200, 150)
        widget.field_value = "Ada"
        page.add_widget(widget)
        doc.embfile_add("notes.txt", b"hello attachment")
        doc.add_ocg("Markup Layer")
        raw = doc.tobytes(garbage=3, deflate=True)
        doc.close()

        r = self.client.post(
            "/api/pdf/inspect",
            files={"file": ("props.pdf", raw, "application/pdf")},
        )
        self.assertEqual(r.status_code, 200)
        data = r.json()
        self.assertTrue(data["success"])
        self.assertTrue(data["pdf_version"].startswith("1."))
        self.assertEqual(data["creator"], "FastMojoTest")
        self.assertGreaterEqual(data["font_count"], 1)
        self.assertEqual(data["form_field_count"], 1)
        self.assertIn("Markup Layer", data["layers"])
        self.assertEqual([a["name"] for a in data["attachments"]], ["notes.txt"])
        self.assertEqual(data["attachments"][0]["size"], len(b"hello attachment"))
        self.assertTrue(data["permissions"]["print"])
        self.assertFalse(data["permissions"]["needs_password"])
        self.assertIn("label", data["pages"][0])

    def test_ocg_layer_toggle_and_attachment_extract(self):
        import base64
        import json as _json
        import pymupdf

        doc = pymupdf.open()
        page = doc.new_page(width=300, height=300)
        ocg = doc.add_ocg("SecretLayer", on=True)
        shape = page.new_shape()
        shape.draw_rect(pymupdf.Rect(40, 40, 260, 260))
        shape.finish(color=(1, 0, 0), fill=(1, 0, 0), oc=ocg)
        shape.commit()
        payload = b"embedded file contents 123"
        doc.embfile_add("data.txt", payload)
        raw = doc.tobytes(garbage=3, deflate=True)
        doc.close()

        # Render with layer shown vs hidden — PNG bytes must differ
        r_on = self.client.post(
            "/api/pdf/render-page",
            files={"file": ("layers.pdf", raw, "application/pdf")},
            data={"page_num": "1", "zoom": "1.0", "hidden_layers_json": "[]"},
        )
        r_off = self.client.post(
            "/api/pdf/render-page",
            files={"file": ("layers.pdf", raw, "application/pdf")},
            data={"page_num": "1", "zoom": "1.0", "hidden_layers_json": _json.dumps(["SecretLayer"])},
        )
        self.assertTrue(r_on.json()["success"])
        self.assertTrue(r_off.json()["success"])
        self.assertNotEqual(r_on.json()["image"], r_off.json()["image"])

        # Extract embedded attachment
        r_ext = self.client.post(
            "/api/pdf/attachment/extract",
            files={"file": ("layers.pdf", raw, "application/pdf")},
            data={"name": "data.txt"},
        )
        self.assertTrue(r_ext.json()["success"])
        self.assertEqual(r_ext.json()["name"], "data.txt")
        self.assertEqual(base64.b64decode(r_ext.json()["data_b64"]), payload)

    def test_lossless_merge_preserves_bookmarks_forms_attachments(self):
        import pymupdf

        # Build source A: 2 pages, bookmark on p2, form widget, attachment
        a = pymupdf.open()
        p1 = a.new_page(width=300, height=400)
        p1.insert_text((40, 60), "Doc A Page 1")
        w = pymupdf.Widget()
        w.field_name = "field_a"
        w.field_type = pymupdf.PDF_WIDGET_TYPE_TEXT
        w.rect = pymupdf.Rect(40, 100, 180, 125)
        w.field_value = "alpha"
        p1.add_widget(w)
        p2 = a.new_page(width=300, height=400)
        p2.insert_text((40, 60), "Doc A Page 2")
        a.set_toc([[1, "Section A2", 2]])
        a.embfile_add("a_note.txt", b"from A")
        raw_a = a.tobytes(garbage=3, deflate=True)
        a.close()

        # Build source B: 1 page, bookmark on p1, attachment with same name (collision test)
        b = pymupdf.open()
        bp1 = b.new_page(width=300, height=400)
        bp1.insert_text((40, 60), "Doc B Page 1")
        b.set_toc([[1, "Section B1", 1]])
        b.embfile_add("a_note.txt", b"from B")
        raw_b = b.tobytes(garbage=3, deflate=True)
        b.close()

        r = self.client.post(
            "/api/pdf/merge",
            files=[
                ("files", ("part_one.pdf", raw_a, "application/pdf")),
                ("files", ("part_two.pdf", raw_b, "application/pdf")),
            ],
            data={"output_name": "_ut_lossless_merged"},
        )
        self.assertEqual(r.status_code, 200)
        data = r.json()
        self.assertTrue(data["success"])
        self.assertEqual(data["pages"], 3)
        self.assertEqual(data["bookmarks_preserved"], 2)
        self.assertEqual(data["attachments_preserved"], 2)
        self.created_files.append(data["filename"])

        merged_bytes = (CONVERT_DIR / data["filename"]).read_bytes()
        r_insp = self.client.post(
            "/api/pdf/inspect",
            files={"file": ("merged.pdf", merged_bytes, "application/pdf")},
        )
        insp = r_insp.json()
        toc = [(t["level"], t["title"], t["page"]) for t in insp["toc"]]
        self.assertEqual(
            toc,
            [
                (1, "part_one", 1),
                (2, "Section A2", 2),
                (1, "part_two", 3),
                (2, "Section B1", 3),
            ],
        )
        self.assertEqual(insp["form_field_count"], 1)
        self.assertEqual(len(insp["attachments"]), 2)
        self.assertEqual(list(CONVERT_DIR.glob("*.pdf.tmp")), [])

    def test_xfdf_export_and_import_roundtrip(self):
        import xml.etree.ElementTree as ET
        import pymupdf

        src = pymupdf.open()
        p = src.new_page(width=400, height=500)
        p.insert_text((40, 80), "Review target line")
        annot = p.add_text_annot((60, 120), "Needs typo fix")
        annot.set_info(title="Reviewer", content="Needs typo fix")
        annot.update()
        src_bytes = src.tobytes(garbage=3, deflate=True)
        src.close()

        r_exp = self.client.post(
            "/api/pdf/xfdf/export",
            files={"file": ("review.pdf", src_bytes, "application/pdf")},
        )
        self.assertEqual(r_exp.status_code, 200)
        exp = r_exp.json()
        self.assertTrue(exp["success"])
        self.assertEqual(exp["count"], 1)
        self.assertIn("Needs typo fix", exp["xfdf"])
        ET.fromstring(exp["xfdf"])  # Must be valid XML

        # Import exported XFDF into a clean PDF
        blank = pymupdf.open()
        blank.new_page(width=400, height=500)
        blank_bytes = blank.tobytes()
        blank.close()

        r_imp = self.client.post(
            "/api/pdf/xfdf/import",
            files={"file": ("blank.pdf", blank_bytes, "application/pdf")},
            data={"xfdf_xml": exp["xfdf"], "output_name": "_ut_xfdf_imported"},
        )
        self.assertEqual(r_imp.status_code, 200)
        imp = r_imp.json()
        self.assertTrue(imp["success"])
        self.assertEqual(imp["imported"], 1)
        self.created_files.append(imp["filename"])

        # Re-export to confirm comment survived roundtrip
        imported_bytes = (CONVERT_DIR / imp["filename"]).read_bytes()
        r_check = self.client.post(
            "/api/pdf/xfdf/export",
            files={"file": ("imp.pdf", imported_bytes, "application/pdf")},
        )
        self.assertEqual(r_check.json()["count"], 1)
        self.assertIn("Needs typo fix", r_check.json()["xfdf"])

    def test_ocr_pre_cleanup_and_suspect_scoring(self):
        from PIL import Image
        from backend.services.pdf_studio import _flag_ocr_suspect_words, _preprocess_ocr_image

        noisy = Image.new("RGB", (120, 60), color=(210, 210, 210))
        cleaned = _preprocess_ocr_image(noisy, auto_rotate=True, denoise=True, binarize=True)
        self.assertEqual(cleaned.size, (120, 60))
        unique_vals = set(cleaned.convert("L").getdata())
        self.assertTrue(unique_vals.issubset({0, 255}))

        words = _flag_ocr_suspect_words("Invoice total 420 lO0k @@bad")
        suspects = [w["text"] for w in words if w["suspect"]]
        self.assertIn("lO0k", suspects)
        self.assertIn("@@bad", suspects)
        self.assertNotIn("Invoice", suspects)

    def test_preflight_a11y_and_xfa_audit(self):
        import pymupdf

        doc = pymupdf.open()
        p1 = doc.new_page(width=400, height=600)
        p1.insert_text((40, 80), "Preflight check text")
        doc.new_page(width=600, height=400)  # Mixed landscape orientation
        raw = doc.tobytes(garbage=3, deflate=True)
        doc.close()

        r = self.client.post(
            "/api/pdf/preflight",
            files={"file": ("check.pdf", raw, "application/pdf")},
        )
        self.assertEqual(r.status_code, 200)
        data = r.json()
        self.assertTrue(data["success"])
        self.assertEqual(data["page_count"], 2)
        self.assertFalse(data["a11y"]["tagged"])
        self.assertTrue(data["preflight"]["mixed_orientations"])
        self.assertFalse(data["xfa"]["detected"])
        categories = {i["category"] for i in data["issues"]}
        self.assertIn("a11y", categories)
        self.assertIn("print", categories)
