"""PDF Editor, Scan-to-PDF, Stamping, Annotation, and Offline OCR endpoints."""

from typing import Optional
from fastapi import APIRouter, File, Form, UploadFile

from backend.services.pdf_studio import (
    add_page_numbers_and_watermark,
    annotate_pdf_text,
    apply_page_cards,
    apply_pdf_markup,
    images_to_pdf,
    inspect_pdf,
    merge_pdfs,
    organize_pdf,
    run_ocr_on_file,
    split_pdf_to_zip,
    stamp_image_or_signature,
    update_pdf_security_and_meta,
)

router = APIRouter()


@router.post("/api/pdf/inspect")
async def pdf_inspect_endpoint(
    file: UploadFile = File(...),
    password: str = Form(""),
) -> dict:
    try:
        content = await file.read()
        return inspect_pdf(content, password=password)
    except Exception as exc:
        return {"success": False, "error": str(exc)}


@router.post("/api/pdf/images-to-pdf")
async def pdf_images_to_pdf_endpoint(
    files: list[UploadFile] = File(...),
    scan_enhance: bool = Form(False),
    page_size: str = Form("a4"),
    output_name: str = Form("Scanned_Document"),
) -> dict:
    try:
        entries = [(f.filename or f"image_{idx}.png", await f.read()) for idx, f in enumerate(files, 1)]
        return images_to_pdf(entries, scan_enhance=scan_enhance, page_size=page_size, output_name=output_name)
    except Exception as exc:
        return {"success": False, "error": str(exc)}


@router.post("/api/pdf/merge")
async def pdf_merge_endpoint(
    files: list[UploadFile] = File(...),
    output_name: str = Form("Merged_Document"),
) -> dict:
    try:
        entries = [(f.filename or f"doc_{idx}.pdf", await f.read()) for idx, f in enumerate(files, 1)]
        return merge_pdfs(entries, output_name=output_name)
    except Exception as exc:
        return {"success": False, "error": str(exc)}


@router.post("/api/pdf/organize")
async def pdf_organize_endpoint(
    file: UploadFile = File(...),
    pages_spec: str = Form(""),
    rotate_deg: int = Form(0),
    output_name: str = Form(""),
) -> dict:
    try:
        content = await file.read()
        return organize_pdf(
            content,
            source_name=file.filename or "document.pdf",
            pages_spec=pages_spec,
            rotate_deg=rotate_deg,
            output_name=output_name,
        )
    except Exception as exc:
        return {"success": False, "error": str(exc)}


@router.post("/api/pdf/page-numbers")
async def pdf_page_numbers_endpoint(
    file: UploadFile = File(...),
    position: str = Form("bottom-center"),
    template: str = Form("Page {n} of {total}"),
    start_num: int = Form(1),
    font_size: int = Form(10),
    watermark: str = Form(""),
    output_name: str = Form(""),
) -> dict:
    try:
        content = await file.read()
        return add_page_numbers_and_watermark(
            content,
            source_name=file.filename or "document.pdf",
            position=position,
            template=template,
            start_num=start_num,
            font_size=font_size,
            watermark=watermark,
            output_name=output_name,
        )
    except Exception as exc:
        return {"success": False, "error": str(exc)}


@router.post("/api/pdf/stamp-image")
async def pdf_stamp_image_endpoint(
    file: UploadFile = File(...),
    image: Optional[UploadFile] = File(None),
    signature_data_url: Optional[str] = Form(None),
    page_spec: str = Form("last"),
    x_pct: float = Form(65.0),
    y_pct: float = Form(78.0),
    width_pct: float = Form(24.0),
    caption: str = Form(""),
    remove_white_bg: bool = Form(True),
    output_name: str = Form(""),
) -> dict:
    try:
        pdf_bytes = await file.read()
        img_bytes = await image.read() if image is not None else None
        return stamp_image_or_signature(
            pdf_bytes,
            source_name=file.filename or "document.pdf",
            image_bytes=img_bytes,
            signature_data_url=signature_data_url,
            page_spec=page_spec,
            x_pct=x_pct,
            y_pct=y_pct,
            width_pct=width_pct,
            caption=caption,
            remove_white_bg=remove_white_bg,
            output_name=output_name,
        )
    except Exception as exc:
        return {"success": False, "error": str(exc)}


