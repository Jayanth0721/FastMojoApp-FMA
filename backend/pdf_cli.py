"""Headless CLI and JSON automation schema for FastMojo PDF Studio."""

from __future__ import annotations

import argparse
import json
import shutil
import sys
from pathlib import Path
from typing import Any

from backend.config import CONVERT_DIR, safe_resolve
from backend.services.pdf_studio import (
    apply_pdf_standards,
    compress_pdf,
    inspect_pdf,
    merge_pdfs,
    run_guided_pdf_pipeline,
    run_ocr_on_file,
    split_pdf_to_zip,
)

CLI_SCHEMA: dict[str, Any] = {
    "$schema": "https://json-schema.org/draft/2020-12/schema",
    "title": "FastMojo PDF Studio Headless CLI",
    "version": "1.0.0",
    "entrypoint": "python -m backend.pdf_cli",
    "commands": {
        "schema": {
            "description": "Emit the machine-readable JSON automation schema for all CLI subcommands.",
            "args": {},
        },
        "inspect": {
            "description": "Inspect PDF metadata, page dimensions, encryption status, and Table of Contents.",
            "args": {"file": "string (path)", "password": "string (optional)"},
        },
        "compress": {
            "description": "Optimize and compress a PDF using PyMuPDF garbage-collected stream rewrite.",
            "args": {"file": "string (path)", "out": "string (optional path)", "password": "string (optional)"},
        },
        "merge": {
            "description": "Merge multiple PDF files in order.",
            "args": {"files": "array[string] (paths)", "out": "string (optional path)"},
        },
        "split": {
            "description": "Split a PDF into chunk PDFs packaged as a ZIP archive.",
            "args": {"file": "string (path)", "chunk": "integer >= 1", "out": "string (optional path)", "password": "string (optional)"},
        },
        "standards": {
            "description": "Audit PDF/A readiness and optionally sanitize/inject PDF/A-1b XMP metadata.",
            "args": {"file": "string (path)", "fix": "boolean", "out": "string (optional path)", "password": "string (optional)"},
        },
        "ocr": {
            "description": "Extract text via offline OCR / native PDF text layer to TXT, DOCX, or PDF.",
            "args": {"file": "string (path)", "format": "txt|docx|pdf", "out": "string (optional path)"},
        },
        "guided-pipeline": {
            "description": "Run a multi-step JSON action pipeline (stamp, page_numbers, standards, compress, encrypt).",
            "args": {"file": "string (path)", "steps_json": "JSON array string", "out": "string (optional path)", "password": "string (optional)"},
        },
        "batch": {
            "description": "Execute a JSON file containing an array of {op, ...} automation tasks.",
            "args": {"manifest": "string (path to JSON file)"},
        },
    },
}


def _copy_output_if_requested(result: dict[str, Any], out_path: str | None) -> dict[str, Any]:
    filename = result.get("filename")
    if filename:
        src = safe_resolve(CONVERT_DIR, str(filename))
        if out_path:
            dest = Path(out_path).expanduser().resolve()
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(src, dest)
            result["output_path"] = str(dest)
        else:
            result["output_path"] = str(src)
    return result


