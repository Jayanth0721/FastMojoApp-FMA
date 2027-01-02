"""PDF Editor, Scan-to-PDF, Stamping, Annotation, and Offline OCR endpoints."""

import json
from typing import Optional
from fastapi import APIRouter, Depends, File, Form, HTTPException, Request, UploadFile
from starlette.datastructures import UploadFile as StarletteUploadFile

from backend.routers.fs_manager import _require_local
from backend.services.security import (
    MAX_PDF_FIELDS,
    MAX_PDF_MULTI_FILES,
    MAX_PDF_TEXT_FIELD_BYTES,
    MAX_PDF_UPLOAD_BYTES,
    read_uploads_bounded,
)
from backend.services.pdf_studio import (
    add_page_numbers_and_watermark,
    annotate_pdf_text,
    apply_page_cards,
    apply_pdf_form_ops,
    apply_pdf_markup,
    apply_pdf_standards,
    audit_pdf_preflight,
    compare_pdfs,
    compress_pdf,
    export_pdf_xfdf,
    extract_pdf_attachment,
    images_to_pdf,
    import_pdf_xfdf,
    inspect_pdf,
    inspect_pdf_forms,
    inspect_pdf_signatures,
    merge_pdfs,
    organize_pdf,
    render_pdf_page,
    render_pdf_thumbnails,
    run_guided_pdf_pipeline,
    run_ocr_on_file,
    search_pdf_text,
    sign_pdf_with_certificate,
    split_pdf_to_zip,
    stamp_image_or_signature,
    update_pdf_security_and_meta,
)

_SINGLE_FILE_FIELDS = frozenset({"file", "image", "file_a", "file_b", "pfx_file"})


async def _pdf_form_guard(request: Request) -> None:
    """Enforce Rust-parity multipart field caps before PDF handlers see the form."""
    content_type = (request.headers.get("content-type") or "").lower()
    if not (
        content_type.startswith("multipart/form-data")
        or content_type.startswith("application/x-www-form-urlencoded")
    ):
        return
    form = await request.form()
    field_names: set[str] = set()
    file_counts: dict[str, int] = {}
    for key, value in form.multi_items():
        if isinstance(value, StarletteUploadFile):
            file_counts[key] = file_counts.get(key, 0) + 1
            continue
        if key not in field_names:
            if len(field_names) >= MAX_PDF_FIELDS:
                raise HTTPException(
                    status_code=400,
                    detail=f"Too many form fields (max {MAX_PDF_FIELDS}).",
                )
            field_names.add(key)
        if isinstance(value, str) and len(value.encode("utf-8")) > MAX_PDF_TEXT_FIELD_BYTES:
            raise HTTPException(
                status_code=413,
                detail="Form field exceeds maximum allowed size.",
            )
    for key in _SINGLE_FILE_FIELDS:
        if file_counts.get(key, 0) > 1:
            raise HTTPException(
                status_code=400,
                detail=f"Duplicate '{key}' file field is not allowed.",
            )


def _require_local_dep(request: Request) -> None:
    _require_local(request)


router = APIRouter(dependencies=[Depends(_require_local_dep), Depends(_pdf_form_guard)])


async def _read_pdf_uploads(uploads: list[UploadFile]) -> list[bytes]:
    return await read_uploads_bounded(
        uploads,
        MAX_PDF_UPLOAD_BYTES,
        "PDF upload",
        max_files=MAX_PDF_MULTI_FILES,
    )


async def _read_pdf_upload(upload: UploadFile) -> bytes:
    return (await _read_pdf_uploads([upload]))[0]