@router.post("/api/pdf/annotate-text")
async def pdf_annotate_text_endpoint(
    file: UploadFile = File(...),
    page_num: int = Form(1),
    text: str = Form(...),
    x_pct: float = Form(12.0),
    y_pct: float = Form(15.0),
    font_size: int = Form(12),
    color_hex: str = Form("#111827"),
    whiteout_bg: bool = Form(False),
    output_name: str = Form(""),
) -> dict:
    try:
        pdf_bytes = await file.read()
        return annotate_pdf_text(
            pdf_bytes,
            source_name=file.filename or "document.pdf",
            page_num=page_num,
            text=text,
            x_pct=x_pct,
            y_pct=y_pct,
            font_size=font_size,
            color_hex=color_hex,
            whiteout_bg=whiteout_bg,
            output_name=output_name,
        )
    except Exception as exc:
        return {"success": False, "error": str(exc)}


@router.post("/api/pdf/ocr")
async def pdf_ocr_endpoint(
    file: UploadFile = File(...),
    output_format: str = Form("txt"),
    output_name: str = Form(""),
) -> dict:
    try:
        content = await file.read()
        return run_ocr_on_file(
            file.filename or "scan.png",
            content,
            output_format=output_format,
            output_name=output_name,
        )
    except Exception as exc:
        return {"success": False, "error": str(exc)}


@router.post("/api/pdf/apply-cards")
async def pdf_apply_cards_endpoint(
    file: UploadFile = File(...),
    cards_json: str = Form(...),
    password: str = Form(""),
    output_name: str = Form(""),
) -> dict:
    try:
        content = await file.read()
        return apply_page_cards(
            content,
            source_name=file.filename or "document.pdf",
            cards_json=cards_json,
            password=password,
            output_name=output_name,
        )
    except Exception as exc:
        return {"success": False, "error": str(exc)}


@router.post("/api/pdf/markup")
async def pdf_markup_endpoint(
    file: UploadFile = File(...),
    items_json: str = Form(...),
    password: str = Form(""),
    output_name: str = Form(""),
) -> dict:
    try:
        content = await file.read()
        return apply_pdf_markup(
            content,
            source_name=file.filename or "document.pdf",
            items_json=items_json,
            password=password,
            output_name=output_name,
        )
    except Exception as exc:
        return {"success": False, "error": str(exc)}


@router.post("/api/pdf/security-meta")
async def pdf_security_meta_endpoint(
    file: UploadFile = File(...),
    title: str = Form(""),
    author: str = Form(""),
    subject: str = Form(""),
    current_password: str = Form(""),
    new_password: str = Form(""),
    remove_password: bool = Form(False),
    clean_rewrite: bool = Form(False),
    output_name: str = Form(""),
) -> dict:
    try:
        content = await file.read()
        return update_pdf_security_and_meta(
            content,
            source_name=file.filename or "document.pdf",
            title=title,
            author=author,
            subject=subject,
            current_password=current_password,
            new_password=new_password,
            remove_password=remove_password,
            clean_rewrite=clean_rewrite,
            output_name=output_name,
        )
    except Exception as exc:
        return {"success": False, "error": str(exc)}


@router.post("/api/pdf/split-zip")
async def pdf_split_zip_endpoint(
    file: UploadFile = File(...),
    chunk_size: int = Form(1),
    password: str = Form(""),
    output_name: str = Form(""),
) -> dict:
    try:
        content = await file.read()
        return split_pdf_to_zip(
            content,
            source_name=file.filename or "document.pdf",
            chunk_size=chunk_size,
            password=password,
            output_name=output_name,
        )
    except Exception as exc:
        return {"success": False, "error": str(exc)}