def _run_batch_item(item: dict[str, Any]) -> dict[str, Any]:
    op = str(item.get("op", "")).strip().lower()
    password = str(item.get("password", "") or "")
    out_path = item.get("out")

    if op == "inspect":
        src = Path(item["file"]).expanduser().resolve()
        return inspect_pdf(src.read_bytes(), password=password)
    if op == "compress":
        src = Path(item["file"]).expanduser().resolve()
        res = compress_pdf(src.read_bytes(), src.name, password=password, output_name=Path(out_path).stem if out_path else "")
        return _copy_output_if_requested(res, out_path)
    if op == "merge":
        entries = [(Path(p).name, Path(p).expanduser().resolve().read_bytes()) for p in item.get("files", [])]
        res = merge_pdfs(entries, output_name=Path(out_path).stem if out_path else "Merged_Document")
        return _copy_output_if_requested(res, out_path)
    if op == "split":
        src = Path(item["file"]).expanduser().resolve()
        res = split_pdf_to_zip(src.read_bytes(), src.name, chunk_size=int(item.get("chunk", 1)), password=password, output_name=Path(out_path).stem if out_path else "")
        return _copy_output_if_requested(res, out_path)
    if op == "standards":
        src = Path(item["file"]).expanduser().resolve()
        res = apply_pdf_standards(src.read_bytes(), src.name, fix_issues=bool(item.get("fix", True)), password=password, output_name=Path(out_path).stem if out_path else "")
        return _copy_output_if_requested(res, out_path)
    if op == "ocr":
        src = Path(item["file"]).expanduser().resolve()
        res = run_ocr_on_file(src.name, src.read_bytes(), output_format=str(item.get("format", "txt")), output_name=Path(out_path).stem if out_path else "")
        return _copy_output_if_requested(res, out_path)
    if op == "guided-pipeline":
        src = Path(item["file"]).expanduser().resolve()
        steps = item.get("steps", [])
        steps_str = json.dumps(steps) if not isinstance(steps, str) else steps
        res = run_guided_pdf_pipeline(src.read_bytes(), src.name, steps_json=steps_str, password=password, output_name=Path(out_path).stem if out_path else "")
        return _copy_output_if_requested(res, out_path)
    raise ValueError(f"Unsupported batch operation: {op}")


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(prog="python -m backend.pdf_cli", description="FastMojo PDF Studio Headless CLI")
    sub = parser.add_subparsers(dest="command", required=True)

    sub.add_parser("schema", help="Print JSON automation schema")

    p_inspect = sub.add_parser("inspect", help="Inspect PDF metadata and ToC")
    p_inspect.add_argument("file", help="Path to PDF file")
    p_inspect.add_argument("--password", default="", help="Optional PDF password")

    p_compress = sub.add_parser("compress", help="Compress PDF")
    p_compress.add_argument("file", help="Path to PDF file")
    p_compress.add_argument("-o", "--out", default=None, help="Output PDF path")
    p_compress.add_argument("--password", default="", help="Optional PDF password")

    p_merge = sub.add_parser("merge", help="Merge multiple PDFs")
    p_merge.add_argument("files", nargs="+", help="Input PDF files")
    p_merge.add_argument("-o", "--out", default=None, help="Output PDF path")

    p_split = sub.add_parser("split", help="Split PDF into ZIP archive")
    p_split.add_argument("file", help="Path to PDF file")
    p_split.add_argument("--chunk", type=int, default=1, help="Pages per split PDF")
    p_split.add_argument("-o", "--out", default=None, help="Output ZIP path")
    p_split.add_argument("--password", default="", help="Optional PDF password")

    p_std = sub.add_parser("standards", help="Audit or fix PDF/A standards")
    p_std.add_argument("file", help="Path to PDF file")
    p_std.add_argument("--no-fix", action="store_true", help="Audit only without modifying")
    p_std.add_argument("-o", "--out", default=None, help="Output PDF path")
    p_std.add_argument("--password", default="", help="Optional PDF password")

    p_ocr = sub.add_parser("ocr", help="Run offline OCR on PDF or image")
    p_ocr.add_argument("file", help="Path to PDF or image file")
    p_ocr.add_argument("--format", default="txt", choices=["txt", "docx", "pdf"], help="Output format")
    p_ocr.add_argument("-o", "--out", default=None, help="Output file path")

    p_pipe = sub.add_parser("guided-pipeline", help="Run multi-step guided PDF pipeline")
    p_pipe.add_argument("file", help="Path to PDF file")
    p_pipe.add_argument("--steps-json", required=True, help="JSON array of pipeline steps")
    p_pipe.add_argument("-o", "--out", default=None, help="Output PDF path")
    p_pipe.add_argument("--password", default="", help="Optional PDF password")

    p_batch = sub.add_parser("batch", help="Run a JSON manifest of PDF operations")
    p_batch.add_argument("manifest", help="Path to JSON batch manifest")

    return parser


def main(argv: list[str] | None = None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)

    try:
        if args.command == "schema":
            print(json.dumps(CLI_SCHEMA, indent=2))
            return 0

        if args.command == "batch":
            manifest_path = Path(args.manifest).expanduser().resolve()
            tasks = json.loads(manifest_path.read_text(encoding="utf-8"))
            if not isinstance(tasks, list):
                raise ValueError("Batch manifest must be a JSON array of operations.")
            results = [_run_batch_item(task) for task in tasks]
            print(json.dumps({"success": True, "count": len(results), "results": results}, indent=2))
            return 0

        item: dict[str, Any] = {"op": args.command}
        if hasattr(args, "file"):
            item["file"] = args.file
        if hasattr(args, "files"):
            item["files"] = args.files
        if hasattr(args, "out"):
            item["out"] = args.out
        if hasattr(args, "password"):
            item["password"] = args.password
        if hasattr(args, "chunk"):
            item["chunk"] = args.chunk
        if hasattr(args, "no_fix"):
            item["fix"] = not args.no_fix
        if hasattr(args, "format"):
            item["format"] = args.format
        if hasattr(args, "steps_json"):
            item["steps"] = args.steps_json

        result = _run_batch_item(item)
        print(json.dumps(result, indent=2))
        return 0
    except Exception as exc:
        print(json.dumps({"success": False, "error": str(exc)}), file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