@router.post("/api/pdf/inspect")
async def pdf_inspect_endpoint(
    file: UploadFile = File(...),
    password: str = Form(""),
) -> dict:
    try:
        content = await _read_pdf_upload(file)
        return inspect_pdf(content, password=password)
    except HTTPException:
        raise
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
        raw_files = await _read_pdf_uploads(files)
        entries = [(f.filename or f"image_{idx}.png", data) for idx, (f, data) in enumerate(zip(files, raw_files), 1)]
        return images_to_pdf(entries, scan_enhance=scan_enhance, page_size=page_size, output_name=output_name)
    except HTTPException:
        raise
    except Exception as exc:
        return {"success": False, "error": str(exc)}


@router.post("/api/pdf/merge")
async def pdf_merge_endpoint(
    files: list[UploadFile] = File(...),
    output_name: str = Form("Merged_Document"),
) -> dict:
    try:
        raw_files = await _read_pdf_uploads(files)
        entries = [(f.filename or f"doc_{idx}.pdf", data) for idx, (f, data) in enumerate(zip(files, raw_files), 1)]
        return merge_pdfs(entries, output_name=output_name)
    except HTTPException:
        raise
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
        content = await _read_pdf_upload(file)
        return organize_pdf(
            content,
            source_name=file.filename or "document.pdf",
            pages_spec=pages_spec,
            rotate_deg=rotate_deg,
            output_name=output_name,
        )
    except HTTPException:
        raise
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
        content = await _read_pdf_upload(file)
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
    except HTTPException:
        raise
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
        pair = await _read_pdf_uploads([file] + ([image] if image is not None else []))
        pdf_bytes = pair[0]
        img_bytes = pair[1] if image is not None else None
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
    except HTTPException:
        raise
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
        pdf_bytes = await _read_pdf_upload(file)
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
    except HTTPException:
        raise
    except Exception as exc:
        return {"success": False, "error": str(exc)}


@router.post("/api/pdf/ocr")
async def pdf_ocr_endpoint(
    file: UploadFile = File(...),
    output_format: str = Form("txt"),
    output_name: str = Form(""),
    pre_cleanup: bool = Form(False),
    binarize: bool = Form(False),
) -> dict:
    try:
        content = await _read_pdf_upload(file)
        return run_ocr_on_file(
            file.filename or "scan.png",
            content,
            output_format=output_format,
            output_name=output_name,
            pre_cleanup=pre_cleanup,
            binarize=binarize,
        )
    except HTTPException:
        raise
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
        content = await _read_pdf_upload(file)
        return apply_page_cards(
            content,
            source_name=file.filename or "document.pdf",
            cards_json=cards_json,
            password=password,
            output_name=output_name,
        )
    except HTTPException:
        raise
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
        content = await _read_pdf_upload(file)
        return apply_pdf_markup(
            content,
            source_name=file.filename or "document.pdf",
            items_json=items_json,
            password=password,
            output_name=output_name,
        )
    except HTTPException:
        raise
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
        content = await _read_pdf_upload(file)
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
    except HTTPException:
        raise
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
        content = await _read_pdf_upload(file)
        return split_pdf_to_zip(
            content,
            source_name=file.filename or "document.pdf",
            chunk_size=chunk_size,
            password=password,
            output_name=output_name,
        )
    except HTTPException:
        raise
    except Exception as exc:
        return {"success": False, "error": str(exc)}


@router.post("/api/pdf/render-page")
async def pdf_render_page_endpoint(
    file: UploadFile = File(...),
    page_num: int = Form(1),
    zoom: float = Form(1.4),
    password: str = Form(""),
    hidden_layers_json: str = Form("[]"),
) -> dict:
    try:
        content = await _read_pdf_upload(file)
        try:
            hidden_layers = json.loads(hidden_layers_json or "[]")
            if not isinstance(hidden_layers, list):
                hidden_layers = []
        except Exception:
            hidden_layers = []
        return render_pdf_page(
            content,
            page_num=page_num,
            zoom=zoom,
            password=password,
            hidden_layers=hidden_layers,
        )
    except HTTPException:
        raise
    except Exception as exc:
        return {"success": False, "error": str(exc)}


@router.post("/api/pdf/attachment/extract")
async def pdf_extract_attachment_endpoint(
    file: UploadFile = File(...),
    name: str = Form(...),
    password: str = Form(""),
) -> dict:
    try:
        content = await _read_pdf_upload(file)
        return extract_pdf_attachment(content, name=name, password=password)
    except HTTPException:
        raise
    except Exception as exc:
        return {"success": False, "error": str(exc)}


@router.post("/api/pdf/xfdf/export")
async def pdf_xfdf_export_endpoint(
    file: UploadFile = File(...),
    password: str = Form(""),
) -> dict:
    try:
        content = await _read_pdf_upload(file)
        return export_pdf_xfdf(content, password=password)
    except HTTPException:
        raise
    except Exception as exc:
        return {"success": False, "error": str(exc)}


@router.post("/api/pdf/xfdf/import")
async def pdf_xfdf_import_endpoint(
    file: UploadFile = File(...),
    xfdf_xml: str = Form(...),
    output_name: str = Form("Annotated_XFDF"),
    password: str = Form(""),
) -> dict:
    try:
        content = await _read_pdf_upload(file)
        return import_pdf_xfdf(content, xfdf_xml=xfdf_xml, output_name=output_name, password=password)
    except HTTPException:
        raise
    except Exception as exc:
        return {"success": False, "error": str(exc)}


@router.post("/api/pdf/preflight")
async def pdf_preflight_endpoint(
    file: UploadFile = File(...),
    password: str = Form(""),
) -> dict:
    try:
        content = await _read_pdf_upload(file)
        return audit_pdf_preflight(content, password=password)
    except HTTPException:
        raise
    except Exception as exc:
        return {"success": False, "error": str(exc)}


@router.post("/api/pdf/thumbnails")
async def pdf_thumbnails_endpoint(
    file: UploadFile = File(...),
    max_pages: int = Form(40),
    password: str = Form(""),
) -> dict:
    try:
        content = await _read_pdf_upload(file)
        return render_pdf_thumbnails(content, max_pages=max_pages, password=password)
    except HTTPException:
        raise
    except Exception as exc:
        return {"success": False, "error": str(exc)}


@router.post("/api/pdf/search")
async def pdf_search_endpoint(
    file: UploadFile = File(...),
    query: str = Form(""),
    password: str = Form(""),
) -> dict:
    try:
        content = await _read_pdf_upload(file)
        return search_pdf_text(content, query=query, password=password)
    except HTTPException:
        raise
    except Exception as exc:
        return {"success": False, "error": str(exc)}


@router.post("/api/pdf/compress")
async def pdf_compress_endpoint(
    file: UploadFile = File(...),
    password: str = Form(""),
    output_name: str = Form(""),
    preset: str = Form("balanced"),
    target_size_kb: Optional[int] = Form(None),
) -> dict:
    try:
        content = await _read_pdf_upload(file)
        return compress_pdf(
            content,
            source_name=file.filename or "document.pdf",
            password=password,
            output_name=output_name,
            preset=preset,
            target_size_kb=target_size_kb,
        )
    except HTTPException:
        raise
    except Exception as exc:
        return {"success": False, "error": str(exc)}


@router.post("/api/pdf/compare")
async def pdf_compare_endpoint(
    file_a: UploadFile = File(...),
    file_b: UploadFile = File(...),
    password_a: str = Form(""),
    password_b: str = Form(""),
) -> dict:
    try:
        bytes_a, bytes_b = await _read_pdf_uploads([file_a, file_b])
        return compare_pdfs(
            bytes_a,
            bytes_b,
            left_name=file_a.filename or "Document_A.pdf",
            right_name=file_b.filename or "Document_B.pdf",
            password_left=password_a,
            password_right=password_b,
        )
    except HTTPException:
        raise
    except Exception as exc:
        return {"success": False, "error": str(exc)}


@router.post("/api/pdf/forms/inspect")
async def pdf_forms_inspect_endpoint(
    file: UploadFile = File(...),
    password: str = Form(""),
) -> dict:
    try:
        content = await _read_pdf_upload(file)
        return inspect_pdf_forms(content, password=password)
    except HTTPException:
        raise
    except Exception as exc:
        return {"success": False, "error": str(exc)}


@router.post("/api/pdf/forms/apply")
async def pdf_forms_apply_endpoint(
    file: UploadFile = File(...),
    fill_values_json: str = Form("{}"),
    new_fields_json: str = Form("[]"),
    flatten: bool = Form(False),
    password: str = Form(""),
    output_name: str = Form(""),
) -> dict:
    try:
        content = await _read_pdf_upload(file)
        return apply_pdf_form_ops(
            content,
            source_name=file.filename or "document.pdf",
            fill_values_json=fill_values_json,
            new_fields_json=new_fields_json,
            flatten=flatten,
            password=password,
            output_name=output_name,
        )
    except HTTPException:
        raise
    except Exception as exc:
        return {"success": False, "error": str(exc)}


@router.post("/api/pdf/cert/sign")
async def pdf_cert_sign_endpoint(
    file: UploadFile = File(...),
    pfx_file: Optional[UploadFile] = File(None),
    pfx_password: str = Form(""),
    signer_name: str = Form("FastMojo Signer"),
    reason: str = Form("Approved"),
    location: str = Form("Local Device"),
    page_num: int = Form(1),
    x_pct: float = Form(60.0),
    y_pct: float = Form(80.0),
    password: str = Form(""),
    output_name: str = Form(""),
) -> dict:
    try:
        pair = await _read_pdf_uploads([file] + ([pfx_file] if pfx_file is not None else []))
        content = pair[0]
        pfx_bytes = pair[1] if pfx_file is not None else None
        return sign_pdf_with_certificate(
            content,
            source_name=file.filename or "document.pdf",
            pfx_bytes=pfx_bytes,
            pfx_password=pfx_password,
            signer_name=signer_name,
            reason=reason,
            location=location,
            page_num=page_num,
            x_pct=x_pct,
            y_pct=y_pct,
            password=password,
            output_name=output_name,
        )
    except HTTPException:
        raise
    except Exception as exc:
        return {"success": False, "error": str(exc)}


@router.post("/api/pdf/cert/inspect")
async def pdf_cert_inspect_endpoint(
    file: UploadFile = File(...),
    password: str = Form(""),
) -> dict:
    try:
        content = await _read_pdf_upload(file)
        return inspect_pdf_signatures(content, password=password)
    except HTTPException:
        raise
    except Exception as exc:
        return {"success": False, "error": str(exc)}


@router.post("/api/pdf/standards")
async def pdf_standards_endpoint(
    file: UploadFile = File(...),
    fix_issues: bool = Form(True),
    password: str = Form(""),
    output_name: str = Form(""),
) -> dict:
    try:
        content = await _read_pdf_upload(file)
        return apply_pdf_standards(
            content,
            source_name=file.filename or "document.pdf",
            fix_issues=fix_issues,
            password=password,
            output_name=output_name,
        )
    except HTTPException:
        raise
    except Exception as exc:
        return {"success": False, "error": str(exc)}


@router.post("/api/pdf/guided-pipeline")
async def pdf_guided_pipeline_endpoint(
    file: UploadFile = File(...),
    steps_json: str = Form(...),
    password: str = Form(""),
    output_name: str = Form(""),
) -> dict:
    try:
        content = await _read_pdf_upload(file)
        return run_guided_pdf_pipeline(
            content,
            source_name=file.filename or "document.pdf",
            steps_json=steps_json,
            password=password,
            output_name=output_name,
        )
    except HTTPException:
        raise
    except Exception as exc:
        return {"success": False, "error": str(exc)}
