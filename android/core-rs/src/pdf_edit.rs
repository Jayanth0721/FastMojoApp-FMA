//! Pure-Rust PDF Studio structural editing, redaction, AES-256 encryption, AcroForms,
//! ISO 32000 ECDSA-P256 `/ByteRange` signing/verification, PDF/A standards cleanup, and
//! guided pipeline endpoints (zero `openssl` / `native-tls` / `cc`).

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::extract::{Multipart, State};
use axum::response::{IntoResponse, Response};
use axum::Json;
use base64::engine::general_purpose::STANDARD as BASE64_STD;
use base64::Engine;
use flate2::write::ZlibEncoder;
use flate2::Compression;
use lopdf::content::{Content, Operation};
use lopdf::encryption::crypt_filters::{Aes256CryptFilter, CryptFilter};
use lopdf::encryption::{EncryptionState, EncryptionVersion, Permissions};
use lopdf::{dictionary, Dictionary, Document, Object, ObjectId, Stream, StringFormat};
use p256::ecdsa::signature::hazmat::{PrehashSigner, PrehashVerifier};
use p256::ecdsa::{Signature, SigningKey, VerifyingKey};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::convert_docs_media::decode_image_bounded;
use crate::pdf_core::{
    cap_image_dim, parse_hex_color, parse_pdf_multipart, pdf_err_json, pdf_escape_literal,
    pdf_state_ctx, run_ocr_core, safe_output_path, safe_source_stem, PdfTempGuard,
};
use crate::system::AppState;

const SIG_MAGIC: &[u8] = b"FMSIG1\0";
const SIG_CONTENTS_HEX_LEN: usize = 2048; // 1024 raw bytes inside `<...>`
const MAX_MARKUP_ITEMS: usize = 500;
const MAX_CARDS_COUNT: usize = 500;
const MAX_NEW_FORM_FIELDS: usize = 64;
const MAX_PIPELINE_STEPS: usize = 32;
const MAX_STAMP_DIM: u32 = 4_096;
const MAX_REDACT_FORM_DEPTH: u8 = 4;
const MAX_DECOMPRESSED_STREAM_BYTES: u64 = 64 * 1024 * 1024; // 64 MiB

static PIPE_OCR_SEQ: AtomicU64 = AtomicU64::new(1);

fn load_doc(pdf_bytes: &[u8], password: &str) -> Result<Document, String> {
    if !password.is_empty() {
        return Document::load_mem_with_password(pdf_bytes, password)
            .map_err(|e| format!("Failed opening encrypted PDF: {e}"));
    }
    let doc = Document::load_mem(pdf_bytes).map_err(|e| format!("Invalid or corrupt PDF: {e}"))?;
    if doc.is_encrypted() {
        return Document::load_mem_with_password(pdf_bytes, "").map_err(|_| {
            "PDF is password-protected. Provide the current password to open or edit it."
                .to_string()
        });
    }
    Ok(doc)
}

fn save_doc_bytes(doc: &mut Document, compress: bool) -> Result<Vec<u8>, String> {
    if compress {
        doc.prune_objects();
        doc.compress();
    }
    let mut out = Vec::new();
    doc.save_to(&mut out)
        .map_err(|e| format!("Failed serializing PDF: {e}"))?;
    Ok(out)
}

fn parse_page_spec(spec: &str, total_pages: usize, ordered: bool) -> Vec<usize> {
    if total_pages == 0 {
        return Vec::new();
    }
    let cleaned = spec.trim().to_ascii_lowercase();
    if cleaned.is_empty() || cleaned == "all" {
        return (0..total_pages).collect();
    }
    if cleaned == "last" {
        return vec![total_pages - 1];
    }
    if cleaned == "first" {
        return vec![0];
    }

    let mut indices = Vec::new();
    for part in cleaned.split(',') {
        let token = part.trim();
        if token.is_empty() {
            continue;
        }
        if let Some((a, b)) = token.split_once('-') {
            let (Ok(mut start), Ok(mut end)) = (a.trim().parse::<i64>(), b.trim().parse::<i64>())
            else {
                continue;
            };
            start = start.max(1);
            end = end.min(total_pages as i64);
            if start <= end {
                for p in start..=end {
                    if p >= 1 && (p as usize) <= total_pages {
                        indices.push((p - 1) as usize);
                    }
                }
            } else {
                start = start.min(total_pages as i64);
                end = end.max(1);
                let mut p = start;
                while p >= end {
                    indices.push((p - 1) as usize);
                    p -= 1;
                }
            }
        } else if let Ok(p) = token.parse::<usize>() {
            if p >= 1 && p <= total_pages {
                indices.push(p - 1);
            }
        }
    }

    if !ordered {
        indices.sort_unstable();
        indices.dedup();
        return indices;
    }
    if indices.is_empty() {
        (0..total_pages).collect()
    } else {
        indices
    }
}

fn page_mediabox(doc: &Document, page_id: ObjectId) -> (f64, f64, f64, f64) {
    let mut cur = Some(page_id);
    while let Some(id) = cur {
        if let Ok(dict) = doc.get_dictionary(id) {
            if let Ok(mb) = dict.get(b"MediaBox").and_then(|o| resolve_obj(doc, o).as_array()) {
                if mb.len() == 4 {
                    let x0 = obj_f64(&mb[0]).unwrap_or(0.0);
                    let y0 = obj_f64(&mb[1]).unwrap_or(0.0);
                    let x1 = obj_f64(&mb[2]).unwrap_or(612.0);
                    let y1 = obj_f64(&mb[3]).unwrap_or(792.0);
                    return (x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1));
                }
            }
            cur = dict.get(b"Parent").and_then(|o| o.as_reference()).ok();
        } else {
            break;
        }
    }
    (0.0, 0.0, 612.0, 792.0)
}

fn inherited_cropbox(doc: &Document, page_id: ObjectId) -> Option<(f64, f64, f64, f64)> {
    let mut cur = Some(page_id);
    while let Some(id) = cur {
        if let Ok(dict) = doc.get_dictionary(id) {
            if let Ok(cb) = dict.get(b"CropBox").and_then(|o| resolve_obj(doc, o).as_array()) {
                if cb.len() == 4 {
                    let x0 = obj_f64(&cb[0]).unwrap_or(0.0);
                    let y0 = obj_f64(&cb[1]).unwrap_or(0.0);
                    let x1 = obj_f64(&cb[2]).unwrap_or(612.0);
                    let y1 = obj_f64(&cb[3]).unwrap_or(792.0);
                    return Some((x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)));
                }
            }
            cur = dict.get(b"Parent").and_then(|o| o.as_reference()).ok();
        } else {
            break;
        }
    }
    None
}

fn page_crop_or_mediabox(doc: &Document, page_id: ObjectId) -> (f64, f64, f64, f64) {
    inherited_cropbox(doc, page_id).unwrap_or_else(|| page_mediabox(doc, page_id))
}

fn page_rotation(doc: &Document, page_id: ObjectId) -> i64 {
    let mut cur = Some(page_id);
    while let Some(id) = cur {
        if let Ok(dict) = doc.get_dictionary(id) {
            if let Ok(rot) = dict.get(b"Rotate").and_then(|o| o.as_i64()) {
                return rot.rem_euclid(360);
            }
            cur = dict.get(b"Parent").and_then(|o| o.as_reference()).ok();
        } else {
            break;
        }
    }
    0
}

fn inherited_resources_dict(doc: &Document, page_id: ObjectId) -> Dictionary {
    let mut cur = Some(page_id);
    while let Some(id) = cur {
        if let Ok(dict) = doc.get_dictionary(id) {
            if let Ok(res_obj) = dict.get(b"Resources") {
                if let Ok(res_d) = resolve_obj(doc, res_obj).as_dict() {
                    return res_d.clone();
                }
            }
            cur = dict.get(b"Parent").and_then(|o| o.as_reference()).ok();
        } else {
            break;
        }
    }
    Dictionary::new()
}

/// Converts a top-down percentage rect on a displayed (rotated/cropped) page into
/// unrotated PDF user-space coordinates `[ux0, uy0, ux1, uy1]`.
fn display_pct_to_user_rect(
    doc: &Document,
    page_id: ObjectId,
    x_pct: f64,
    y_pct: f64,
    w_pct: f64,
    h_pct: f64,
) -> (f64, f64, f64, f64) {
    let (bx0, by0, bx1, by1) = page_crop_or_mediabox(doc, page_id);
    let bw = (bx1 - bx0).max(1.0);
    let bh = (by1 - by0).max(1.0);
    let rot = page_rotation(doc, page_id);
    let (dw, dh) = if rot == 90 || rot == 270 {
        (bh, bw)
    } else {
        (bw, bh)
    };
    let dx0 = (x_pct / 100.0) * dw;
    let dx1 = ((x_pct + w_pct) / 100.0) * dw;
    let dy1 = dh - (y_pct / 100.0) * dh;
    let dy0 = dh - ((y_pct + h_pct) / 100.0) * dh;

    let inv = |dx: f64, dy: f64| -> (f64, f64) {
        match rot {
            90 => (bx0 + (bw - dy), by0 + dx),
            180 => (bx0 + (bw - dx), by0 + (bh - dy)),
            270 => (bx0 + dy, by0 + (bh - dx)),
            _ => (bx0 + dx, by0 + dy),
        }
    };
    let corners = [inv(dx0, dy0), inv(dx1, dy0), inv(dx0, dy1), inv(dx1, dy1)];
    let mut ux0 = f64::INFINITY;
    let mut uy0 = f64::INFINITY;
    let mut ux1 = f64::NEG_INFINITY;
    let mut uy1 = f64::NEG_INFINITY;
    for (cx, cy) in corners {
        ux0 = ux0.min(cx);
        ux1 = ux1.max(cx);
        uy0 = uy0.min(cy);
        uy1 = uy1.max(cy);
    }
    (ux0, uy0, ux1, uy1)
}

fn page_size(doc: &Document, page_id: ObjectId) -> (f64, f64) {
    let (x0, y0, x1, y1) = page_mediabox(doc, page_id);
    ((x1 - x0).max(1.0), (y1 - y0).max(1.0))
}

fn obj_f64(obj: &Object) -> Option<f64> {
    match obj {
        Object::Integer(i) => Some(*i as f64),
        Object::Real(f) => Some(*f as f64),
        _ => None,
    }
}

fn obj_string_lossy(obj: &Object) -> String {
    match obj {
        Object::String(bytes, _) => decode_pdf_text_string(bytes),
        Object::Name(bytes) => String::from_utf8_lossy(bytes).into_owned(),
        Object::Integer(i) => i.to_string(),
        Object::Real(f) => f.to_string(),
        Object::Boolean(b) => if *b { "true" } else { "false" }.to_string(),
        _ => String::new(),
    }
}

fn decode_pdf_text_string(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xFE, 0xFF]) && bytes.len() >= 4 {
        let mut units = Vec::with_capacity((bytes.len() - 2) / 2);
        for chunk in bytes[2..].as_chunks::<2>().0 {
            units.push(u16::from_be_bytes([chunk[0], chunk[1]]));
        }
        return String::from_utf16_lossy(&units);
    }
    bytes.iter().map(|&b| b as char).collect()
}

fn resolve_obj<'a>(doc: &'a Document, obj: &'a Object) -> &'a Object {
    match obj {
        Object::Reference(id) => doc.get_object(*id).unwrap_or(obj),
        _ => obj,
    }
}

fn inherit_page_attrs(doc: &mut Document, page_id: ObjectId) {
    let (x0, y0, x1, y1) = page_mediabox(doc, page_id);
    let mut inherited_resources: Option<Object> = None;
    let mut inherited_rotate: Option<i64> = None;
    let mut cur = Some(page_id);
    while let Some(id) = cur {
        let Ok(dict) = doc.get_dictionary(id) else {
            break;
        };
        if inherited_resources.is_none() {
            if let Ok(r) = dict.get(b"Resources") {
                inherited_resources = Some(r.clone());
            }
        }
        if inherited_rotate.is_none() {
            if let Ok(rot) = dict.get(b"Rotate").and_then(|o| o.as_i64()) {
                inherited_rotate = Some(rot);
            }
        }
        cur = dict.get(b"Parent").and_then(|o| o.as_reference()).ok();
    }

    if let Ok(dict) = doc.get_dictionary_mut(page_id) {
        if !dict.has(b"MediaBox") {
            dict.set(
                "MediaBox",
                vec![
                    (x0 as f32).into(),
                    (y0 as f32).into(),
                    (x1 as f32).into(),
                    (y1 as f32).into(),
                ],
            );
        }
        if !dict.has(b"Resources") {
            if let Some(res) = inherited_resources {
                dict.set("Resources", res);
            }
        }
        if !dict.has(b"Rotate") {
            if let Some(rot) = inherited_rotate {
                dict.set("Rotate", rot);
            }
        }
    }
}

fn collect_refs_no_parent(obj: &Object, queue: &mut VecDeque<ObjectId>, seen: &mut HashSet<ObjectId>) {
    match obj {
        Object::Reference(id) => {
            if seen.insert(*id) {
                queue.push_back(*id);
            }
        }
        Object::Array(items) => {
            for item in items {
                collect_refs_no_parent(item, queue, seen);
            }
        }
        Object::Dictionary(dict) => {
            for (k, v) in dict.iter() {
                if k == b"Parent" {
                    continue;
                }
                collect_refs_no_parent(v, queue, seen);
            }
        }
        Object::Stream(stream) => {
            for (k, v) in stream.dict.iter() {
                if k == b"Parent" {
                    continue;
                }
                collect_refs_no_parent(v, queue, seen);
            }
        }
        _ => {}
    }
}

/// Extracts a subset of pages from an already-parsed `Document` by BFS-copying only
/// reachable objects (avoiding O(N^2) full-document re-parsing in `split-zip`).
fn extract_pages_subset(
    src: &Document,
    src_pages: &[ObjectId],
    indices: &[usize],
) -> Result<Document, String> {
    let mut out = Document::with_version("1.5");
    let mut kids = Vec::with_capacity(indices.len());
    let mut queue: VecDeque<ObjectId> = VecDeque::new();
    let mut seen: HashSet<ObjectId> = HashSet::new();
    let mut inherited_pages = Vec::with_capacity(indices.len());

    // Reserve all original IDs safely by offsetting our synthetic root IDs past `src.max_id`.
    let synth_base = src.max_id.saturating_add(1);
    let out_pages_id = (synth_base, 0);
    let out_catalog_id = (synth_base.saturating_add(1), 0);

    for &idx in indices {
        let Some(&orig_pid) = src_pages.get(idx) else {
            continue;
        };
        if seen.insert(orig_pid) {
            queue.push_back(orig_pid);
        }
        // Enqueue refs from inherited `/Resources` BEFORE the BFS loop finishes so indirect
        // fonts/XObjects/ExtGStates declared on `/Pages` are copied into `out.objects`.
        let mb = page_mediabox(src, orig_pid);
        let cb = inherited_cropbox(src, orig_pid);
        let res = inherited_resources_dict(src, orig_pid);
        let rot = page_rotation(src, orig_pid);
        if !res.is_empty() {
            collect_refs_no_parent(&Object::Dictionary(res.clone()), &mut queue, &mut seen);
        }
        inherited_pages.push((orig_pid, mb, cb, res, rot));
        kids.push(Object::Reference(orig_pid));
    }
    if kids.is_empty() {
        return Err("No valid pages remained for split chunk.".to_string());
    }

    while let Some(id) = queue.pop_front() {
        let Ok(obj) = src.get_object(id) else {
            continue;
        };
        collect_refs_no_parent(obj, &mut queue, &mut seen);
        out.objects.insert(id, obj.clone());
    }

    let box_arr = |(x0, y0, x1, y1): (f64, f64, f64, f64)| -> Vec<Object> {
        vec![
            (x0 as f32).into(),
            (y0 as f32).into(),
            (x1 as f32).into(),
            (y1 as f32).into(),
        ]
    };
    for (pid, mb, cb, res, rot) in inherited_pages {
        if let Ok(pd) = out.get_dictionary_mut(pid) {
            pd.set("Parent", out_pages_id);
            if !pd.has(b"MediaBox") {
                pd.set("MediaBox", box_arr(mb));
            }
            if !pd.has(b"CropBox") {
                if let Some(crop) = cb {
                    pd.set("CropBox", box_arr(crop));
                }
            }
            if !pd.has(b"Resources") && !res.is_empty() {
                pd.set("Resources", Object::Dictionary(res));
            }
            if !pd.has(b"Rotate") && rot != 0 {
                pd.set("Rotate", rot);
            }
        }
    }

    let count = kids.len();
    out.objects.insert(
        out_pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => kids,
            "Count" => count as i64,
        }),
    );
    out.objects.insert(
        out_catalog_id,
        Object::Dictionary(dictionary! {
            "Type" => "Catalog",
            "Pages" => out_pages_id,
        }),
    );
    out.trailer.set("Root", out_catalog_id);
    out.max_id = out_catalog_id.0;
    Ok(out)
}

type PageSourceSpec<'a> = (&'a [u8], String, Vec<(usize, i32)>);

fn build_selected_pages_doc(sources: &[PageSourceSpec<'_>]) -> Result<(Document, usize), String> {
    let mut out = Document::with_version("1.5");
    let pages_id = out.new_object_id();
    let mut kids = Vec::new();
    let mut next_id = pages_id.0 + 1;

    for (raw, pwd, plan) in sources {
        let mut src = load_doc(raw, pwd)?;
        let src_pages: Vec<ObjectId> = src.get_pages().into_values().collect();
        if src_pages.is_empty() {
            continue;
        }
        for &pid in &src_pages {
            inherit_page_attrs(&mut src, pid);
        }

        // First collect reachable object IDs for selected pages only? For simplicity and
        // fidelity (avoiding dangling cross-refs inside resources/fonts), renumber the doc once.
        src.renumber_objects_with(next_id);
        let mapped_pages: Vec<ObjectId> = src.get_pages().into_values().collect();
        next_id = src.max_id.saturating_add(1);

        let mut duplicated_extra = Vec::new();
        for (page_idx, extra_rot) in plan {
            let Some(&orig_pid) = mapped_pages.get(*page_idx) else {
                continue;
            };
            let target_pid = if duplicated_extra.contains(&orig_pid) || kids.contains(&Object::Reference(orig_pid)) {
                // Duplicate page dictionary so each card can carry an independent /Rotate value.
                let cloned = src
                    .get_object(orig_pid)
                    .cloned()
                    .map_err(|e| format!("Failed cloning page: {e}"))?;
                let dup_id = (next_id, 0);
                next_id = next_id.saturating_add(1);
                out.objects.insert(dup_id, cloned);
                dup_id
            } else {
                duplicated_extra.push(orig_pid);
                orig_pid
            };
            if let Ok(mut dict) = out
                .get_dictionary(target_pid)
                .or_else(|_| src.get_dictionary(target_pid))
                .cloned()
            {
                dict.set("Parent", pages_id);
                let cur_rot = dict.get(b"Rotate").and_then(|o| o.as_i64()).unwrap_or(0);
                let new_rot = (cur_rot + *extra_rot as i64).rem_euclid(360);
                if new_rot != 0 {
                    dict.set("Rotate", new_rot);
                } else {
                    dict.remove(b"Rotate");
                }
                out.objects.insert(target_pid, Object::Dictionary(dict));
                kids.push(Object::Reference(target_pid));
            }
        }

        // Copy all non-Catalog/non-Pages objects into `out` (keeping duplicated pages separate).
        let existing_keys: HashSet<ObjectId> = kids
            .iter()
            .filter_map(|o| o.as_reference().ok())
            .collect();
        for (id, obj) in src.objects {
            if existing_keys.contains(&id) {
                continue;
            }
            if let Object::Dictionary(ref d) = obj {
                let is_cat = d.get(b"Type").and_then(|o| o.as_name()).ok() == Some(b"Catalog");
                let is_pages = d.get(b"Type").and_then(|o| o.as_name()).ok() == Some(b"Pages");
                if is_cat || is_pages {
                    continue;
                }
            }
            out.objects.entry(id).or_insert(obj);
        }
        out.max_id = out.max_id.max(next_id);
    }

    if kids.is_empty() {
        return Err("No valid pages remained to save.".to_string());
    }
    let page_count = kids.len();
    out.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => kids,
            "Count" => page_count as i64,
        }),
    );
    let catalog_id = out.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    out.trailer.set("Root", catalog_id);
    Ok((out, page_count))
}

fn ensure_page_resources_dict(doc: &mut Document, page_id: ObjectId) -> ObjectId {
    inherit_page_attrs(doc, page_id);
    let existing = doc
        .get_dictionary(page_id)
        .ok()
        .and_then(|d| d.get(b"Resources").ok())
        .cloned();
    match existing {
        Some(Object::Reference(rid)) => rid,
        Some(Object::Dictionary(dict)) => {
            let rid = doc.add_object(Object::Dictionary(dict));
            if let Ok(pd) = doc.get_dictionary_mut(page_id) {
                pd.set("Resources", rid);
            }
            rid
        }
        _ => {
            let rid = doc.add_object(dictionary! {});
            if let Ok(pd) = doc.get_dictionary_mut(page_id) {
                pd.set("Resources", rid);
            }
            rid
        }
    }
}

fn ensure_resource_font(doc: &mut Document, res_id: ObjectId, key: &str, base_font: &str) {
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => base_font,
    });
    let sub_ref = doc
        .get_dictionary(res_id)
        .ok()
        .and_then(|d| d.get(b"Font").ok())
        .cloned();
    match sub_ref {
        Some(Object::Reference(fid)) => {
            if let Ok(fd) = doc.get_dictionary_mut(fid) {
                fd.set(key, font_id);
            }
        }
        Some(Object::Dictionary(mut fd)) => {
            fd.set(key, font_id);
            if let Ok(rd) = doc.get_dictionary_mut(res_id) {
                rd.set("Font", Object::Dictionary(fd));
            }
        }
        _ => {
            let mut fd = Dictionary::new();
            fd.set(key, font_id);
            if let Ok(rd) = doc.get_dictionary_mut(res_id) {
                rd.set("Font", Object::Dictionary(fd));
            }
        }
    }
}

fn ensure_resource_extgstate(doc: &mut Document, res_id: ObjectId, key: &str, alpha: f32) {
    let gs_id = doc.add_object(dictionary! {
        "Type" => "ExtGState",
        "ca" => alpha,
        "CA" => alpha,
    });
    let sub = doc
        .get_dictionary(res_id)
        .ok()
        .and_then(|d| d.get(b"ExtGState").ok())
        .cloned();
    match sub {
        Some(Object::Reference(gid)) => {
            if let Ok(gd) = doc.get_dictionary_mut(gid) {
                gd.set(key, gs_id);
            }
        }
        Some(Object::Dictionary(mut gd)) => {
            gd.set(key, gs_id);
            if let Ok(rd) = doc.get_dictionary_mut(res_id) {
                rd.set("ExtGState", Object::Dictionary(gd));
            }
        }
        _ => {
            let mut gd = Dictionary::new();
            gd.set(key, gs_id);
            if let Ok(rd) = doc.get_dictionary_mut(res_id) {
                rd.set("ExtGState", Object::Dictionary(gd));
            }
        }
    }
}

fn ensure_resource_xobject(doc: &mut Document, res_id: ObjectId, key: &str, xobj_id: ObjectId) {
    let sub = doc
        .get_dictionary(res_id)
        .ok()
        .and_then(|d| d.get(b"XObject").ok())
        .cloned();
    match sub {
        Some(Object::Reference(xid)) => {
            if let Ok(xd) = doc.get_dictionary_mut(xid) {
                xd.set(key, xobj_id);
            }
        }
        Some(Object::Dictionary(mut xd)) => {
            xd.set(key, xobj_id);
            if let Ok(rd) = doc.get_dictionary_mut(res_id) {
                rd.set("XObject", Object::Dictionary(xd));
            }
        }
        _ => {
            let mut xd = Dictionary::new();
            xd.set(key, xobj_id);
            if let Ok(rd) = doc.get_dictionary_mut(res_id) {
                rd.set("XObject", Object::Dictionary(xd));
            }
        }
    }
}

fn append_page_overlay(doc: &mut Document, page_id: ObjectId, overlay_ops: Vec<u8>) {
    let wrap_open = doc.add_object(Stream::new(dictionary! {}, b"q\n".to_vec()));
    let wrap_close = doc.add_object(Stream::new(dictionary! {}, b"\nQ\n".to_vec()));
    let overlay_id = doc.add_object(Stream::new(dictionary! {}, overlay_ops));

    let existing = doc
        .get_dictionary(page_id)
        .ok()
        .and_then(|d| d.get(b"Contents").ok())
        .cloned();

    let mut arr: Vec<Object> = vec![wrap_open.into()];
    match existing {
        Some(Object::Array(items)) => arr.extend(items),
        Some(other) => arr.push(other),
        None => {}
    }
    arr.push(wrap_close.into());
    arr.push(overlay_id.into());

    if let Ok(pd) = doc.get_dictionary_mut(page_id) {
        pd.set("Contents", Object::Array(arr));
    }
}

fn zlib_compress(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
    use std::io::Write;
    enc.write_all(bytes)
        .map_err(|e| format!("Zlib compress failed: {e}"))?;
    enc.finish()
        .map_err(|e| format!("Zlib finish failed: {e}"))
}

fn approx_char_width(byte: u8, font_size: f64) -> f64 {
    let factor = match byte as char {
        'i' | 'l' | 'I' | '!' | '.' | ',' | ':' | ';' | '|' | '\'' | ' ' => 0.28,
        'f' | 'j' | 'r' | 't' | '(' | ')' | '[' | ']' | '-' => 0.36,
        'm' | 'w' | 'M' | 'W' => 0.80,
        'A'..='Z' => 0.67,
        '0'..='9' => 0.56,
        _ => 0.52,
    };
    factor * font_size
}

fn mul_mat(a: [f64; 6], b: [f64; 6]) -> [f64; 6] {
    [
        a[0] * b[0] + a[1] * b[2],
        a[0] * b[1] + a[1] * b[3],
        a[2] * b[0] + a[3] * b[2],
        a[2] * b[1] + a[3] * b[3],
        a[4] * b[0] + a[5] * b[2] + b[4],
        a[4] * b[1] + a[5] * b[3] + b[5],
    ]
}

fn transform_pt(x: f64, y: f64, m: [f64; 6]) -> (f64, f64) {
    (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5])
}

fn rects_overlap(a: (f64, f64, f64, f64), b: (f64, f64, f64, f64)) -> bool {
    a.0 < b.2 && a.2 > b.0 && a.1 < b.3 && a.3 > b.1
}

fn collect_cid_fonts(doc: &Document, resources: &Dictionary) -> HashSet<Vec<u8>> {
    let mut out = HashSet::new();
    let Ok(font_obj) = resources.get(b"Font") else {
        return out;
    };
    let Ok(fonts) = resolve_obj(doc, font_obj).as_dict() else {
        return out;
    };
    for (name, val) in fonts.iter() {
        let Ok(fd) = resolve_obj(doc, val).as_dict() else {
            continue;
        };
        let is_type0 = fd.get(b"Subtype").and_then(|o| o.as_name()).ok() == Some(b"Type0");
        let is_identity = matches!(
            fd.get(b"Encoding").and_then(|o| o.as_name()).ok(),
            Some(b"Identity-H") | Some(b"Identity-V")
        );
        if is_type0 || is_identity || fd.has(b"DescendantFonts") {
            out.insert(name.clone());
        }
    }
    out
}

fn parse_matrix_6(obj: &Object) -> Option<[f64; 6]> {
    let arr = obj.as_array().ok()?;
    if arr.len() != 6 {
        return None;
    }
    Some([
        obj_f64(&arr[0])?,
        obj_f64(&arr[1])?,
        obj_f64(&arr[2])?,
        obj_f64(&arr[3])?,
        obj_f64(&arr[4])?,
        obj_f64(&arr[5])?,
    ])
}

#[derive(Clone)]
struct RedactGraphicsState {
    ctm: [f64; 6],
    font_size: f64,
    leading: f64,
    char_space: f64,
    word_space: f64,
    h_scale: f64,
    font_name: Vec<u8>,
}

fn filter_text_bytes(
    bytes: &[u8],
    is_cid: bool,
    cur_tm: &mut [f64; 6],
    gs: &RedactGraphicsState,
    redact_rects: &[(f64, f64, f64, f64)],
) -> Result<(Vec<u8>, bool), String> {
    let mut kept = Vec::with_capacity(bytes.len());
    let mut any_dropped = false;
    let mat = mul_mat(*cur_tm, gs.ctm);
    let scale_x = gs.h_scale / 100.0;
    let fs = gs.font_size;
    let mut cursor_x = 0.0f64;

    if is_cid {
        if !bytes.len().is_multiple_of(2) {
            // Check conservative full-run bbox before failing closed on malformed/variable-width CID strings.
            let cw = (bytes.len() as f64) * fs * scale_x;
            let (px0, py0) = transform_pt(0.0, -0.25 * fs, mat);
            let (px1, py1) = transform_pt(cw, 0.95 * fs, mat);
            let run_box = (px0.min(px1), py0.min(py1), px0.max(px1), py0.max(py1));
            if redact_rects.iter().any(|&r| rects_overlap(run_box, r)) {
                return Err(
                    "Redaction cannot safely strip odd-length CIDFont text string.".to_string(),
                );
            }
            cur_tm[4] += cw * cur_tm[0];
            cur_tm[5] += cw * cur_tm[1];
            return Ok((bytes.to_vec(), false));
        }
        for pair in bytes.as_chunks::<2>().0 {
            let cw = (fs + gs.char_space) * scale_x;
            let (px0, py0) = transform_pt(cursor_x, -0.25 * fs, mat);
            let (px1, py1) = transform_pt(cursor_x + cw, 0.95 * fs, mat);
            let char_box = (px0.min(px1), py0.min(py1), px0.max(px1), py0.max(py1));
            if redact_rects.iter().any(|&r| rects_overlap(char_box, r)) {
                any_dropped = true;
            } else {
                kept.extend_from_slice(pair);
            }
            cursor_x += cw;
        }
    } else {
        for &ch in bytes {
            let extra_w = if ch == b' ' { gs.word_space } else { 0.0 };
            let cw = (approx_char_width(ch, fs) + gs.char_space + extra_w) * scale_x;
            let (px0, py0) = transform_pt(cursor_x, -0.25 * fs, mat);
            let (px1, py1) = transform_pt(cursor_x + cw, 0.95 * fs, mat);
            let char_box = (px0.min(px1), py0.min(py1), px0.max(px1), py0.max(py1));
            if redact_rects.iter().any(|&r| rects_overlap(char_box, r)) {
                any_dropped = true;
            } else {
                kept.push(ch);
            }
            cursor_x += cw;
        }
    }
    cur_tm[4] += cursor_x * cur_tm[0];
    cur_tm[5] += cursor_x * cur_tm[1];
    Ok((kept, any_dropped))
}

struct RedactOutcome {
    bytes: Vec<u8>,
    changed: bool,
    replaced_xobjects: Vec<(Vec<u8>, ObjectId)>,
}

/// Filters overlapping text operators out of a PDF content stream (and recursively any
/// invoked Form XObjects) so redacted text is physically removed. Fails closed (`Err`)
/// whenever a stream cannot be decoded, re-encoded, or safely redacted.
fn redact_content_stream(
    doc: &mut Document,
    raw_bytes: &[u8],
    resources: &Dictionary,
    redact_rects: &[(f64, f64, f64, f64)],
    initial_ctm: [f64; 6],
    depth: u8,
) -> Result<RedactOutcome, String> {
    if depth > MAX_REDACT_FORM_DEPTH {
        return Err("Form XObject nesting exceeded safe redaction depth.".to_string());
    }
    let content = Content::decode(raw_bytes)
        .map_err(|e| format!("Failed decoding content stream for redaction: {e}"))?;
    let cid_fonts = collect_cid_fonts(doc, resources);

    let identity = [1.0f64, 0.0, 0.0, 1.0, 0.0, 0.0];
    let mut gs = RedactGraphicsState {
        ctm: initial_ctm,
        font_size: 12.0,
        leading: 0.0,
        char_space: 0.0,
        word_space: 0.0,
        h_scale: 100.0,
        font_name: Vec::new(),
    };
    let mut gs_stack: Vec<RedactGraphicsState> = Vec::new();
    let mut tm = identity;
    let mut tlm = identity;
    let mut changed = false;
    let mut replaced_xobjects: Vec<(Vec<u8>, ObjectId)> = Vec::new();
    let mut out_ops: Vec<Operation> = Vec::with_capacity(content.operations.len());

    let xobj_map: BTreeMap<Vec<u8>, ObjectId> = resources
        .get(b"XObject")
        .ok()
        .map(|x| resolve_obj(doc, x))
        .and_then(|x| x.as_dict().ok())
        .map(|xd| {
            xd.iter()
                .filter_map(|(k, v)| v.as_reference().ok().map(|id| (k.clone(), id)))
                .collect()
        })
        .unwrap_or_default();

    for op in content.operations {
        match op.operator.as_str() {
            "q" => {
                gs_stack.push(gs.clone());
                out_ops.push(op);
            }
            "Q" => {
                if let Some(prev) = gs_stack.pop() {
                    gs = prev;
                }
                out_ops.push(op);
            }
            "cm" if op.operands.len() == 6 => {
                let m = [
                    obj_f64(&op.operands[0]).unwrap_or(1.0),
                    obj_f64(&op.operands[1]).unwrap_or(0.0),
                    obj_f64(&op.operands[2]).unwrap_or(0.0),
                    obj_f64(&op.operands[3]).unwrap_or(1.0),
                    obj_f64(&op.operands[4]).unwrap_or(0.0),
                    obj_f64(&op.operands[5]).unwrap_or(0.0),
                ];
                gs.ctm = mul_mat(m, gs.ctm);
                out_ops.push(op);
            }
            "BT" => {
                tm = identity;
                tlm = identity;
                out_ops.push(op);
            }
            "Tf" if op.operands.len() >= 2 => {
                if let Ok(name) = op.operands[0].as_name() {
                    gs.font_name = name.to_vec();
                }
                if let Some(fs) = obj_f64(&op.operands[1]) {
                    gs.font_size = fs.abs().max(1.0);
                }
                out_ops.push(op);
            }
            "Tc" if !op.operands.is_empty() => {
                if let Some(tc) = obj_f64(&op.operands[0]) {
                    gs.char_space = tc;
                }
                out_ops.push(op);
            }
            "Tw" if !op.operands.is_empty() => {
                if let Some(tw) = obj_f64(&op.operands[0]) {
                    gs.word_space = tw;
                }
                out_ops.push(op);
            }
            "Tz" if !op.operands.is_empty() => {
                if let Some(tz) = obj_f64(&op.operands[0]) {
                    gs.h_scale = tz.max(1.0);
                }
                out_ops.push(op);
            }
            "TL" if !op.operands.is_empty() => {
                if let Some(tl) = obj_f64(&op.operands[0]) {
                    gs.leading = tl;
                }
                out_ops.push(op);
            }
            "Tm" if op.operands.len() == 6 => {
                tm = [
                    obj_f64(&op.operands[0]).unwrap_or(1.0),
                    obj_f64(&op.operands[1]).unwrap_or(0.0),
                    obj_f64(&op.operands[2]).unwrap_or(0.0),
                    obj_f64(&op.operands[3]).unwrap_or(1.0),
                    obj_f64(&op.operands[4]).unwrap_or(0.0),
                    obj_f64(&op.operands[5]).unwrap_or(0.0),
                ];
                tlm = tm;
                out_ops.push(op);
            }
            "Td" | "TD" if op.operands.len() == 2 => {
                let tx = obj_f64(&op.operands[0]).unwrap_or(0.0);
                let ty = obj_f64(&op.operands[1]).unwrap_or(0.0);
                if op.operator == "TD" {
                    gs.leading = -ty;
                }
                tlm = mul_mat([1.0, 0.0, 0.0, 1.0, tx, ty], tlm);
                tm = tlm;
                out_ops.push(op);
            }
            "T*" => {
                tlm = mul_mat([1.0, 0.0, 0.0, 1.0, 0.0, -gs.leading], tlm);
                tm = tlm;
                out_ops.push(op);
            }
            "Do" => {
                if let Some(Object::Name(xname)) = op.operands.first() {
                    if let Some(&xid) = xobj_map.get(xname) {
                        let stream_opt = doc
                            .get_object(xid)
                            .ok()
                            .and_then(|o| o.as_stream().ok())
                            .filter(|s| {
                                s.dict.get(b"Subtype").and_then(|n| n.as_name()).ok()
                                    == Some(b"Form")
                            })
                            .cloned();
                        if let Some(mut form_stream) = stream_opt {
                            let form_raw = decompress_stream_strict(&form_stream)
                                .map_err(|e| format!("Failed decompressing Form XObject: {e}"))?;
                            let form_mat = form_stream
                                .dict
                                .get(b"Matrix")
                                .ok()
                                .and_then(parse_matrix_6)
                                .unwrap_or(identity);
                            let form_ctm = mul_mat(form_mat, gs.ctm);
                            let form_res = form_stream
                                .dict
                                .get(b"Resources")
                                .ok()
                                .and_then(|o| resolve_obj(doc, o).as_dict().ok())
                                .cloned()
                                .unwrap_or_else(|| resources.clone());
                            let outcome = redact_content_stream(
                                doc,
                                &form_raw,
                                &form_res,
                                redact_rects,
                                form_ctm,
                                depth + 1,
                            )?;
                            if outcome.changed || !outcome.replaced_xobjects.is_empty() {
                                changed = true;
                                if outcome.changed {
                                    form_stream.set_plain_content(outcome.bytes);
                                    let _ = form_stream.compress();
                                }
                                if !outcome.replaced_xobjects.is_empty() {
                                    let mut updated_res = form_res;
                                    let mut updated_xobj = updated_res
                                        .get(b"XObject")
                                        .ok()
                                        .and_then(|o| resolve_obj(doc, o).as_dict().ok())
                                        .cloned()
                                        .unwrap_or_default();
                                    for (child_name, child_id) in outcome.replaced_xobjects {
                                        updated_xobj.set(child_name, Object::Reference(child_id));
                                    }
                                    updated_res.set("XObject", Object::Dictionary(updated_xobj));
                                    form_stream
                                        .dict
                                        .set("Resources", Object::Dictionary(updated_res));
                                }
                                // Clone Form XObject to a fresh ObjectId so sibling pages stay untouched.
                                let new_xid = doc.add_object(Object::Stream(form_stream));
                                let alias = format!("FMRed_{}_{}", depth, replaced_xobjects.len())
                                    .into_bytes();
                                replaced_xobjects.push((alias.clone(), new_xid));
                                out_ops.push(Operation::new("Do", vec![Object::Name(alias)]));
                                continue;
                            }
                        }
                    }
                }
                out_ops.push(op);
            }
            "Tj" => {
                if let Some(Object::String(bytes, fmt)) = op.operands.first() {
                    let is_cid = cid_fonts.contains(&gs.font_name);
                    let mut next_tm = tm;
                    let (kept, dropped) = filter_text_bytes(bytes, is_cid, &mut next_tm, &gs, redact_rects)?;
                    if dropped {
                        changed = true;
                        if !kept.is_empty() {
                            out_ops.push(Operation::new(
                                "Tj",
                                vec![Object::String(kept, *fmt)],
                            ));
                        }
                    } else {
                        out_ops.push(op);
                    }
                    tm = next_tm;
                } else {
                    out_ops.push(op);
                }
            }
            "'" => {
                tlm = mul_mat([1.0, 0.0, 0.0, 1.0, 0.0, -gs.leading], tlm);
                tm = tlm;
                if let Some(Object::String(bytes, fmt)) = op.operands.first() {
                    let is_cid = cid_fonts.contains(&gs.font_name);
                    let mut next_tm = tm;
                    let (kept, dropped) = filter_text_bytes(bytes, is_cid, &mut next_tm, &gs, redact_rects)?;
                    if dropped {
                        changed = true;
                        out_ops.push(Operation::new("T*", vec![]));
                        if !kept.is_empty() {
                            out_ops.push(Operation::new(
                                "Tj",
                                vec![Object::String(kept, *fmt)],
                            ));
                        }
                    } else {
                        out_ops.push(op);
                    }
                    tm = next_tm;
                } else {
                    out_ops.push(op);
                }
            }
            "\"" if op.operands.len() >= 3 => {
                let aw = obj_f64(&op.operands[0]).unwrap_or(gs.word_space);
                let ac = obj_f64(&op.operands[1]).unwrap_or(gs.char_space);
                gs.word_space = aw;
                gs.char_space = ac;
                tlm = mul_mat([1.0, 0.0, 0.0, 1.0, 0.0, -gs.leading], tlm);
                tm = tlm;
                if let Object::String(bytes, fmt) = &op.operands[2] {
                    let is_cid = cid_fonts.contains(&gs.font_name);
                    let mut next_tm = tm;
                    let (kept, dropped) = filter_text_bytes(bytes, is_cid, &mut next_tm, &gs, redact_rects)?;
                    if dropped {
                        changed = true;
                        out_ops.push(Operation::new("Tw", vec![op.operands[0].clone()]));
                        out_ops.push(Operation::new("Tc", vec![op.operands[1].clone()]));
                        out_ops.push(Operation::new("T*", vec![]));
                        if !kept.is_empty() {
                            out_ops.push(Operation::new(
                                "Tj",
                                vec![Object::String(kept, *fmt)],
                            ));
                        }
                    } else {
                        out_ops.push(op);
                    }
                    tm = next_tm;
                } else {
                    out_ops.push(op);
                }
            }
            "TJ" => {
                if let Some(Object::Array(items)) = op.operands.first() {
                    let is_cid = cid_fonts.contains(&gs.font_name);
                    let mut new_items = Vec::with_capacity(items.len());
                    let mut any_dropped = false;
                    let mut has_text = false;
                    for item in items {
                        match item {
                            Object::String(bytes, fmt) => {
                                let mut next_tm = tm;
                                let (kept, dropped) = filter_text_bytes(bytes, is_cid, &mut next_tm, &gs, redact_rects)?;
                                tm = next_tm;
                                if dropped {
                                    any_dropped = true;
                                }
                                if !kept.is_empty() {
                                    has_text = true;
                                    new_items.push(Object::String(kept, *fmt));
                                }
                            }
                            Object::Integer(n) => {
                                let shift = -(*n as f64 / 1000.0) * gs.font_size * (gs.h_scale / 100.0);
                                tm[4] += shift * tm[0];
                                tm[5] += shift * tm[1];
                                new_items.push(item.clone());
                            }
                            Object::Real(n) => {
                                let shift = -(*n as f64 / 1000.0) * gs.font_size * (gs.h_scale / 100.0);
                                tm[4] += shift * tm[0];
                                tm[5] += shift * tm[1];
                                new_items.push(item.clone());
                            }
                            other => new_items.push(other.clone()),
                        }
                    }
                    if any_dropped {
                        changed = true;
                        if has_text {
                            out_ops.push(Operation::new("TJ", vec![Object::Array(new_items)]));
                        }
                    } else {
                        out_ops.push(op);
                    }
                } else {
                    out_ops.push(op);
                }
            }
            _ => out_ops.push(op),
        }
    }

    if !changed {
        return Ok(RedactOutcome {
            bytes: raw_bytes.to_vec(),
            changed: false,
            replaced_xobjects,
        });
    }
    let encoded = Content { operations: out_ops }
        .encode()
        .map_err(|e| format!("Failed encoding redacted content stream: {e}"))?;
    Ok(RedactOutcome {
        bytes: encoded,
        changed: true,
        replaced_xobjects,
    })
}

fn read_bounded(reader: impl std::io::Read, limit: u64, label: &str) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut decoded = Vec::new();
    reader
        .take(limit.saturating_add(1))
        .read_to_end(&mut decoded)
        .map_err(|e| format!("Corrupt {label}: {e}"))?;
    if decoded.len() as u64 > limit {
        return Err(format!("Decompressed {label} exceeds {limit} byte limit."));
    }
    Ok(decoded)
}

fn decode_parms_for_filter(
    stream: &Stream,
    idx: usize,
    filter: &[u8],
    num_filters: usize,
) -> Option<Dictionary> {
    let obj = stream.dict.get(b"DecodeParms").ok()?;
    match obj {
        Object::Array(items) => match items.get(idx) {
            Some(Object::Dictionary(d)) if !d.is_empty() => Some(d.clone()),
            _ => None,
        },
        Object::Dictionary(d) if !d.is_empty() => {
            if num_filters == 1 {
                return Some(d.clone());
            }
            let applies = match filter {
                b"FlateDecode" => {
                    d.has(b"Predictor")
                        || d.has(b"Colors")
                        || d.has(b"BitsPerComponent")
                        || d.has(b"Columns")
                }
                b"LZWDecode" => {
                    d.has(b"EarlyChange")
                        || d.has(b"Predictor")
                        || d.has(b"Colors")
                        || d.has(b"BitsPerComponent")
                        || d.has(b"Columns")
                }
                _ => false,
            };
            applies.then(|| d.clone())
        }
        _ => None,
    }
}

/// Strictly decompresses a PDF stream without `lopdf`'s silent zlib/deflate error swallowing,
/// capping decompressed output at `MAX_DECOMPRESSED_STREAM_BYTES` to block FlateDecode bombs.
fn decompress_stream_strict(stream: &Stream) -> Result<Vec<u8>, String> {
    if !stream.is_compressed() {
        if stream.content.len() as u64 > MAX_DECOMPRESSED_STREAM_BYTES {
            return Err(format!(
                "Uncompressed stream exceeds {MAX_DECOMPRESSED_STREAM_BYTES} byte limit."
            ));
        }
        return Ok(stream.content.clone());
    }
    let filters = stream
        .filters()
        .map_err(|e| format!("Invalid stream /Filter entry: {e}"))?;
    let num_filters = filters.len();
    let mut owned: Option<Vec<u8>> = None;
    for (idx, filter) in filters.into_iter().enumerate() {
        let params = decode_parms_for_filter(stream, idx, filter, num_filters);
        let input = owned.as_deref().unwrap_or(stream.content.as_slice());
        if filter == b"FlateDecode" {
            let needs_png_predictor = params
                .as_ref()
                .and_then(|p| p.get(b"Predictor").and_then(Object::as_i64).ok())
                .is_some_and(|pred| (10..=15).contains(&pred));
            let decoded = read_bounded(
                flate2::read::ZlibDecoder::new(input),
                MAX_DECOMPRESSED_STREAM_BYTES,
                "FlateDecode stream",
            )?;
            if needs_png_predictor {
                // Release `decoded` and move `owned` before invoking lopdf's predictor path
                // to avoid keeping multiple full-size buffers live simultaneously.
                drop(decoded);
                let mut single_dict = Dictionary::new();
                single_dict.set("Filter", "FlateDecode");
                if let Some(dp) = params {
                    single_dict.set("DecodeParms", Object::Dictionary(dp));
                }
                let buf = owned.take().unwrap_or_else(|| stream.content.clone());
                let single = Stream::new(single_dict, buf);
                let predicted = single
                    .decompressed_content()
                    .map_err(|e| format!("Failed applying FlateDecode predictor: {e}"))?;
                if predicted.len() as u64 > MAX_DECOMPRESSED_STREAM_BYTES {
                    return Err(format!(
                        "Decompressed FlateDecode stream exceeds {MAX_DECOMPRESSED_STREAM_BYTES} byte limit."
                    ));
                }
                owned = Some(predicted);
            } else {
                owned = Some(decoded);
            }
        } else {
            let buf = owned.take().unwrap_or_else(|| stream.content.clone());
            let mut single_dict = Dictionary::new();
            single_dict.set("Filter", Object::Name(filter.to_vec()));
            if let Some(dp) = params {
                single_dict.set("DecodeParms", Object::Dictionary(dp));
            }
            let single = Stream::new(single_dict, buf);
            let out = single
                .decompressed_content()
                .map_err(|e| format!("Failed decompressing stream: {e}"))?;
            if out.len() as u64 > MAX_DECOMPRESSED_STREAM_BYTES {
                return Err(format!(
                    "Decompressed stream exceeds {MAX_DECOMPRESSED_STREAM_BYTES} byte limit."
                ));
            }
            owned = Some(out);
        }
    }
    Ok(owned.unwrap_or_else(|| stream.content.clone()))
}

fn read_page_content_strict(doc: &Document, page_id: ObjectId) -> Result<Vec<u8>, String> {
    let stream_ids = doc.get_page_contents(page_id);
    if stream_ids.is_empty() {
        return Err("Page has /Contents entry that resolved to zero readable streams.".to_string());
    }
    let mut out = Vec::new();
    for cid in stream_ids {
        let stream = doc
            .get_object(cid)
            .and_then(Object::as_stream)
            .map_err(|e| format!("Failed reading page content stream {cid:?}: {e}"))?;
        let chunk = decompress_stream_strict(stream)?;
        if !out.is_empty() && !out.ends_with(b"\n") {
            out.push(b'\n');
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

fn redact_page(
    doc: &mut Document,
    page_id: ObjectId,
    redact_rects: &[(f64, f64, f64, f64)],
) -> Result<(), String> {
    let has_contents = doc
        .get_dictionary(page_id)
        .map(|d| d.has(b"Contents"))
        .unwrap_or(false);
    if has_contents {
        let raw = read_page_content_strict(doc, page_id)?;
        let res_dict = inherited_resources_dict(doc, page_id);
        let identity = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
        let outcome = redact_content_stream(doc, &raw, &res_dict, redact_rects, identity, 0)?;
        if !outcome.replaced_xobjects.is_empty() {
            // Clone page Resources / XObject dict so shared parent or sibling page resources stay intact.
            let mut page_res = res_dict;
            let mut xobj_dict = page_res
                .get(b"XObject")
                .ok()
                .and_then(|o| resolve_obj(doc, o).as_dict().ok())
                .cloned()
                .unwrap_or_default();
            for (alias, xid) in outcome.replaced_xobjects {
                xobj_dict.set(alias, Object::Reference(xid));
            }
            page_res.set("XObject", Object::Dictionary(xobj_dict));
            let new_res_id = doc.add_object(Object::Dictionary(page_res));
            if let Ok(pd) = doc.get_dictionary_mut(page_id) {
                pd.set("Resources", new_res_id);
            }
        }
        if outcome.changed {
            let new_cid = doc.add_object(Stream::new(dictionary! {}, outcome.bytes));
            if let Ok(pd) = doc.get_dictionary_mut(page_id) {
                pd.set("Contents", new_cid);
            }
        }
    }

    // Draw solid black fill over every redacted box only after structural stripping succeeded.
    let mut black_ops = String::from("q 0 0 0 rg 0 0 0 RG\n");
    for &(x0, y0, x1, y1) in redact_rects {
        black_ops.push_str(&format!(
            "{x0:.2} {y0:.2} {:.2} {:.2} re f\n",
            (x1 - x0).max(1.0),
            (y1 - y0).max(1.0)
        ));
    }
    black_ops.push_str("Q\n");
    append_page_overlay(doc, page_id, black_ops.into_bytes());
    Ok(())
}

fn apply_page_numbers_core(
    pdf_bytes: &[u8],
    position: &str,
    template: &str,
    start_num: i64,
    font_size: i64,
    watermark: &str,
    password: &str,
) -> Result<(Vec<u8>, usize), String> {
    let mut doc = load_doc(pdf_bytes, password)?;
    let pages: Vec<ObjectId> = doc.get_pages().into_values().collect();
    let total = pages.len();
    let pos = position.trim().to_ascii_lowercase();
    let tpl = if template.trim().is_empty() {
        "Page {n} of {total}"
    } else {
        template
    };
    let wm = watermark.trim();
    let fs = font_size.clamp(7, 28) as f64;

    for (idx, page_id) in pages.iter().enumerate() {
        let (pw, ph) = page_size(&doc, *page_id);
        let res_id = ensure_page_resources_dict(&mut doc, *page_id);
        ensure_resource_font(&mut doc, res_id, "F_FM1", "Helvetica");
        ensure_resource_font(&mut doc, res_id, "F_FM2", "Helvetica-Bold");
        ensure_resource_extgstate(&mut doc, res_id, "GS_FM_WM", 0.22);

        let mut ops = String::new();
        if !wm.is_empty() {
            let wm_fs = (pw / (wm.len().max(8) as f64) * 1.35).clamp(28.0, 64.0);
            let angle = 42.0f64.to_radians();
            let (c, s) = (angle.cos(), angle.sin());
            let est_w = wm.len() as f64 * wm_fs * 0.56;
            ops.push_str(&format!(
                "q /GS_FM_WM gs 0.45 0.48 0.55 rg BT /F_FM2 {wm_fs:.1} Tf {c:.4} {s:.4} {:.4} {c:.4} {:.2} {:.2} Tm ({}) Tj ET Q\n",
                -s,
                pw / 2.0 - (est_w / 2.0) * c,
                ph / 2.0 - (est_w / 2.0) * s,
                pdf_escape_literal(wm)
            ));
        }

        let n_val = start_num + idx as i64;
        let max_val = start_num + total as i64 - 1;
        let label = tpl
            .replace("{n}", &n_val.to_string())
            .replace("{total}", &max_val.to_string());
        let est_w = label.len() as f64 * fs * 0.52;
        let y = if pos.starts_with("top") { ph - 26.0 } else { 20.0 };
        let x = if pos.ends_with("left") {
            28.0
        } else if pos.ends_with("right") {
            (pw - 28.0 - est_w).max(8.0)
        } else {
            ((pw - est_w) / 2.0).max(8.0)
        };
        ops.push_str(&format!(
            "q 0.18 0.22 0.28 rg BT /F_FM1 {fs:.1} Tf {x:.2} {y:.2} Td ({}) Tj ET Q\n",
            pdf_escape_literal(&label)
        ));

        append_page_overlay(&mut doc, *page_id, ops.into_bytes());
    }

    let bytes = save_doc_bytes(&mut doc, true)?;
    Ok((bytes, total))
}

fn apply_markup_core(
    pdf_bytes: &[u8],
    items_json: &str,
    password: &str,
) -> Result<(Vec<u8>, usize), String> {
    let items: Vec<Value> = serde_json::from_str(items_json)
        .map_err(|e| format!("Invalid items_json: {e}"))?;
    if items.is_empty() {
        return Err("Add at least one highlight, redaction, comment, or stamp first.".to_string());
    }
    if items.len() > MAX_MARKUP_ITEMS {
        return Err(format!("Too many markup items (max {MAX_MARKUP_ITEMS})."));
    }

    let mut doc = load_doc(pdf_bytes, password)?;
    let pages: Vec<ObjectId> = doc.get_pages().into_values().collect();
    if pages.is_empty() {
        return Err("PDF contains zero pages.".to_string());
    }
    let total = pages.len();

    let mut redacts_by_pg: BTreeMap<usize, Vec<(f64, f64, f64, f64)>> = BTreeMap::new();
    let mut overlays_by_pg: BTreeMap<usize, Vec<&Value>> = BTreeMap::new();

    for item in &items {
        let kind = item
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or("highlight")
            .trim()
            .to_ascii_lowercase();
        let pg = item
            .get("page")
            .and_then(Value::as_u64)
            .unwrap_or(1)
            .clamp(1, total as u64) as usize;
        if kind == "redact" {
            let x_pct = item.get("x_pct").and_then(Value::as_f64).unwrap_or(10.0).clamp(0.0, 95.0);
            let y_pct = item.get("y_pct").and_then(Value::as_f64).unwrap_or(15.0).clamp(0.0, 95.0);
            let w_pct = item.get("w_pct").and_then(Value::as_f64).unwrap_or(35.0).clamp(2.0, 98.0);
            let h_pct = item.get("h_pct").and_then(Value::as_f64).unwrap_or(6.0).clamp(1.5, 80.0);
            let user_rect = display_pct_to_user_rect(&doc, pages[pg - 1], x_pct, y_pct, w_pct, h_pct);
            redacts_by_pg.entry(pg).or_default().push(user_rect);
        } else {
            overlays_by_pg.entry(pg).or_default().push(item);
        }
    }

    let mut pages_touched = HashSet::new();
    for (pg, rects) in &redacts_by_pg {
        redact_page(&mut doc, pages[pg - 1], rects)?;
        pages_touched.insert(*pg);
    }

    for (pg, pg_items) in overlays_by_pg {
        let page_id = pages[pg - 1];
        let (pw, ph) = page_size(&doc, page_id);
        let res_id = ensure_page_resources_dict(&mut doc, page_id);
        ensure_resource_font(&mut doc, res_id, "F_MK1", "Helvetica");
        ensure_resource_font(&mut doc, res_id, "F_MK2", "Helvetica-Bold");
        ensure_resource_extgstate(&mut doc, res_id, "GS_MK_HL", 0.38);
        ensure_resource_extgstate(&mut doc, res_id, "GS_MK_ST", 0.14);

        let mut ops = String::new();
        for item in pg_items {
            let kind = item
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or("highlight")
                .trim()
                .to_ascii_lowercase();
            let x_pct = item.get("x_pct").and_then(Value::as_f64).unwrap_or(10.0).clamp(0.0, 95.0);
            let y_pct = item.get("y_pct").and_then(Value::as_f64).unwrap_or(15.0).clamp(0.0, 95.0);
            let w_pct = item.get("w_pct").and_then(Value::as_f64).unwrap_or(35.0).clamp(4.0, 95.0);
            let h_pct = item.get("h_pct").and_then(Value::as_f64).unwrap_or(6.0).clamp(2.5, 60.0);
            let text = item.get("text").and_then(Value::as_str).unwrap_or("").trim();
            let col = item.get("color").and_then(Value::as_str).unwrap_or("#facc15");
            let (r, g, b) = parse_hex_color(col, (0.98, 0.80, 0.08));

            let rx = (x_pct / 100.0) * pw;
            let rw = (w_pct / 100.0) * pw;
            let rh = (h_pct / 100.0) * ph;
            let ry = ph - ((y_pct / 100.0) * ph) - rh;

            match kind.as_str() {
                "comment" => {
                    let cw = rw.max(110.0);
                    let ch = rh.max(36.0);
                    let note: String = if text.is_empty() { "Comment" } else { text }
                        .chars()
                        .take(54)
                        .collect();
                    ops.push_str(&format!(
                        "q 0.996 0.953 0.780 rg 0.851 0.467 0.024 RG 1.2 w {rx:.2} {ry:.2} {cw:.2} {ch:.2} re B \
                         0.471 0.208 0.059 rg BT /F_MK2 8.5 Tf {:.2} {:.2} Td (NOTE) Tj ET \
                         BT /F_MK1 9 Tf {:.2} {:.2} Td ({}) Tj ET Q\n",
                        rx + 6.0,
                        ry + ch - 12.0,
                        rx + 6.0,
                        ry + ch - 24.0,
                        pdf_escape_literal(&note)
                    ));
                }
                "stamp" => {
                    let sw = rw.max(96.0);
                    let sh = rh.max(28.0);
                    let label: String = if text.is_empty() { "APPROVED" } else { text }
                        .to_ascii_uppercase()
                        .chars()
                        .take(24)
                        .collect();
                    let est_w = label.len() as f64 * 11.0 * 0.58;
                    let tx = rx + ((sw - est_w) / 2.0).max(4.0);
                    ops.push_str(&format!(
                        "q /GS_MK_ST gs {r:.3} {g:.3} {b:.3} rg {rx:.2} {ry:.2} {sw:.2} {sh:.2} re f Q\n\
                         q {r:.3} {g:.3} {b:.3} RG 2 w {rx:.2} {ry:.2} {sw:.2} {sh:.2} re S \
                         {r:.3} {g:.3} {b:.3} rg BT /F_MK2 11 Tf {tx:.2} {:.2} Td ({}) Tj ET Q\n",
                        ry + sh / 2.0 - 4.0,
                        pdf_escape_literal(&label)
                    ));
                }
                _ => {
                    ops.push_str(&format!(
                        "q /GS_MK_HL gs {r:.3} {g:.3} {b:.3} rg {rx:.2} {ry:.2} {rw:.2} {rh:.2} re f Q\n"
                    ));
                }
            }
        }
        append_page_overlay(&mut doc, page_id, ops.into_bytes());
        pages_touched.insert(pg);
    }

    let bytes = save_doc_bytes(&mut doc, true)?;
    Ok((bytes, pages_touched.len()))
}

fn ensure_info_dict(doc: &mut Document) -> ObjectId {
    if let Ok(info_id) = doc.trailer.get(b"Info").and_then(|o| o.as_reference()) {
        if doc.get_dictionary(info_id).is_ok() {
            return info_id;
        }
    }
    let id = doc.add_object(dictionary! {});
    doc.trailer.set("Info", id);
    id
}

fn random_bytes<const N: usize>() -> Result<[u8; N], String> {
    let mut buf = [0u8; N];
    getrandom::getrandom(&mut buf).map_err(|e| format!("CSPRNG error: {e}"))?;
    Ok(buf)
}

struct SecurityMetaOptions<'a> {
    title: &'a str,
    author: &'a str,
    subject: &'a str,
    current_password: &'a str,
    new_password: &'a str,
    remove_password: bool,
    clean_rewrite: bool,
}

fn apply_security_meta_core(
    pdf_bytes: &[u8],
    opts: SecurityMetaOptions<'_>,
) -> Result<(Vec<u8>, usize), String> {
    let SecurityMetaOptions {
        title,
        author,
        subject,
        current_password,
        new_password,
        remove_password,
        clean_rewrite,
    } = opts;
    let was_encrypted = Document::load_mem(pdf_bytes)
        .map(|d| d.is_encrypted())
        .unwrap_or(false);
    let mut doc = load_doc(pdf_bytes, current_password)?;
    let page_count = doc.get_pages().len();

    let info_id = ensure_info_dict(&mut doc);
    if let Ok(info) = doc.get_dictionary_mut(info_id) {
        if !title.trim().is_empty() {
            info.set(
                "Title",
                Object::String(title.trim().as_bytes().to_vec(), StringFormat::Literal),
            );
        }
        if !author.trim().is_empty() {
            info.set(
                "Author",
                Object::String(author.trim().as_bytes().to_vec(), StringFormat::Literal),
            );
        }
        if !subject.trim().is_empty() {
            info.set(
                "Subject",
                Object::String(subject.trim().as_bytes().to_vec(), StringFormat::Literal),
            );
        }
        info.set(
            "Producer",
            Object::String(
                b"FastMojo File & PDF Studio".to_vec(),
                StringFormat::Literal,
            ),
        );
    }

    if clean_rewrite {
        doc.prune_objects();
        doc.compress();
    }

    let effective_pwd = if remove_password {
        ""
    } else if !new_password.trim().is_empty() {
        new_password.trim()
    } else if was_encrypted {
        current_password
    } else {
        ""
    };
    if !effective_pwd.is_empty() || (was_encrypted && !remove_password) {
        if !doc.trailer.has(b"ID") {
            let id1 = random_bytes::<16>()?;
            let id2 = random_bytes::<16>()?;
            doc.trailer.set(
                "ID",
                Object::Array(vec![
                    Object::String(id1.to_vec(), StringFormat::Hexadecimal),
                    Object::String(id2.to_vec(), StringFormat::Hexadecimal),
                ]),
            );
        }
        doc.version = "1.7".to_string();
        let file_key = random_bytes::<32>()?;
        let mut crypt_filters: BTreeMap<Vec<u8>, Arc<dyn CryptFilter>> = BTreeMap::new();
        crypt_filters.insert(b"StdCF".to_vec(), Arc::new(Aes256CryptFilter));
        let state = EncryptionState::try_from(EncryptionVersion::V5 {
            encrypt_metadata: true,
            crypt_filters,
            file_encryption_key: &file_key,
            stream_filter: b"StdCF".to_vec(),
            string_filter: b"StdCF".to_vec(),
            owner_password: effective_pwd,
            user_password: effective_pwd,
            permissions: Permissions::default(),
        })
        .map_err(|e| format!("Failed building AES-256 encryption state: {e}"))?;
        doc.encrypt(&state)
            .map_err(|e| format!("PDF encryption failed: {e}"))?;
    } else if remove_password {
        doc.trailer.remove(b"Encrypt");
    }

    let mut out = Vec::new();
    doc.save_to(&mut out)
        .map_err(|e| format!("Failed writing secured PDF: {e}"))?;
    Ok((out, page_count))
}

fn is_js_action_obj(doc: &Document, obj: &Object) -> bool {
    let Ok(d) = resolve_obj(doc, obj).as_dict() else {
        return false;
    };
    d.has(b"JS")
        || d.has(b"JavaScript")
        || d.get(b"S").and_then(|o| o.as_name()).ok() == Some(b"JavaScript")
}

fn audit_standards_doc(doc: &Document, is_encrypted: bool) -> Value {
    let mut js_count = 0usize;
    let mut embedded_files = 0usize;
    let mut fonts_detected = 0usize;

    if let Ok(catalog) = doc.catalog() {
        if let Ok(oa) = catalog.get(b"OpenAction") {
            if is_js_action_obj(doc, oa) {
                js_count += 1;
            }
        }
        if catalog.has(b"AA") {
            js_count += 1;
        }
        if let Ok(names_obj) = catalog.get(b"Names") {
            if let Ok(names_dict) = resolve_obj(doc, names_obj).as_dict() {
                if let Ok(js_tree) = names_dict.get(b"JavaScript") {
                    if let Ok(d) = resolve_obj(doc, js_tree).as_dict() {
                        let cnt = d
                            .get(b"Names")
                            .and_then(|o| resolve_obj(doc, o).as_array())
                            .map(|a| a.len() / 2)
                            .unwrap_or(1);
                        js_count += cnt;
                    } else {
                        js_count += 1;
                    }
                }
                if let Ok(ef_tree) = names_dict.get(b"EmbeddedFiles") {
                    if let Ok(d) = resolve_obj(doc, ef_tree).as_dict() {
                        let cnt = d
                            .get(b"Names")
                            .and_then(|o| resolve_obj(doc, o).as_array())
                            .map(|a| a.len() / 2)
                            .unwrap_or(1);
                        embedded_files += cnt;
                    } else {
                        embedded_files += 1;
                    }
                }
            }
        }
    }

    for &page_id in doc.get_pages().values() {
        if let Ok(pd) = doc.get_dictionary(page_id) {
            if pd.has(b"AA") {
                js_count += 1;
            }
            if let Ok(res_obj) = pd.get(b"Resources") {
                if let Ok(res_d) = resolve_obj(doc, res_obj).as_dict() {
                    if let Ok(f_obj) = res_d.get(b"Font") {
                        if let Ok(fd) = resolve_obj(doc, f_obj).as_dict() {
                            fonts_detected += fd.len();
                        }
                    }
                }
            }
            if let Ok(annots_obj) = pd.get(b"Annots") {
                if let Ok(annots) = resolve_obj(doc, annots_obj).as_array() {
                    for a in annots {
                        if let Ok(ad) = resolve_obj(doc, a).as_dict() {
                            if ad.get(b"Subtype").and_then(|o| o.as_name()).ok()
                                == Some(b"FileAttachment")
                            {
                                embedded_files += 1;
                            }
                            let action_is_js = ad
                                .get(b"A")
                                .map(|act| is_js_action_obj(doc, act))
                                .unwrap_or(false);
                            if ad.has(b"AA") || ad.has(b"JS") || ad.has(b"JavaScript") || action_is_js {
                                js_count += 1;
                            }
                        }
                    }
                }
            }
        }
    }

    let has_title = doc
        .trailer
        .get(b"Info")
        .ok()
        .and_then(|o| resolve_obj(doc, o).as_dict().ok())
        .and_then(|d| d.get(b"Title").ok())
        .map(|o| !obj_string_lossy(o).trim().is_empty())
        .unwrap_or(false);

    let has_xmp = doc
        .catalog()
        .ok()
        .and_then(|c| c.get(b"Metadata").ok())
        .map(|m| match resolve_obj(doc, m) {
            Object::Stream(s) => !s.content.is_empty(),
            _ => false,
        })
        .unwrap_or(false);

    let compliant = !is_encrypted && js_count == 0 && embedded_files == 0 && has_title && has_xmp;
    json!({
        "encryption_free": !is_encrypted,
        "js_free": js_count == 0,
        "js_count": js_count,
        "attachments_free": embedded_files == 0,
        "embedded_files": embedded_files,
        "has_title": has_title,
        "has_xmp": has_xmp,
        "fonts_detected": fonts_detected,
        "compliant": compliant,
    })
}

fn apply_standards_core(
    pdf_bytes: &[u8],
    source_name: &str,
    fix_issues: bool,
    password: &str,
) -> Result<(Value, Value, Option<Vec<u8>>), String> {
    let was_enc = Document::load_mem(pdf_bytes)
        .map(|d| d.is_encrypted())
        .unwrap_or(false);
    let mut doc = load_doc(pdf_bytes, password)?;
    let before = audit_standards_doc(&doc, was_enc);

    if !fix_issues {
        return Ok((before.clone(), before, None));
    }

    // Strip catalog JavaScript / EmbeddedFiles / AA / direct or indirect JS OpenAction.
    let names_id = doc
        .catalog()
        .ok()
        .and_then(|c| c.get(b"Names").ok())
        .and_then(|o| o.as_reference().ok());
    if let Some(nid) = names_id {
        if let Ok(nd) = doc.get_dictionary_mut(nid) {
            nd.remove(b"JavaScript");
            nd.remove(b"EmbeddedFiles");
        }
    }
    let cat_id = doc
        .trailer
        .get(b"Root")
        .and_then(|o| o.as_reference())
        .map_err(|_| "Missing PDF Catalog".to_string())?;
    let strip_oa = doc
        .catalog()
        .ok()
        .and_then(|c| c.get(b"OpenAction").ok())
        .map(|oa| is_js_action_obj(&doc, oa))
        .unwrap_or(false);
    if let Ok(cat) = doc.get_dictionary_mut(cat_id) {
        if let Ok(Object::Dictionary(nd)) = cat.get_mut(b"Names") {
            nd.remove(b"JavaScript");
            nd.remove(b"EmbeddedFiles");
        }
        if strip_oa {
            cat.remove(b"OpenAction");
        }
        cat.remove(b"AA");
    }

    // Strip widget/page JS actions (including indirect `/A` JS dicts) and FileAttachment annotations.
    let page_ids: Vec<ObjectId> = doc.get_pages().into_values().collect();
    for pid in page_ids {
        let annot_ids: Vec<ObjectId> = doc
            .get_dictionary(pid)
            .ok()
            .and_then(|pd| pd.get(b"Annots").ok())
            .map(|o| resolve_obj(&doc, o))
            .and_then(|o| o.as_array().ok())
            .map(|arr| arr.iter().filter_map(|i| i.as_reference().ok()).collect())
            .unwrap_or_default();

        let mut keep_ids = Vec::new();
        for aid in annot_ids {
            let is_attach = doc
                .get_dictionary(aid)
                .ok()
                .and_then(|ad| ad.get(b"Subtype").ok())
                .and_then(|s| s.as_name().ok())
                == Some(b"FileAttachment");
            if is_attach {
                continue;
            }
            let strip_a = doc
                .get_dictionary(aid)
                .ok()
                .and_then(|ad| ad.get(b"A").ok())
                .map(|act| is_js_action_obj(&doc, act))
                .unwrap_or(false);
            if let Ok(ad) = doc.get_dictionary_mut(aid) {
                ad.remove(b"AA");
                ad.remove(b"JS");
                ad.remove(b"JavaScript");
                if strip_a {
                    ad.remove(b"A");
                }
            }
            keep_ids.push(Object::Reference(aid));
        }
        if let Ok(pd) = doc.get_dictionary_mut(pid) {
            pd.remove(b"AA");
            if pd.has(b"Annots") {
                if keep_ids.is_empty() {
                    pd.remove(b"Annots");
                } else {
                    pd.set("Annots", Object::Array(keep_ids));
                }
            }
        }
    }

    // Ensure non-empty /Title + archival metadata.
    let info_id = ensure_info_dict(&mut doc);
    let fallback_title = safe_source_stem(source_name, "document");
    if let Ok(info) = doc.get_dictionary_mut(info_id) {
        let cur_title = info
            .get(b"Title")
            .map(obj_string_lossy)
            .unwrap_or_default();
        if cur_title.trim().is_empty() {
            info.set(
                "Title",
                Object::String(fallback_title.into_bytes(), StringFormat::Literal),
            );
        }
        if !info.has(b"Author") {
            info.set(
                "Author",
                Object::String(b"FastMojo Studio".to_vec(), StringFormat::Literal),
            );
        }
        info.set(
            "Subject",
            Object::String(b"PDF/A Archival".to_vec(), StringFormat::Literal),
        );
        info.set(
            "Producer",
            Object::String(b"FastMojo PDF/A Sanitizer".to_vec(), StringFormat::Literal),
        );
    }

    // Inject PDF/A-1B XMP metadata stream.
    let xmp_xml = concat!(
        "<?xpacket begin=\"\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>",
        "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">",
        "<rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">",
        "<rdf:Description rdf:about=\"\" xmlns:pdfaid=\"http://www.aiim.org/pdfa/ns/id/\">",
        "<pdfaid:part>1</pdfaid:part><pdfaid:conformance>B</pdfaid:conformance>",
        "</rdf:Description></rdf:RDF></x:xmpmeta><?xpacket end=\"w\"?>"
    );
    let xmp_id = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "Metadata",
            "Subtype" => "XML",
        },
        xmp_xml.as_bytes().to_vec(),
    ));
    if let Ok(cat) = doc.get_dictionary_mut(cat_id) {
        cat.set("Metadata", xmp_id);
    }
    doc.trailer.remove(b"Encrypt");

    let out_bytes = save_doc_bytes(&mut doc, true)?;
    let check_doc = Document::load_mem(&out_bytes)
        .map_err(|e| format!("Failed re-auditing sanitized PDF: {e}"))?;
    let after = audit_standards_doc(&check_doc, false);
    Ok((before, after, Some(out_bytes)))
}

fn widget_field_type(doc: &Document, dict: &Dictionary) -> &'static str {
    let ft = dict
        .get(b"FT")
        .ok()
        .and_then(|o| resolve_obj(doc, o).as_name().ok())
        .or_else(|| {
            dict.get(b"Parent")
                .ok()
                .and_then(|p| resolve_obj(doc, p).as_dict().ok())
                .and_then(|pd| pd.get(b"FT").ok())
                .and_then(|o| o.as_name().ok())
        });
    let ff = dict.get(b"Ff").and_then(|o| o.as_i64()).unwrap_or(0);
    match ft {
        Some(b"Btn") => {
            if (ff & (1 << 15)) != 0 {
                "radio"
            } else {
                "checkbox"
            }
        }
        Some(b"Ch") => "choice",
        Some(b"Sig") => "signature",
        _ => "text",
    }
}

fn widget_rect(dict: &Dictionary) -> (f64, f64, f64, f64) {
    if let Ok(arr) = dict.get(b"Rect").and_then(|o| o.as_array()) {
        if arr.len() == 4 {
            let x0 = obj_f64(&arr[0]).unwrap_or(0.0);
            let y0 = obj_f64(&arr[1]).unwrap_or(0.0);
            let x1 = obj_f64(&arr[2]).unwrap_or(0.0);
            let y1 = obj_f64(&arr[3]).unwrap_or(0.0);
            return (x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1));
        }
    }
    (0.0, 0.0, 0.0, 0.0)
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn inspect_forms_core(pdf_bytes: &[u8], password: &str) -> Result<Value, String> {
    let doc = load_doc(pdf_bytes, password)?;
    let pages: Vec<ObjectId> = doc.get_pages().into_values().collect();
    let mut fields = Vec::new();
    let mut seen_ids = HashSet::new();

    for (idx, &page_id) in pages.iter().enumerate() {
        let (pw, ph) = page_size(&doc, page_id);
        let annot_ids: Vec<ObjectId> = doc
            .get_dictionary(page_id)
            .ok()
            .and_then(|pd| pd.get(b"Annots").ok())
            .map(|o| resolve_obj(&doc, o))
            .and_then(|o| o.as_array().ok())
            .map(|arr| arr.iter().filter_map(|i| i.as_reference().ok()).collect())
            .unwrap_or_default();

        for aid in annot_ids {
            let Ok(ad) = doc.get_dictionary(aid) else {
                continue;
            };
            if ad.get(b"Subtype").and_then(|o| o.as_name()).ok() != Some(b"Widget") {
                continue;
            }
            seen_ids.insert(aid);
            let kind = widget_field_type(&doc, ad);
            let name = ad
                .get(b"T")
                .ok()
                .map(obj_string_lossy)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("field_{}_{}", idx + 1, fields.len() + 1));
            let raw_val = ad
                .get(b"V")
                .or_else(|_| ad.get(b"AS"))
                .map(|o| obj_string_lossy(resolve_obj(&doc, o)))
                .unwrap_or_default();
            let value = if kind == "checkbox" {
                let norm = raw_val.trim().to_ascii_lowercase();
                if matches!(norm.as_str(), "yes" | "on" | "true" | "1") {
                    "true".to_string()
                } else {
                    "false".to_string()
                }
            } else {
                raw_val
            };
            let (x0, y0, x1, y1) = widget_rect(ad);
            let options: Vec<String> = ad
                .get(b"Opt")
                .ok()
                .and_then(|o| resolve_obj(&doc, o).as_array().ok())
                .map(|arr| arr.iter().map(obj_string_lossy).collect())
                .unwrap_or_default();
            fields.push(json!({
                "name": name,
                "field_type": kind,
                "value": value,
                "page": idx + 1,
                "x_pct": round2((x0 / pw) * 100.0),
                "y_pct": round2(((ph - y1) / ph) * 100.0),
                "w_pct": round2(((x1 - x0) / pw) * 100.0),
                "h_pct": round2(((y1 - y0) / ph) * 100.0),
                "options": options,
            }));
        }
    }

    // Fallback: include AcroForm /Fields not linked in page /Annots.
    if let Ok(acro) = doc
        .catalog()
        .and_then(|c| c.get(b"AcroForm"))
        .map(|o| resolve_obj(&doc, o))
        .and_then(|o| o.as_dict())
    {
        if let Ok(arr) = acro.get(b"Fields").and_then(|o| o.as_array()) {
            for fref in arr {
                let Ok(fid) = fref.as_reference() else {
                    continue;
                };
                if seen_ids.contains(&fid) {
                    continue;
                }
                let Ok(fd) = doc.get_dictionary(fid) else {
                    continue;
                };
                let kind = widget_field_type(&doc, fd);
                let name = fd
                    .get(b"T")
                    .map(obj_string_lossy)
                    .unwrap_or_else(|_| format!("field_{}", fields.len() + 1));
                let raw_val = fd
                    .get(b"V")
                    .map(|o| obj_string_lossy(resolve_obj(&doc, o)))
                    .unwrap_or_default();
                let value = if kind == "checkbox" {
                    let norm = raw_val.trim().to_ascii_lowercase();
                    if matches!(norm.as_str(), "yes" | "on" | "true" | "1") {
                        "true".to_string()
                    } else {
                        "false".to_string()
                    }
                } else {
                    raw_val
                };
                fields.push(json!({
                    "name": name,
                    "field_type": kind,
                    "value": value,
                    "page": 1,
                    "x_pct": 0.0,
                    "y_pct": 0.0,
                    "w_pct": 0.0,
                    "h_pct": 0.0,
                    "options": [],
                }));
            }
        }
    }

    Ok(json!({
        "success": true,
        "page_count": pages.len(),
        "fields": fields,
    }))
}

fn build_widget_ap_stream(doc: &mut Document, kind: &str, value: &str, w: f64, h: f64) -> ObjectId {
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
    });
    let ops = if kind == "checkbox" {
        let checked = matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "true" | "1" | "yes" | "on"
        );
        if checked {
            format!(
                "q 0.95 0.97 1 rg 0.18 0.42 0.88 RG 1 w 0.5 0.5 {:.2} {:.2} re B \
                 0.07 0.14 0.34 RG 1.8 w {:.2} {:.2} m {:.2} {:.2} l {:.2} {:.2} l S Q\n",
                (w - 1.0).max(1.0),
                (h - 1.0).max(1.0),
                w * 0.22,
                h * 0.50,
                w * 0.44,
                h * 0.25,
                w * 0.80,
                h * 0.78
            )
        } else {
            format!(
                "q 0.95 0.97 1 rg 0.18 0.42 0.88 RG 1 w 0.5 0.5 {:.2} {:.2} re B Q\n",
                (w - 1.0).max(1.0),
                (h - 1.0).max(1.0)
            )
        }
    } else {
        format!(
            "q 0.95 0.97 1 rg 0.18 0.42 0.88 RG 1 w 0.5 0.5 {:.2} {:.2} re B \
             0.07 0.14 0.34 rg BT /F1 11 Tf 4 {:.2} Td ({}) Tj ET Q\n",
            (w - 1.0).max(1.0),
            (h - 1.0).max(1.0),
            ((h - 11.0) / 2.0).max(2.0),
            pdf_escape_literal(value)
        )
    };
    doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), (w as f32).into(), (h as f32).into()],
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id } },
        },
        ops.into_bytes(),
    ))
}

fn apply_forms_core(
    pdf_bytes: &[u8],
    fill_values_json: &str,
    new_fields_json: &str,
    flatten: bool,
    password: &str,
) -> Result<(Vec<u8>, usize, usize, usize), String> {
    let fill_values: HashMap<String, Value> =
        serde_json::from_str(if fill_values_json.trim().is_empty() {
            "{}"
        } else {
            fill_values_json
        })
        .map_err(|e| format!("Invalid fill_values_json: {e}"))?;
    let new_fields: Vec<Value> = serde_json::from_str(if new_fields_json.trim().is_empty() {
        "[]"
    } else {
        new_fields_json
    })
    .map_err(|e| format!("Invalid new_fields_json: {e}"))?;

    if fill_values.is_empty() && new_fields.is_empty() && !flatten {
        return Err("Provide field values to fill or add at least one new form field.".to_string());
    }
    if new_fields.len() > MAX_NEW_FORM_FIELDS {
        return Err(format!("Too many new form fields (max {MAX_NEW_FORM_FIELDS})."));
    }

    let mut doc = load_doc(pdf_bytes, password)?;
    let pages: Vec<ObjectId> = doc.get_pages().into_values().collect();
    if pages.is_empty() {
        return Err("PDF contains zero pages.".to_string());
    }
    let total = pages.len();
    let mut updated = 0usize;
    let mut added = 0usize;

    // 1. Update existing widgets matching `fill_values`.
    if !fill_values.is_empty() {
        for &page_id in &pages {
            let annot_ids: Vec<ObjectId> = doc
                .get_dictionary(page_id)
                .ok()
                .and_then(|pd| pd.get(b"Annots").ok())
                .map(|o| resolve_obj(&doc, o))
                .and_then(|o| o.as_array().ok())
                .map(|arr| arr.iter().filter_map(|i| i.as_reference().ok()).collect())
                .unwrap_or_default();

            for aid in annot_ids {
                let (fname, kind, rect) = {
                    let Ok(ad) = doc.get_dictionary(aid) else {
                        continue;
                    };
                    if ad.get(b"Subtype").and_then(|o| o.as_name()).ok() != Some(b"Widget") {
                        continue;
                    }
                    let n = ad.get(b"T").map(obj_string_lossy).unwrap_or_default();
                    let k = widget_field_type(&doc, ad);
                    let r = widget_rect(ad);
                    (n, k, r)
                };
                if let Some(raw_v) = fill_values.get(&fname) {
                    let val_str = match raw_v {
                        Value::String(s) => s.clone(),
                        Value::Bool(b) => if *b { "true" } else { "false" }.to_string(),
                        Value::Null => String::new(),
                        other => other.to_string(),
                    };
                    let ap_id = build_widget_ap_stream(
                        &mut doc,
                        kind,
                        &val_str,
                        (rect.2 - rect.0).max(8.0),
                        (rect.3 - rect.1).max(8.0),
                    );
                    if let Ok(ad) = doc.get_dictionary_mut(aid) {
                        if kind == "checkbox" {
                            let checked = matches!(
                                val_str.trim().to_ascii_lowercase().as_str(),
                                "true" | "1" | "yes" | "on"
                            );
                            let name = if checked { b"Yes".to_vec() } else { b"Off".to_vec() };
                            ad.set("V", Object::Name(name.clone()));
                            ad.set("AS", Object::Name(name));
                        } else {
                            ad.set(
                                "V",
                                Object::String(val_str.into_bytes(), StringFormat::Literal),
                            );
                        }
                        ad.set("AP", dictionary! { "N" => ap_id });
                        updated += 1;
                    }
                }
            }
        }
    }

    // 2. Author new widgets.
    let mut created_ids = Vec::new();
    for nf in &new_fields {
        let pg = nf
            .get("page")
            .and_then(Value::as_u64)
            .unwrap_or(1)
            .clamp(1, total as u64) as usize;
        let page_id = pages[pg - 1];
        let (pw, ph) = page_size(&doc, page_id);
        let kind = nf
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or("text")
            .trim()
            .to_ascii_lowercase();
        let name = nf
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("field_{pg}_{}", added + 1));
        let x_pct = nf.get("x_pct").and_then(Value::as_f64).unwrap_or(12.0).clamp(0.0, 94.0);
        let y_pct = nf.get("y_pct").and_then(Value::as_f64).unwrap_or(20.0).clamp(0.0, 94.0);
        let default_w = if kind == "checkbox" { 4.0 } else { 28.0 };
        let default_h = if kind == "checkbox" { 3.2 } else { 4.5 };
        let w_pct = nf.get("w_pct").and_then(Value::as_f64).unwrap_or(default_w).clamp(2.0, 90.0);
        let h_pct = nf.get("h_pct").and_then(Value::as_f64).unwrap_or(default_h).clamp(2.0, 40.0);
        let val = nf
            .get("value")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();

        let x0 = (x_pct / 100.0) * pw;
        let x1 = ((x_pct + w_pct) / 100.0) * pw;
        let y1 = ph - (y_pct / 100.0) * ph;
        let y0 = ph - ((y_pct + h_pct) / 100.0) * ph;
        let ap_id = build_widget_ap_stream(&mut doc, &kind, &val, (x1 - x0).max(8.0), (y1 - y0).max(8.0));

        let mut widget = dictionary! {
            "Type" => "Annot",
            "Subtype" => "Widget",
            "T" => Object::String(name.into_bytes(), StringFormat::Literal),
            "Rect" => vec![(x0 as f32).into(), (y0 as f32).into(), (x1 as f32).into(), (y1 as f32).into()],
            "F" => 4,
            "P" => page_id,
            "AP" => dictionary! { "N" => ap_id },
        };
        if kind == "checkbox" {
            widget.set("FT", "Btn");
            let checked = matches!(
                val.trim().to_ascii_lowercase().as_str(),
                "true" | "1" | "yes" | "on"
            );
            let st = if checked { b"Yes".to_vec() } else { b"Off".to_vec() };
            widget.set("V", Object::Name(st.clone()));
            widget.set("AS", Object::Name(st));
        } else {
            widget.set("FT", "Tx");
            widget.set("DA", Object::String(b"/Helvetica 11 Tf 0 g".to_vec(), StringFormat::Literal));
            widget.set("V", Object::String(val.into_bytes(), StringFormat::Literal));
        }
        let wid = doc.add_object(Object::Dictionary(widget));
        created_ids.push(wid);

        let mut annots = doc
            .get_dictionary(page_id)
            .ok()
            .and_then(|pd| pd.get(b"Annots").ok())
            .map(|o| resolve_obj(&doc, o))
            .and_then(|o| o.as_array().ok())
            .cloned()
            .unwrap_or_default();
        annots.push(Object::Reference(wid));
        if let Ok(pd) = doc.get_dictionary_mut(page_id) {
            pd.set("Annots", Object::Array(annots));
        }
        added += 1;
    }

    // Update catalog /AcroForm /Fields.
    if !created_ids.is_empty() {
        let cat_id = doc
            .trailer
            .get(b"Root")
            .and_then(|o| o.as_reference())
            .map_err(|_| "Missing PDF Catalog".to_string())?;
        let existing_acro = doc
            .get_dictionary(cat_id)
            .ok()
            .and_then(|c| c.get(b"AcroForm").ok())
            .cloned();
        let mut acro_dict = match existing_acro {
            Some(Object::Reference(rid)) => doc.get_dictionary(rid).cloned().unwrap_or_default(),
            Some(Object::Dictionary(d)) => d,
            _ => Dictionary::new(),
        };
        let mut fields_arr = acro_dict
            .get(b"Fields")
            .and_then(|o| o.as_array())
            .cloned()
            .unwrap_or_default();
        for wid in created_ids {
            fields_arr.push(Object::Reference(wid));
        }
        acro_dict.set("Fields", Object::Array(fields_arr));
        acro_dict.set("NeedAppearances", true);
        let acro_id = doc.add_object(Object::Dictionary(acro_dict));
        if let Ok(cat) = doc.get_dictionary_mut(cat_id) {
            cat.set("AcroForm", acro_id);
        }
    }

    // 3. Optional flatten: draw each widget value directly onto the page and remove widgets.
    if flatten {
        for &page_id in &pages {
            let res_id = ensure_page_resources_dict(&mut doc, page_id);
            ensure_resource_font(&mut doc, res_id, "F_FL1", "Helvetica");
            let annot_ids: Vec<ObjectId> = doc
                .get_dictionary(page_id)
                .ok()
                .and_then(|pd| pd.get(b"Annots").ok())
                .map(|o| resolve_obj(&doc, o))
                .and_then(|o| o.as_array().ok())
                .map(|arr| arr.iter().filter_map(|i| i.as_reference().ok()).collect())
                .unwrap_or_default();
            let mut keep = Vec::new();
            let mut ops = String::new();
            for aid in annot_ids {
                let Ok(ad) = doc.get_dictionary(aid) else {
                    continue;
                };
                if ad.get(b"Subtype").and_then(|o| o.as_name()).ok() != Some(b"Widget") {
                    keep.push(Object::Reference(aid));
                    continue;
                }
                let kind = widget_field_type(&doc, ad);
                let val = ad
                    .get(b"V")
                    .or_else(|_| ad.get(b"AS"))
                    .map(|o| obj_string_lossy(resolve_obj(&doc, o)))
                    .unwrap_or_default();
                let (x0, y0, x1, y1) = widget_rect(ad);
                let (w, h) = ((x1 - x0).max(1.0), (y1 - y0).max(1.0));
                if kind == "checkbox" {
                    let checked = matches!(
                        val.trim().to_ascii_lowercase().as_str(),
                        "true" | "1" | "yes" | "on"
                    );
                    ops.push_str(&format!(
                        "q 0.95 0.97 1 rg 0.18 0.42 0.88 RG 1 w {x0:.2} {y0:.2} {w:.2} {h:.2} re B "
                    ));
                    if checked {
                        ops.push_str(&format!(
                            "0.07 0.14 0.34 RG 1.8 w {:.2} {:.2} m {:.2} {:.2} l {:.2} {:.2} l S ",
                            x0 + w * 0.22,
                            y0 + h * 0.50,
                            x0 + w * 0.44,
                            y0 + h * 0.25,
                            x0 + w * 0.80,
                            y0 + h * 0.78
                        ));
                    }
                    ops.push_str("Q\n");
                } else {
                    ops.push_str(&format!(
                        "q 0.95 0.97 1 rg 0.18 0.42 0.88 RG 1 w {x0:.2} {y0:.2} {w:.2} {h:.2} re B \
                         0.07 0.14 0.34 rg BT /F_FL1 11 Tf {:.2} {:.2} Td ({}) Tj ET Q\n",
                        x0 + 4.0,
                        y0 + ((h - 11.0) / 2.0).max(2.0),
                        pdf_escape_literal(&val)
                    ));
                }
            }
            if !ops.is_empty() {
                append_page_overlay(&mut doc, page_id, ops.into_bytes());
            }
            if let Ok(pd) = doc.get_dictionary_mut(page_id) {
                if keep.is_empty() {
                    pd.remove(b"Annots");
                } else {
                    pd.set("Annots", Object::Array(keep));
                }
            }
        }
        if let Ok(cat_id) = doc.trailer.get(b"Root").and_then(|o| o.as_reference()) {
            if let Ok(cat) = doc.get_dictionary_mut(cat_id) {
                cat.remove(b"AcroForm");
            }
        }
    }

    let bytes = save_doc_bytes(&mut doc, true)?;
    Ok((bytes, total, updated, added))
}

fn find_last_startxref(pdf_bytes: &[u8]) -> usize {
    let tail_start = pdf_bytes.len().saturating_sub(256);
    let tail = String::from_utf8_lossy(&pdf_bytes[tail_start..]);
    if let Some(pos) = tail.rfind("startxref") {
        let rest = &tail[pos + "startxref".len()..];
        for tok in rest.split_whitespace() {
            if let Ok(val) = tok.parse::<usize>() {
                return val;
            }
        }
    }
    0
}

fn utc_pdf_dates() -> (String, String) {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    // Civil date conversion (Howard Hinnant algorithm) — zero external time crate needed.
    let days = (secs / 86_400) as i64;
    let tod = secs % 86_400;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let yr = if m <= 2 { y + 1 } else { y };
    let hh = tod / 3_600;
    let mm = (tod % 3_600) / 60;
    let ss = tod % 60;
    (
        format!("D:{yr:04}{m:02}{d:02}{hh:02}{mm:02}{ss:02}+00'00'"),
        format!("{yr:04}-{m:02}-{d:02} {hh:02}:{mm:02} UTC"),
    )
}

fn write_pdf_object(out: &mut Vec<u8>, obj: &Object) {
    match obj {
        Object::Null => out.extend_from_slice(b"null"),
        Object::Boolean(b) => out.extend_from_slice(if *b { b"true" } else { b"false" }),
        Object::Integer(i) => out.extend_from_slice(i.to_string().as_bytes()),
        Object::Real(f) => out.extend_from_slice(format!("{f}").as_bytes()),
        Object::Name(n) => {
            out.push(b'/');
            for &b in n {
                if (0x21..=0x7E).contains(&b)
                    && !matches!(b, b'#' | b'/' | b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'%')
                {
                    out.push(b);
                } else {
                    out.extend_from_slice(format!("#{b:02X}").as_bytes());
                }
            }
        }
        Object::String(bytes, StringFormat::Hexadecimal) => {
            out.push(b'<');
            out.extend_from_slice(hex::encode_upper(bytes).as_bytes());
            out.push(b'>');
        }
        Object::String(bytes, StringFormat::Literal) => {
            out.push(b'(');
            for &b in bytes {
                match b {
                    b'\\' => out.extend_from_slice(b"\\\\"),
                    b'(' => out.extend_from_slice(b"\\("),
                    b')' => out.extend_from_slice(b"\\)"),
                    _ => out.push(b),
                }
            }
            out.push(b')');
        }
        Object::Array(items) => {
            out.push(b'[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(b' ');
                }
                write_pdf_object(out, item);
            }
            out.push(b']');
        }
        Object::Dictionary(dict) => {
            out.extend_from_slice(b"<< ");
            for (k, v) in dict.iter() {
                write_pdf_object(out, &Object::Name(k.clone()));
                out.push(b' ');
                write_pdf_object(out, v);
                out.push(b' ');
            }
            out.extend_from_slice(b">>");
        }
        Object::Reference(id) => {
            out.extend_from_slice(format!("{} {} R", id.0, id.1).as_bytes());
        }
        Object::Stream(_) => out.extend_from_slice(b"null"),
    }
}

#[allow(clippy::too_many_arguments)]
fn sign_pdf_core(
    pdf_bytes: &[u8],
    pfx_bytes: Option<&[u8]>,
    signer_name: &str,
    reason: &str,
    location: &str,
    page_num: i64,
    x_pct: f64,
    y_pct: f64,
    password: &str,
) -> Result<(Vec<u8>, String, String, usize), String> {
    if pfx_bytes.is_some() {
        return Err(
            "PKCS#12 (.pfx) import is not supported in pure-Rust Android build; omit pfx_file to sign with a local ECDSA P-256 key."
                .to_string(),
        );
    }

    let resolved_cn = if signer_name.trim().is_empty() {
        "FastMojo Local Signer"
    } else {
        signer_name.trim()
    }
    .to_string();
    let (pdf_date, display_date) = utc_pdf_dates();

    // 1. Stamp visible certificate seal on target page.
    let mut doc = load_doc(pdf_bytes, password)?;
    let pages: Vec<ObjectId> = doc.get_pages().into_values().collect();
    if pages.is_empty() {
        return Err("PDF contains zero pages.".to_string());
    }
    let total = pages.len();
    let pg = page_num.clamp(1, total as i64) as usize;
    let page_id = pages[pg - 1];
    let (pw, ph) = page_size(&doc, page_id);
    let res_id = ensure_page_resources_dict(&mut doc, page_id);
    ensure_resource_font(&mut doc, res_id, "F_SG1", "Helvetica");
    ensure_resource_font(&mut doc, res_id, "F_SG2", "Helvetica-Bold");

    let rx = ((x_pct / 100.0) * pw).clamp(12.0, (pw - 180.0).max(12.0));
    let ry_top = ((y_pct / 100.0) * ph).clamp(12.0, (ph - 58.0).max(12.0));
    let ry = (ph - ry_top - 50.0).max(12.0);
    let cn_clip: String = resolved_cn.chars().take(24).collect();
    let reason_clip: String = if reason.trim().is_empty() { "Approved" } else { reason.trim() }
        .chars()
        .take(28)
        .collect();
    let seal_ops = format!(
        "q 0.95 0.97 1 rg 0.15 0.39 0.92 RG 1.1 w {rx:.2} {ry:.2} 172 50 re B \
         0.07 0.14 0.34 rg BT /F_SG2 8.2 Tf {:.2} {:.2} Td (Digitally signed: {}) Tj ET \
         0.24 0.30 0.42 rg BT /F_SG1 7.3 Tf {:.2} {:.2} Td (Reason: {}) Tj ET \
         0.35 0.41 0.52 rg BT /F_SG1 7.0 Tf {:.2} {:.2} Td (Date: {}) Tj ET Q\n",
        rx + 7.0,
        ry + 36.0,
        pdf_escape_literal(&cn_clip),
        rx + 7.0,
        ry + 23.0,
        pdf_escape_literal(&reason_clip),
        rx + 7.0,
        ry + 11.0,
        pdf_escape_literal(&display_date)
    );
    append_page_overlay(&mut doc, page_id, seal_ops.into_bytes());

    let root_id = doc
        .trailer
        .get(b"Root")
        .and_then(|o| o.as_reference())
        .map_err(|_| "Missing PDF Catalog".to_string())?;
    let root_obj = root_id.0;
    let mut catalog_clone = doc
        .catalog()
        .map_err(|_| "Missing PDF Catalog".to_string())?
        .clone();
    let mut acro_clone = catalog_clone
        .get(b"AcroForm")
        .ok()
        .and_then(|o| resolve_obj(&doc, o).as_dict().ok())
        .cloned()
        .unwrap_or_default();
    // `sign_pdf_core` writes an unencrypted base document; drop any stale `/Encrypt` entry first.
    doc.trailer.remove(b"Encrypt");
    let trailer_clone = doc.trailer.clone();

    let base_bytes = save_doc_bytes(&mut doc, true)?;
    let prev_xref = find_last_startxref(&base_bytes);
    let next_obj = doc.max_id.saturating_add(1);
    let sig_obj = next_obj;
    let field_obj = next_obj + 1;

    // 2. Append ISO 32000 `/Type /Sig` incremental update preserving Catalog & valid classic Trailer keys.
    let br_placeholder = "0 0000000000 0000000000 0000000000";
    let contents_placeholder = "0".repeat(SIG_CONTENTS_HEX_LEN);

    let sig_dict_bytes = format!(
        "\n{sig_obj} 0 obj\n\
         << /Type /Sig /Filter /Adobe.PPKLite /SubFilter /FastMojo.ECDSA.SHA256 \
         /ByteRange [{br_placeholder}] \
         /Contents <{contents_placeholder}> \
         /Name ({}) \
         /Reason ({}) \
         /Location ({}) \
         /M ({pdf_date}) >>\nendobj\n",
        pdf_escape_literal(&resolved_cn),
        pdf_escape_literal(reason),
        pdf_escape_literal(location)
    )
    .into_bytes();

    let field_dict_bytes = format!(
        "{field_obj} 0 obj\n\
         << /Type /Annot /Subtype /Widget /FT /Sig \
         /T (FastMojoCertSig_{sig_obj}) \
         /F 132 /Rect [0 0 0 0] /V {sig_obj} 0 R >>\nendobj\n"
    )
    .into_bytes();

    let mut fields_arr = acro_clone
        .get(b"Fields")
        .and_then(|o| o.as_array())
        .cloned()
        .unwrap_or_default();
    fields_arr.push(Object::Reference((field_obj, 0)));
    acro_clone.set("Fields", Object::Array(fields_arr));
    acro_clone.set("SigFlags", 3);
    catalog_clone.set("AcroForm", Object::Dictionary(acro_clone));

    let mut root_dict_bytes = format!("{root_obj} 0 obj\n").into_bytes();
    write_pdf_object(&mut root_dict_bytes, &Object::Dictionary(catalog_clone));
    root_dict_bytes.extend_from_slice(b"\nendobj\n");

    let body_start = base_bytes.len();
    let sig_offset = body_start + 1;
    let field_offset = body_start + sig_dict_bytes.len();
    let root_offset = field_offset + field_dict_bytes.len();

    let mut draft = Vec::with_capacity(base_bytes.len() + 4096);
    draft.extend_from_slice(&base_bytes);
    draft.extend_from_slice(&sig_dict_bytes);
    draft.extend_from_slice(&field_dict_bytes);
    draft.extend_from_slice(&root_dict_bytes);

    let xref_offset = draft.len();
    let total_size = root_obj.max(field_obj) + 1;
    let mut incr_trailer = trailer_clone;
    // Strip PDF 1.5+ cross-reference stream keys and `/Encrypt` so the classic `trailer` stays valid.
    for key in [
        b"Type".as_slice(),
        b"W".as_slice(),
        b"Index".as_slice(),
        b"Filter".as_slice(),
        b"DecodeParms".as_slice(),
        b"Length".as_slice(),
        b"XRefStm".as_slice(),
        b"Encrypt".as_slice(),
    ] {
        incr_trailer.remove(key);
    }
    incr_trailer.set("Size", total_size as i64);
    incr_trailer.set("Root", Object::Reference(root_id));
    incr_trailer.set("Prev", prev_xref as i64);
    let mut trailer_bytes = Vec::new();
    write_pdf_object(&mut trailer_bytes, &Object::Dictionary(incr_trailer));

    let xref = format!(
        "xref\n\
         {root_obj} 1\n{root_offset:010} 00000 n \n\
         {sig_obj} 2\n{sig_offset:010} 00000 n \n{field_offset:010} 00000 n \n\
         trailer\n{}\n\
         startxref\n{xref_offset}\n%%EOF\n",
        String::from_utf8_lossy(&trailer_bytes)
    );
    draft.extend_from_slice(xref.as_bytes());

    let c_key = b"/Contents <";
    let c_key_rel = draft[body_start..]
        .windows(c_key.len())
        .position(|w| w == c_key)
        .ok_or_else(|| "Failed locating /Contents placeholder".to_string())?;
    let contents_start = body_start + c_key_rel + b"/Contents ".len();
    let contents_end = contents_start + 1 + SIG_CONTENTS_HEX_LEN + 1;

    let tail_len = draft.len().saturating_sub(contents_end);
    let br_values = format!("0 {contents_start:010} {contents_end:010} {tail_len:010}");
    let br_needle = format!("/ByteRange [{br_placeholder}]");
    let br_rel = draft[body_start..]
        .windows(br_needle.len())
        .position(|w| w == br_needle.as_bytes())
        .ok_or_else(|| "Failed locating /ByteRange placeholder".to_string())?;
    let br_pos = body_start + br_rel;
    let br_patched = format!("/ByteRange [{br_values}]");
    draft[br_pos..br_pos + br_patched.len()].copy_from_slice(br_patched.as_bytes());

    // 3. Stream the exact `/ByteRange` slices through SHA-256 + ECDSA P-256 prehash sign (zero 100 MiB clone).
    let mut hasher = Sha256::new();
    hasher.update(&draft[..contents_start]);
    hasher.update(&draft[contents_end..]);
    let digest = hasher.finalize();

    let priv_bytes = random_bytes::<32>()?;
    let signing_key = SigningKey::from_bytes((&priv_bytes).into())
        .map_err(|e| format!("Failed generating P-256 signing key: {e}"))?;
    let verifying_key = VerifyingKey::from(&signing_key);
    let pub_sec1 = verifying_key.to_encoded_point(false);
    let sig: Signature = signing_key
        .sign_prehash(&digest)
        .map_err(|e| format!("ECDSA P-256 prehash signing failed: {e}"))?;
    let sig_der = sig.to_der();

    let mut payload = Vec::with_capacity(SIG_MAGIC.len() + 65 + 32 + 2 + sig_der.as_bytes().len());
    payload.extend_from_slice(SIG_MAGIC);
    payload.extend_from_slice(pub_sec1.as_bytes()); // 65 bytes uncompressed SEC1 point
    payload.extend_from_slice(&digest); // 32 bytes SHA-256
    let der_len = sig_der.as_bytes().len() as u16;
    payload.extend_from_slice(&der_len.to_be_bytes());
    payload.extend_from_slice(sig_der.as_bytes());

    let sig_hex = hex::encode_upper(&payload);
    if sig_hex.len() > SIG_CONTENTS_HEX_LEN {
        return Err("ECDSA signature exceeded reserved PDF /Contents buffer.".to_string());
    }
    let mut padded = vec![b'0'; SIG_CONTENTS_HEX_LEN];
    padded[..sig_hex.len()].copy_from_slice(sig_hex.as_bytes());
    draft[contents_start + 1..contents_end - 1].copy_from_slice(&padded);

    Ok((draft, resolved_cn, display_date, total))
}

fn verify_signature_envelope(pdf_bytes: &[u8], br: &[usize], contents_raw: &[u8]) -> bool {
    if br.len() != 4 {
        return false;
    }
    let (a, b, c, d) = (br[0], br[1], br[2], br[3]);
    if a != 0
        || b == 0
        || b.checked_add(2).is_none_or(|min_c| min_c > c)
        || c > pdf_bytes.len()
        || c.checked_add(d) != Some(pdf_bytes.len())
    {
        return false;
    }
    // Bind the `/ByteRange` gap strictly to `<HEX...>` matching `/Contents` with zero-only padding.
    if pdf_bytes[b] != b'<' || pdf_bytes[c - 1] != b'>' {
        return false;
    }
    let gap_hex = &pdf_bytes[b + 1..c - 1];
    if gap_hex.is_empty() || !gap_hex.len().is_multiple_of(2) {
        return false;
    }
    let Ok(gap_bytes) = hex::decode(gap_hex) else {
        return false;
    };
    if gap_bytes != contents_raw {
        return false;
    }

    // Payload layout: SIG_MAGIC(7) | pubkey_sec1(65) | sha256(32) | der_len(2) | der_sig(der_len) | 0x00*
    let min_len = SIG_MAGIC.len() + 65 + 32 + 2;
    if gap_bytes.len() < min_len || &gap_bytes[..SIG_MAGIC.len()] != SIG_MAGIC {
        return false;
    }
    let mut off = SIG_MAGIC.len();
    let pub_bytes = &gap_bytes[off..off + 65];
    off += 65;
    let expected_digest = &gap_bytes[off..off + 32];
    off += 32;
    let der_len = u16::from_be_bytes([gap_bytes[off], gap_bytes[off + 1]]) as usize;
    off += 2;
    if gap_bytes.len() < off + der_len || der_len == 0 {
        return false;
    }
    let sig_der = &gap_bytes[off..off + der_len];
    if !gap_bytes[off + der_len..].iter().all(|&byte| byte == 0) {
        return false;
    }

    let mut hasher = Sha256::new();
    hasher.update(&pdf_bytes[a..a + b]);
    hasher.update(&pdf_bytes[c..c + d]);
    let actual_digest = hasher.finalize();
    if actual_digest.as_slice().ct_eq(expected_digest).unwrap_u8() != 1 {
        return false;
    }

    let Ok(vk) = VerifyingKey::from_sec1_bytes(pub_bytes) else {
        return false;
    };
    let Ok(sig) = Signature::from_der(sig_der) else {
        return false;
    };
    vk.verify_prehash(&actual_digest, &sig).is_ok()
}

fn inspect_signatures_core(pdf_bytes: &[u8], password: &str) -> Result<Value, String> {
    let doc = load_doc(pdf_bytes, password)?;
    let fields: Vec<Object> = doc
        .catalog()
        .ok()
        .and_then(|c| c.get(b"AcroForm").ok())
        .map(|o| resolve_obj(&doc, o))
        .and_then(|o| o.as_dict().ok())
        .and_then(|ad| ad.get(b"Fields").ok())
        .and_then(|o| o.as_array().ok())
        .cloned()
        .unwrap_or_default();

    let mut sigs = Vec::new();
    for f_obj in &fields {
        let Ok(fd) = resolve_obj(&doc, f_obj).as_dict() else {
            continue;
        };
        if fd.get(b"FT").and_then(|o| o.as_name()).ok() != Some(b"Sig") {
            continue;
        }
        let Ok(v_obj) = fd.get(b"V") else {
            continue;
        };
        let Ok(vd) = resolve_obj(&doc, v_obj).as_dict() else {
            continue;
        };
        let br: Vec<usize> = vd
            .get(b"ByteRange")
            .and_then(|o| o.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|i| i.as_i64().ok())
                    .filter(|&v| v >= 0)
                    .map(|v| v as usize)
                    .collect()
            })
            .unwrap_or_default();
        let contents_raw: Vec<u8> = match vd.get(b"Contents") {
            Ok(Object::String(bytes, _)) => bytes.clone(),
            _ => Vec::new(),
        };
        let intact = verify_signature_envelope(pdf_bytes, &br, &contents_raw);
        sigs.push(json!({
            "field": fd.get(b"T").map(obj_string_lossy).unwrap_or_else(|_| "Signature".to_string()),
            "signer": vd.get(b"Name").map(obj_string_lossy).unwrap_or_default(),
            "reason": vd.get(b"Reason").map(obj_string_lossy).unwrap_or_default(),
            "location": vd.get(b"Location").map(obj_string_lossy).unwrap_or_default(),
            "signed_at": vd.get(b"M").map(obj_string_lossy).unwrap_or_default(),
            "intact": intact,
        }));
    }

    Ok(json!({
        "success": true,
        "count": sigs.len(),
        "signatures": sigs,
    }))
}

fn decode_image_or_data_url(
    image_bytes: Option<Vec<u8>>,
    data_url: &str,
) -> Result<Vec<u8>, String> {
    if let Some(b) = image_bytes {
        if !b.is_empty() {
            return Ok(b);
        }
    }
    let trimmed = data_url.trim();
    if trimmed.is_empty() {
        return Err("No image or signature drawing provided.".to_string());
    }
    let payload = if trimmed.to_ascii_lowercase().starts_with("data:") {
        trimmed.split_once(',').map(|(_, p)| p).unwrap_or(trimmed)
    } else {
        trimmed
    };
    BASE64_STD
        .decode(payload.trim())
        .map_err(|e| format!("Invalid signature data URL: {e}"))
}

// ==========================================
// Axum HTTP Handlers (16 Pure-Rust routes)
// ==========================================

/// `POST /api/pdf/merge`
pub async fn pdf_merge(State(state): State<AppState>, multipart: Multipart) -> Response {
    let (converted_dir, _, _) = match pdf_state_ctx(&state) {
        Ok(c) => c,
        Err(e) => return pdf_err_json(e),
    };
    let form = match parse_pdf_multipart(multipart, &[], true).await {
        Ok(f) => f,
        Err((_, msg)) => return pdf_err_json(msg),
    };
    if form.multi_files.len() < 2 {
        return pdf_err_json("Select at least 2 PDF files to merge.");
    }
    let output_name = form.field("output_name").to_string();
    let files = form.multi_files;

    let out = tokio::task::spawn_blocking(move || -> Result<Value, String> {
        let (filename, dest) = safe_output_path(&converted_dir, &output_name, "Merged_Document", "pdf")?;
        let mut sources = Vec::with_capacity(files.len());
        for (_name, raw) in &files {
            let doc = load_doc(raw, "")?;
            let count = doc.get_pages().len();
            let plan: Vec<(usize, i32)> = (0..count).map(|i| (i, 0)).collect();
            sources.push((raw.as_slice(), String::new(), plan));
        }
        let (mut merged, total) = build_selected_pages_doc(&sources)?;
        let bytes = save_doc_bytes(&mut merged, true)?;
        fs::write(&dest, bytes).map_err(|e| format!("Failed writing merged PDF: {e}"))?;
        Ok(json!({ "success": true, "filename": filename, "pages": total }))
    })
    .await
    .unwrap_or_else(|e| Err(format!("Merge failed: {e}")));

    match out {
        Ok(v) => Json(v).into_response(),
        Err(e) => pdf_err_json(e),
    }
}

/// `POST /api/pdf/organize`
pub async fn pdf_organize(State(state): State<AppState>, multipart: Multipart) -> Response {
    let (converted_dir, _, _) = match pdf_state_ctx(&state) {
        Ok(c) => c,
        Err(e) => return pdf_err_json(e),
    };
    let mut form = match parse_pdf_multipart(multipart, &["file"], false).await {
        Ok(f) => f,
        Err((_, msg)) => return pdf_err_json(msg),
    };
    let Some((src_name, bytes)) = form.take_file("file") else {
        return pdf_err_json("Missing PDF file upload.");
    };
    let pages_spec = form.field("pages_spec").to_string();
    let rotate_deg = form.field_i64("rotate_deg", 0).rem_euclid(360) as i32;
    let output_name = form.field("output_name").to_string();
    let default_stem = format!("{}_edited", safe_source_stem(&src_name, "document"));

    let out = tokio::task::spawn_blocking(move || -> Result<Value, String> {
        let (filename, dest) = safe_output_path(&converted_dir, &output_name, &default_stem, "pdf")?;
        let src_doc = load_doc(&bytes, "")?;
        let total_src = src_doc.get_pages().len();
        let selected = parse_page_spec(&pages_spec, total_src, true);
        let plan: Vec<(usize, i32)> = selected.into_iter().map(|i| (i, rotate_deg)).collect();
        let (mut out_doc, pages) = build_selected_pages_doc(&[(&bytes, String::new(), plan)])?;
        let out_bytes = save_doc_bytes(&mut out_doc, true)?;
        fs::write(&dest, out_bytes).map_err(|e| format!("Failed writing PDF: {e}"))?;
        Ok(json!({ "success": true, "filename": filename, "pages": pages }))
    })
    .await
    .unwrap_or_else(|e| Err(format!("Organize failed: {e}")));

    match out {
        Ok(v) => Json(v).into_response(),
        Err(e) => pdf_err_json(e),
    }
}

/// `POST /api/pdf/page-numbers`
pub async fn pdf_page_numbers(State(state): State<AppState>, multipart: Multipart) -> Response {
    let (converted_dir, _, _) = match pdf_state_ctx(&state) {
        Ok(c) => c,
        Err(e) => return pdf_err_json(e),
    };
    let mut form = match parse_pdf_multipart(multipart, &["file"], false).await {
        Ok(f) => f,
        Err((_, msg)) => return pdf_err_json(msg),
    };
    let Some((src_name, bytes)) = form.take_file("file") else {
        return pdf_err_json("Missing PDF file upload.");
    };
    let position = if form.field("position").is_empty() {
        "bottom-center".to_string()
    } else {
        form.field("position").to_string()
    };
    let template = if form.field("template").is_empty() {
        "Page {n} of {total}".to_string()
    } else {
        form.field("template").to_string()
    };
    let start_num = form.field_i64("start_num", 1);
    let font_size = form.field_i64("font_size", 10);
    let watermark = form.field("watermark").to_string();
    let output_name = form.field("output_name").to_string();
    let default_stem = format!("{}_numbered", safe_source_stem(&src_name, "document"));

    let out = tokio::task::spawn_blocking(move || -> Result<Value, String> {
        let (filename, dest) = safe_output_path(&converted_dir, &output_name, &default_stem, "pdf")?;
        let (out_bytes, total) = apply_page_numbers_core(
            &bytes,
            &position,
            &template,
            start_num,
            font_size,
            &watermark,
            "",
        )?;
        fs::write(&dest, out_bytes).map_err(|e| format!("Failed writing PDF: {e}"))?;
        Ok(json!({ "success": true, "filename": filename, "pages": total }))
    })
    .await
    .unwrap_or_else(|e| Err(format!("page-numbers failed: {e}")));

    match out {
        Ok(v) => Json(v).into_response(),
        Err(e) => pdf_err_json(e),
    }
}

/// `POST /api/pdf/stamp-image`
pub async fn pdf_stamp_image(State(state): State<AppState>, multipart: Multipart) -> Response {
    let (converted_dir, _, _) = match pdf_state_ctx(&state) {
        Ok(c) => c,
        Err(e) => return pdf_err_json(e),
    };
    let mut form = match parse_pdf_multipart(multipart, &["file", "image"], false).await {
        Ok(f) => f,
        Err((_, msg)) => return pdf_err_json(msg),
    };
    let Some((src_name, pdf_bytes)) = form.take_file("file") else {
        return pdf_err_json("Missing PDF file upload.");
    };
    let img_bytes = form.take_file("image").map(|(_, b)| b);
    let sig_url = form.field("signature_data_url").to_string();
    let page_spec = if form.field("page_spec").is_empty() {
        "last".to_string()
    } else {
        form.field("page_spec").to_string()
    };
    let x_pct = form.field_f64("x_pct", 65.0).clamp(0.0, 95.0);
    let y_pct = form.field_f64("y_pct", 78.0).clamp(0.0, 95.0);
    let width_pct = form.field_f64("width_pct", 24.0).clamp(4.0, 85.0);
    let caption = form.field("caption").to_string();
    let remove_white = form.field_bool("remove_white_bg", true);
    let output_name = form.field("output_name").to_string();
    let default_stem = format!("{}_signed", safe_source_stem(&src_name, "document"));

    let out = tokio::task::spawn_blocking(move || -> Result<Value, String> {
        let (filename, dest) = safe_output_path(&converted_dir, &output_name, &default_stem, "pdf")?;
        let raw_img = decode_image_or_data_url(img_bytes, &sig_url)?;
        let decoded = cap_image_dim(decode_image_bounded(&raw_img)?, MAX_STAMP_DIM);
        drop(raw_img);
        let mut rgba = decoded.into_rgba8();
        if remove_white {
            for px in rgba.pixels_mut() {
                if px[0] >= 228 && px[1] >= 228 && px[2] >= 228 {
                    px[3] = 0;
                }
            }
        }
        let (iw, ih) = rgba.dimensions();
        let aspect = ih.max(1) as f64 / iw.max(1) as f64;
        let pixel_count = (iw as usize).saturating_mul(ih as usize);
        let mut rgb_raw = Vec::with_capacity(pixel_count.saturating_mul(3));
        let mut alpha_raw = Vec::with_capacity(pixel_count);
        for px in rgba.as_raw().as_chunks::<4>().0 {
            rgb_raw.extend_from_slice(&[px[0], px[1], px[2]]);
            alpha_raw.push(px[3]);
        }
        drop(rgba);
        let rgb_z = zlib_compress(&rgb_raw)?;
        drop(rgb_raw);
        let alpha_z = zlib_compress(&alpha_raw)?;
        drop(alpha_raw);

        let mut doc = load_doc(&pdf_bytes, "")?;
        let pages: Vec<ObjectId> = doc.get_pages().into_values().collect();
        let targets: HashSet<usize> = parse_page_spec(&page_spec, pages.len(), false)
            .into_iter()
            .collect();

        let smask_id = doc.add_object(Stream::new(
            dictionary! {
                "Type" => "XObject",
                "Subtype" => "Image",
                "Width" => iw as i64,
                "Height" => ih as i64,
                "ColorSpace" => "DeviceGray",
                "BitsPerComponent" => 8,
                "Filter" => "FlateDecode",
            },
            alpha_z,
        ));
        let img_id = doc.add_object(Stream::new(
            dictionary! {
                "Type" => "XObject",
                "Subtype" => "Image",
                "Width" => iw as i64,
                "Height" => ih as i64,
                "ColorSpace" => "DeviceRGB",
                "BitsPerComponent" => 8,
                "SMask" => smask_id,
                "Filter" => "FlateDecode",
            },
            rgb_z,
        ));

        for (idx, &page_id) in pages.iter().enumerate() {
            if !targets.contains(&idx) {
                continue;
            }
            let (pw, ph) = page_size(&doc, page_id);
            let res_id = ensure_page_resources_dict(&mut doc, page_id);
            ensure_resource_xobject(&mut doc, res_id, "ImFMSig", img_id);
            let draw_w = pw * (width_pct / 100.0);
            let draw_h = draw_w * aspect;
            let x = pw * (x_pct / 100.0);
            let y = (ph - ph * (y_pct / 100.0) - draw_h).max(8.0);
            let mut ops = format!("q {draw_w:.2} 0 0 {draw_h:.2} {x:.2} {y:.2} cm /ImFMSig Do Q\n");
            let cap = caption.trim();
            if !cap.is_empty() {
                ensure_resource_font(&mut doc, res_id, "F_SIGCAP", "Helvetica");
                ops.push_str(&format!(
                    "q 0.20 0.24 0.30 rg BT /F_SIGCAP 8 Tf {x:.2} {:.2} Td ({}) Tj ET Q\n",
                    (y - 10.0).max(4.0),
                    pdf_escape_literal(cap)
                ));
            }
            append_page_overlay(&mut doc, page_id, ops.into_bytes());
        }

        let out_bytes = save_doc_bytes(&mut doc, true)?;
        fs::write(&dest, out_bytes).map_err(|e| format!("Failed writing stamped PDF: {e}"))?;
        Ok(json!({
            "success": true,
            "filename": filename,
            "pages_stamped": targets.len(),
        }))
    })
    .await
    .unwrap_or_else(|e| Err(format!("stamp-image failed: {e}")));

    match out {
        Ok(v) => Json(v).into_response(),
        Err(e) => pdf_err_json(e),
    }
}

/// `POST /api/pdf/annotate-text`
pub async fn pdf_annotate_text(State(state): State<AppState>, multipart: Multipart) -> Response {
    let (converted_dir, _, _) = match pdf_state_ctx(&state) {
        Ok(c) => c,
        Err(e) => return pdf_err_json(e),
    };
    let mut form = match parse_pdf_multipart(multipart, &["file"], false).await {
        Ok(f) => f,
        Err((_, msg)) => return pdf_err_json(msg),
    };
    let Some((src_name, bytes)) = form.take_file("file") else {
        return pdf_err_json("Missing PDF file upload.");
    };
    let text = form.field("text").to_string();
    if text.trim().is_empty() {
        return pdf_err_json("Enter text content to place on the PDF.");
    }
    let page_num = form.field_i64("page_num", 1);
    let x_pct = form.field_f64("x_pct", 12.0).clamp(0.0, 95.0);
    let y_pct = form.field_f64("y_pct", 15.0).clamp(0.0, 95.0);
    let font_size = form.field_i64("font_size", 12).clamp(7, 48) as f64;
    let color_hex = if form.field("color_hex").is_empty() {
        "#111827".to_string()
    } else {
        form.field("color_hex").to_string()
    };
    let whiteout = form.field_bool("whiteout_bg", false);
    let output_name = form.field("output_name").to_string();
    let default_stem = format!("{}_updated", safe_source_stem(&src_name, "document"));

    let out = tokio::task::spawn_blocking(move || -> Result<Value, String> {
        let (filename, dest) = safe_output_path(&converted_dir, &output_name, &default_stem, "pdf")?;
        let mut doc = load_doc(&bytes, "")?;
        let pages: Vec<ObjectId> = doc.get_pages().into_values().collect();
        if pages.is_empty() {
            return Err("PDF contains zero pages.".to_string());
        }
        let target_idx = page_num.saturating_sub(1).clamp(0, pages.len() as i64 - 1) as usize;
        let page_id = pages[target_idx];
        let (pw, ph) = page_size(&doc, page_id);
        let res_id = ensure_page_resources_dict(&mut doc, page_id);
        ensure_resource_font(&mut doc, res_id, "F_ANN", "Helvetica");

        let lines: Vec<&str> = text.lines().collect();
        let x = pw * (x_pct / 100.0);
        let y_top = ph - (ph * (y_pct / 100.0));
        let (r, g, b) = parse_hex_color(&color_hex, (0.067, 0.094, 0.153));
        let mut ops = String::from("q\n");
        if whiteout {
            let max_len = lines.iter().map(|l| l.len()).max().unwrap_or(1);
            let box_w = (max_len as f64 * font_size * 0.56 + 12.0).max(40.0);
            let box_h = lines.len().max(1) as f64 * (font_size * 1.3) + 8.0;
            ops.push_str(&format!(
                "1 1 1 rg {:.2} {:.2} {box_w:.2} {box_h:.2} re f\n",
                x - 4.0,
                y_top - box_h + font_size
            ));
        }
        ops.push_str(&format!("{r:.3} {g:.3} {b:.3} rg BT /F_ANN {font_size:.1} Tf\n"));
        let mut cur_y = y_top - font_size;
        for line in lines {
            ops.push_str(&format!(
                "1 0 0 1 {x:.2} {cur_y:.2} Tm ({}) Tj\n",
                pdf_escape_literal(line)
            ));
            cur_y -= font_size * 1.3;
        }
        ops.push_str("ET Q\n");
        append_page_overlay(&mut doc, page_id, ops.into_bytes());

        let out_bytes = save_doc_bytes(&mut doc, true)?;
        fs::write(&dest, out_bytes).map_err(|e| format!("Failed writing PDF: {e}"))?;
        Ok(json!({
            "success": true,
            "filename": filename,
            "annotated_page": target_idx + 1,
        }))
    })
    .await
    .unwrap_or_else(|e| Err(format!("annotate-text failed: {e}")));

    match out {
        Ok(v) => Json(v).into_response(),
        Err(e) => pdf_err_json(e),
    }
}

/// `POST /api/pdf/apply-cards`
pub async fn pdf_apply_cards(State(state): State<AppState>, multipart: Multipart) -> Response {
    let (converted_dir, _, _) = match pdf_state_ctx(&state) {
        Ok(c) => c,
        Err(e) => return pdf_err_json(e),
    };
    let mut form = match parse_pdf_multipart(multipart, &["file"], false).await {
        Ok(f) => f,
        Err((_, msg)) => return pdf_err_json(msg),
    };
    let Some((src_name, bytes)) = form.take_file("file") else {
        return pdf_err_json("Missing PDF file upload.");
    };
    let cards_json = form.field("cards_json").to_string();
    let password = form.field("password").to_string();
    let output_name = form.field("output_name").to_string();
    let default_stem = format!("{}_workbench", safe_source_stem(&src_name, "document"));

    let out = tokio::task::spawn_blocking(move || -> Result<Value, String> {
        let cards: Vec<Value> = serde_json::from_str(&cards_json)
            .map_err(|e| format!("Invalid cards_json: {e}"))?;
        if cards.is_empty() {
            return Err("Keep at least 1 page card before saving.".to_string());
        }
        if cards.len() > MAX_CARDS_COUNT {
            return Err(format!("Too many page cards (max {MAX_CARDS_COUNT})."));
        }
        let (filename, dest) = safe_output_path(&converted_dir, &output_name, &default_stem, "pdf")?;
        let src_doc = load_doc(&bytes, &password)?;
        let total_src = src_doc.get_pages().len();
        let mut plan = Vec::new();
        for card in &cards {
            let sp = card.get("source_page").and_then(Value::as_u64).unwrap_or(0) as usize;
            if sp < 1 || sp > total_src {
                continue;
            }
            let rot = card
                .get("rotate")
                .and_then(Value::as_i64)
                .unwrap_or(0)
                .rem_euclid(360) as i32;
            plan.push((sp - 1, rot));
        }
        let (mut out_doc, written) = build_selected_pages_doc(&[(&bytes, password, plan)])?;
        let out_bytes = save_doc_bytes(&mut out_doc, true)?;
        fs::write(&dest, out_bytes).map_err(|e| format!("Failed writing PDF: {e}"))?;
        Ok(json!({ "success": true, "filename": filename, "pages": written }))
    })
    .await
    .unwrap_or_else(|e| Err(format!("apply-cards failed: {e}")));

    match out {
        Ok(v) => Json(v).into_response(),
        Err(e) => pdf_err_json(e),
    }
}

/// `POST /api/pdf/markup`
pub async fn pdf_markup(State(state): State<AppState>, multipart: Multipart) -> Response {
    let (converted_dir, _, _) = match pdf_state_ctx(&state) {
        Ok(c) => c,
        Err(e) => return pdf_err_json(e),
    };
    let mut form = match parse_pdf_multipart(multipart, &["file"], false).await {
        Ok(f) => f,
        Err((_, msg)) => return pdf_err_json(msg),
    };
    let Some((src_name, bytes)) = form.take_file("file") else {
        return pdf_err_json("Missing PDF file upload.");
    };
    let items_json = form.field("items_json").to_string();
    let password = form.field("password").to_string();
    let output_name = form.field("output_name").to_string();
    let default_stem = format!("{}_markup", safe_source_stem(&src_name, "document"));

    let out = tokio::task::spawn_blocking(move || -> Result<Value, String> {
        let (filename, dest) = safe_output_path(&converted_dir, &output_name, &default_stem, "pdf")?;
        let (out_bytes, pages_stamped) = apply_markup_core(&bytes, &items_json, &password)?;
        fs::write(&dest, out_bytes).map_err(|e| format!("Failed writing PDF: {e}"))?;
        Ok(json!({
            "success": true,
            "filename": filename,
            "pages_stamped": pages_stamped,
        }))
    })
    .await
    .unwrap_or_else(|e| Err(format!("markup failed: {e}")));

    match out {
        Ok(v) => Json(v).into_response(),
        Err(e) => pdf_err_json(e),
    }
}

/// `POST /api/pdf/security-meta`
pub async fn pdf_security_meta(State(state): State<AppState>, multipart: Multipart) -> Response {
    let (converted_dir, _, _) = match pdf_state_ctx(&state) {
        Ok(c) => c,
        Err(e) => return pdf_err_json(e),
    };
    let mut form = match parse_pdf_multipart(multipart, &["file"], false).await {
        Ok(f) => f,
        Err((_, msg)) => return pdf_err_json(msg),
    };
    let Some((src_name, bytes)) = form.take_file("file") else {
        return pdf_err_json("Missing PDF file upload.");
    };
    let title = form.field("title").to_string();
    let author = form.field("author").to_string();
    let subject = form.field("subject").to_string();
    let cur_pwd = form.field("current_password").to_string();
    let new_pwd = form.field("new_password").to_string();
    let remove_pwd = form.field_bool("remove_password", false);
    let clean_rewrite = form.field_bool("clean_rewrite", false);
    let output_name = form.field("output_name").to_string();
    let default_stem = format!("{}_secured", safe_source_stem(&src_name, "document"));

    let out = tokio::task::spawn_blocking(move || -> Result<Value, String> {
        let (filename, dest) = safe_output_path(&converted_dir, &output_name, &default_stem, "pdf")?;
        let (out_bytes, page_count) = apply_security_meta_core(
            &bytes,
            SecurityMetaOptions {
                title: &title,
                author: &author,
                subject: &subject,
                current_password: &cur_pwd,
                new_password: &new_pwd,
                remove_password: remove_pwd,
                clean_rewrite,
            },
        )?;
        fs::write(&dest, out_bytes).map_err(|e| format!("Failed writing PDF: {e}"))?;
        Ok(json!({ "success": true, "filename": filename, "pages": page_count }))
    })
    .await
    .unwrap_or_else(|e| Err(format!("security-meta failed: {e}")));

    match out {
        Ok(v) => Json(v).into_response(),
        Err(e) => pdf_err_json(e),
    }
}

/// `POST /api/pdf/split-zip`
pub async fn pdf_split_zip(State(state): State<AppState>, multipart: Multipart) -> Response {
    let (converted_dir, config_home, _) = match pdf_state_ctx(&state) {
        Ok(c) => c,
        Err(e) => return pdf_err_json(e),
    };
    let mut form = match parse_pdf_multipart(multipart, &["file"], false).await {
        Ok(f) => f,
        Err((_, msg)) => return pdf_err_json(msg),
    };
    let Some((src_name, bytes)) = form.take_file("file") else {
        return pdf_err_json("Missing PDF file upload.");
    };
    let chunk_size = form.field_i64("chunk_size", 1).max(1) as usize;
    let password = form.field("password").to_string();
    let output_name = form.field("output_name").to_string();
    let base_stem = safe_source_stem(&src_name, "split");
    let default_zip_stem = format!("{base_stem}_split");

    let out = tokio::task::spawn_blocking(move || -> Result<Value, String> {
        let (zip_name, zip_dest) = safe_output_path(&converted_dir, &output_name, &default_zip_stem, "zip")?;
        let src_doc = load_doc(&bytes, &password)?;
        let src_pages: Vec<ObjectId> = src_doc.get_pages().into_values().collect();
        let total = src_pages.len();
        if total == 0 {
            return Err("PDF contains zero pages.".to_string());
        }
        let step = chunk_size.clamp(1, total);

        let guard = PdfTempGuard::new(&config_home, "pdf_split", "zip")?;
        let mut parts_created = 0usize;
        {
            let file = File::create(&guard.path).map_err(|e| format!("Failed creating ZIP: {e}"))?;
            let mut zw = ZipWriter::new(BufWriter::new(file));
            let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
            let mut start = 0usize;
            while start < total {
                let end = (start + step).min(total);
                let indices: Vec<usize> = (start..end).collect();
                let mut part_doc = extract_pages_subset(&src_doc, &src_pages, &indices)?;
                let part_bytes = save_doc_bytes(&mut part_doc, true)?;
                let label = if step == 1 {
                    format!("p{:02}", start + 1)
                } else {
                    format!("p{:02}-{:02}", start + 1, end)
                };
                zw.start_file(format!("{base_stem}_{label}.pdf"), opts)
                    .map_err(|e| format!("ZIP entry error: {e}"))?;
                zw.write_all(&part_bytes)
                    .map_err(|e| format!("ZIP write error: {e}"))?;
                parts_created += 1;
                start = end;
            }
            zw.finish().map_err(|e| format!("ZIP finish error: {e}"))?;
        }
        if fs::rename(&guard.path, &zip_dest).is_err() {
            fs::copy(&guard.path, &zip_dest).map_err(|e| format!("Failed publishing ZIP: {e}"))?;
        }
        Ok(json!({ "success": true, "filename": zip_name, "pages": parts_created }))
    })
    .await
    .unwrap_or_else(|e| Err(format!("split-zip failed: {e}")));

    match out {
        Ok(v) => Json(v).into_response(),
        Err(e) => pdf_err_json(e),
    }
}

/// `POST /api/pdf/compress`
pub async fn pdf_compress(State(state): State<AppState>, multipart: Multipart) -> Response {
    let (converted_dir, _, _) = match pdf_state_ctx(&state) {
        Ok(c) => c,
        Err(e) => return pdf_err_json(e),
    };
    let mut form = match parse_pdf_multipart(multipart, &["file"], false).await {
        Ok(f) => f,
        Err((_, msg)) => return pdf_err_json(msg),
    };
    let Some((src_name, bytes)) = form.take_file("file") else {
        return pdf_err_json("Missing PDF file upload.");
    };
    let password = form.field("password").to_string();
    let output_name = form.field("output_name").to_string();
    let default_stem = format!("{}_compressed", safe_source_stem(&src_name, "document"));
    let orig_len = bytes.len();

    let out = tokio::task::spawn_blocking(move || -> Result<Value, String> {
        let (filename, dest) = safe_output_path(&converted_dir, &output_name, &default_stem, "pdf")?;
        let mut doc = load_doc(&bytes, &password)?;
        let pages = doc.get_pages().len();
        let compressed = save_doc_bytes(&mut doc, true)?;
        let comp_len = compressed.len();
        fs::write(&dest, compressed).map_err(|e| format!("Failed writing PDF: {e}"))?;
        Ok(json!({
            "success": true,
            "filename": filename,
            "pages": pages,
            "original_bytes": orig_len,
            "compressed_bytes": comp_len,
        }))
    })
    .await
    .unwrap_or_else(|e| Err(format!("compress failed: {e}")));

    match out {
        Ok(v) => Json(v).into_response(),
        Err(e) => pdf_err_json(e),
    }
}

/// `POST /api/pdf/forms/inspect`
pub async fn pdf_forms_inspect(multipart: Multipart) -> Response {
    let mut form = match parse_pdf_multipart(multipart, &["file"], false).await {
        Ok(f) => f,
        Err((_, msg)) => return pdf_err_json(msg),
    };
    let Some((_src, bytes)) = form.take_file("file") else {
        return pdf_err_json("Missing PDF file upload.");
    };
    let password = form.field("password").to_string();
    let out = tokio::task::spawn_blocking(move || inspect_forms_core(&bytes, &password))
        .await
        .unwrap_or_else(|e| Err(format!("forms/inspect failed: {e}")));
    match out {
        Ok(v) => Json(v).into_response(),
        Err(e) => pdf_err_json(e),
    }
}

/// `POST /api/pdf/forms/apply`
pub async fn pdf_forms_apply(State(state): State<AppState>, multipart: Multipart) -> Response {
    let (converted_dir, _, _) = match pdf_state_ctx(&state) {
        Ok(c) => c,
        Err(e) => return pdf_err_json(e),
    };
    let mut form = match parse_pdf_multipart(multipart, &["file"], false).await {
        Ok(f) => f,
        Err((_, msg)) => return pdf_err_json(msg),
    };
    let Some((src_name, bytes)) = form.take_file("file") else {
        return pdf_err_json("Missing PDF file upload.");
    };
    let fill_json = form.field("fill_values_json").to_string();
    let new_json = form.field("new_fields_json").to_string();
    let flatten = form.field_bool("flatten", false);
    let password = form.field("password").to_string();
    let output_name = form.field("output_name").to_string();
    let default_stem = format!("{}_form", safe_source_stem(&src_name, "document"));

    let out = tokio::task::spawn_blocking(move || -> Result<Value, String> {
        let (filename, dest) = safe_output_path(&converted_dir, &output_name, &default_stem, "pdf")?;
        let (out_bytes, total, updated, added) =
            apply_forms_core(&bytes, &fill_json, &new_json, flatten, &password)?;
        fs::write(&dest, out_bytes).map_err(|e| format!("Failed writing PDF: {e}"))?;
        Ok(json!({
            "success": true,
            "filename": filename,
            "pages": total,
            "fields_updated": updated,
            "fields_added": added,
        }))
    })
    .await
    .unwrap_or_else(|e| Err(format!("forms/apply failed: {e}")));

    match out {
        Ok(v) => Json(v).into_response(),
        Err(e) => pdf_err_json(e),
    }
}

/// `POST /api/pdf/cert/sign`
pub async fn pdf_cert_sign(State(state): State<AppState>, multipart: Multipart) -> Response {
    let (converted_dir, _, _) = match pdf_state_ctx(&state) {
        Ok(c) => c,
        Err(e) => return pdf_err_json(e),
    };
    let mut form = match parse_pdf_multipart(multipart, &["file", "pfx_file"], false).await {
        Ok(f) => f,
        Err((_, msg)) => return pdf_err_json(msg),
    };
    let Some((src_name, bytes)) = form.take_file("file") else {
        return pdf_err_json("Missing PDF file upload.");
    };
    let pfx_bytes = form.take_file("pfx_file").map(|(_, b)| b);
    let signer_name = form.field("signer_name").to_string();
    let reason = if form.field("reason").is_empty() {
        "Approved".to_string()
    } else {
        form.field("reason").to_string()
    };
    let location = if form.field("location").is_empty() {
        "Local Device".to_string()
    } else {
        form.field("location").to_string()
    };
    let page_num = form.field_i64("page_num", 1);
    let x_pct = form.field_f64("x_pct", 60.0);
    let y_pct = form.field_f64("y_pct", 80.0);
    let password = form.field("password").to_string();
    let output_name = form.field("output_name").to_string();
    let default_stem = format!("{}_cert_signed", safe_source_stem(&src_name, "document"));

    let out = tokio::task::spawn_blocking(move || -> Result<Value, String> {
        let (filename, dest) = safe_output_path(&converted_dir, &output_name, &default_stem, "pdf")?;
        let (signed_bytes, cn, signed_at, pages) = sign_pdf_core(
            &bytes,
            pfx_bytes.as_deref(),
            &signer_name,
            &reason,
            &location,
            page_num,
            x_pct,
            y_pct,
            &password,
        )?;
        fs::write(&dest, signed_bytes).map_err(|e| format!("Failed writing signed PDF: {e}"))?;
        Ok(json!({
            "success": true,
            "filename": filename,
            "signer": cn,
            "reason": reason,
            "signed_at": signed_at,
            "pages": pages,
        }))
    })
    .await
    .unwrap_or_else(|e| Err(format!("cert/sign failed: {e}")));

    match out {
        Ok(v) => Json(v).into_response(),
        Err(e) => pdf_err_json(e),
    }
}

/// `POST /api/pdf/cert/inspect`
pub async fn pdf_cert_inspect(multipart: Multipart) -> Response {
    let mut form = match parse_pdf_multipart(multipart, &["file"], false).await {
        Ok(f) => f,
        Err((_, msg)) => return pdf_err_json(msg),
    };
    let Some((_src, bytes)) = form.take_file("file") else {
        return pdf_err_json("Missing PDF file upload.");
    };
    let password = form.field("password").to_string();
    let out = tokio::task::spawn_blocking(move || inspect_signatures_core(&bytes, &password))
        .await
        .unwrap_or_else(|e| Err(format!("cert/inspect failed: {e}")));
    match out {
        Ok(v) => Json(v).into_response(),
        Err(e) => pdf_err_json(e),
    }
}

/// `POST /api/pdf/standards`
pub async fn pdf_standards(State(state): State<AppState>, multipart: Multipart) -> Response {
    let (converted_dir, _, _) = match pdf_state_ctx(&state) {
        Ok(c) => c,
        Err(e) => return pdf_err_json(e),
    };
    let mut form = match parse_pdf_multipart(multipart, &["file"], false).await {
        Ok(f) => f,
        Err((_, msg)) => return pdf_err_json(msg),
    };
    let Some((src_name, bytes)) = form.take_file("file") else {
        return pdf_err_json("Missing PDF file upload.");
    };
    let fix_issues = form.field_bool("fix_issues", true);
    let password = form.field("password").to_string();
    let output_name = form.field("output_name").to_string();
    let default_stem = format!("{}_pdfa", safe_source_stem(&src_name, "document"));

    let out = tokio::task::spawn_blocking(move || -> Result<Value, String> {
        let (before, after, fixed_bytes) =
            apply_standards_core(&bytes, &src_name, fix_issues, &password)?;
        if let Some(out_bytes) = fixed_bytes {
            let (filename, dest) =
                safe_output_path(&converted_dir, &output_name, &default_stem, "pdf")?;
            fs::write(&dest, out_bytes).map_err(|e| format!("Failed writing PDF: {e}"))?;
            Ok(json!({
                "success": true,
                "fixed": true,
                "filename": filename,
                "before": before,
                "after": after,
            }))
        } else {
            Ok(json!({
                "success": true,
                "fixed": false,
                "filename": Value::Null,
                "before": before,
                "after": after,
            }))
        }
    })
    .await
    .unwrap_or_else(|e| Err(format!("standards failed: {e}")));

    match out {
        Ok(v) => Json(v).into_response(),
        Err(e) => pdf_err_json(e),
    }
}

/// `POST /api/pdf/guided-pipeline`
pub async fn pdf_guided_pipeline(State(state): State<AppState>, multipart: Multipart) -> Response {
    let (converted_dir, config_home, ocr_hook) = match pdf_state_ctx(&state) {
        Ok(c) => c,
        Err(e) => return pdf_err_json(e),
    };
    let mut form = match parse_pdf_multipart(multipart, &["file"], false).await {
        Ok(f) => f,
        Err((_, msg)) => return pdf_err_json(msg),
    };
    let Some((src_name, mut working)) = form.take_file("file") else {
        return pdf_err_json("Missing PDF file upload.");
    };
    let steps_json = form.field("steps_json").to_string();
    let mut cur_pwd = form.field("password").to_string();
    let output_name = form.field("output_name").to_string();
    let default_stem = format!("{}_guided", safe_source_stem(&src_name, "document"));

    let out = tokio::task::spawn_blocking(move || -> Result<Value, String> {
        let steps: Vec<Value> = serde_json::from_str(&steps_json)
            .map_err(|e| format!("Invalid steps_json: {e}"))?;
        if steps.is_empty() {
            return Err("Select at least one guided action step.".to_string());
        }
        if steps.len() > MAX_PIPELINE_STEPS {
            return Err(format!("Too many pipeline steps (max {MAX_PIPELINE_STEPS})."));
        }
        let (filename, dest) = safe_output_path(&converted_dir, &output_name, &default_stem, "pdf")?;
        let mut log = Vec::new();

        for step in &steps {
            let op = step
                .get("op")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            match op.as_str() {
                "stamp" => {
                    let lbl = step.get("text").and_then(Value::as_str).unwrap_or("CONFIDENTIAL");
                    let col = step.get("color").and_then(Value::as_str).unwrap_or("#dc2626");
                    let items = json!([{
                        "kind": "stamp",
                        "page": 1,
                        "x_pct": 64,
                        "y_pct": 6,
                        "w_pct": 28,
                        "h_pct": 7,
                        "color": col,
                        "text": lbl,
                    }]);
                    let (next, _) = apply_markup_core(&working, &items.to_string(), &cur_pwd)?;
                    working = next;
                    cur_pwd.clear();
                    log.push(format!("Stamped '{lbl}'"));
                }
                "page_numbers" => {
                    let pos = step.get("position").and_then(Value::as_str).unwrap_or("bottom-center");
                    let tpl = step.get("template").and_then(Value::as_str).unwrap_or("Page {n} of {total}");
                    let wm = step.get("watermark").and_then(Value::as_str).unwrap_or("");
                    let (next, _) = apply_page_numbers_core(&working, pos, tpl, 1, 10, wm, &cur_pwd)?;
                    working = next;
                    cur_pwd.clear();
                    log.push("Added page numbers".to_string());
                }
                "watermark" => {
                    let wm = step.get("text").or_else(|| step.get("watermark")).and_then(Value::as_str).unwrap_or("DRAFT");
                    let (next, _) = apply_page_numbers_core(&working, "bottom-center", "", 1, 10, wm, &cur_pwd)?;
                    working = next;
                    cur_pwd.clear();
                    log.push(format!("Applied watermark '{wm}'"));
                }
                "standards" => {
                    let (_, _, out_opt) = apply_standards_core(&working, &src_name, true, &cur_pwd)?;
                    if let Some(next) = out_opt {
                        working = next;
                        cur_pwd.clear();
                    }
                    log.push("Applied PDF/A archival cleanup".to_string());
                }
                "compress" => {
                    let mut doc = load_doc(&working, &cur_pwd)?;
                    working = save_doc_bytes(&mut doc, true)?;
                    cur_pwd.clear();
                    log.push("Compressed & garbage-collected".to_string());
                }
                "encrypt" => {
                    let new_pwd = step.get("password").and_then(Value::as_str).unwrap_or("").trim();
                    if !new_pwd.is_empty() {
                        let (next, _) = apply_security_meta_core(
                            &working,
                            SecurityMetaOptions {
                                title: "",
                                author: "",
                                subject: "",
                                current_password: &cur_pwd,
                                new_password: new_pwd,
                                remove_password: false,
                                clean_rewrite: true,
                            },
                        )?;
                        working = next;
                        cur_pwd = new_pwd.to_string();
                        log.push("Encrypted with AES-256".to_string());
                    }
                }
                "ocr" => {
                    let seq = PIPE_OCR_SEQ.fetch_add(1, Ordering::Relaxed);
                    let unique_stem = format!("pipe_ocr_{}_{}", std::process::id(), seq);
                    let expected_path = config_home.join(format!("{unique_stem}.pdf"));
                    struct RemoveOnDrop(std::path::PathBuf);
                    impl Drop for RemoveOnDrop {
                        fn drop(&mut self) {
                            let _ = fs::remove_file(&self.0);
                        }
                    }
                    let _cleanup = RemoveOnDrop(expected_path.clone());
                    let res = run_ocr_core(
                        &config_home,
                        &config_home,
                        &ocr_hook,
                        &src_name,
                        &working,
                        "pdf",
                        &unique_stem,
                        &cur_pwd,
                    )?;
                    if let Some(tmp_name) = res.get("filename").and_then(Value::as_str) {
                        let tmp_path = config_home.join(tmp_name);
                        if let Ok(next) = fs::read(&tmp_path) {
                            working = next;
                            cur_pwd.clear();
                        }
                        if tmp_path != expected_path {
                            let _ = fs::remove_file(tmp_path);
                        }
                    }
                    log.push("Ran offline OCR".to_string());
                }
                _ => {}
            }
        }

        if log.is_empty() {
            return Err("No valid pipeline operations were executed.".to_string());
        }
        fs::write(&dest, working).map_err(|e| format!("Failed writing pipeline PDF: {e}"))?;
        Ok(json!({
            "success": true,
            "filename": filename,
            "steps_applied": log,
        }))
    })
    .await
    .unwrap_or_else(|e| Err(format!("guided-pipeline failed: {e}")));

    match out {
        Ok(v) => Json(v).into_response(),
        Err(e) => pdf_err_json(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zlib_zeros(total_bytes: usize) -> Vec<u8> {
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::best());
        let chunk = [0u8; 64 * 1024];
        let mut remaining = total_bytes;
        while remaining > 0 {
            let n = remaining.min(chunk.len());
            enc.write_all(&chunk[..n]).expect("write zeros chunk");
            remaining -= n;
        }
        enc.finish().expect("finish zlib stream")
    }

    #[test]
    fn decompress_stream_strict_rejects_flate_bomb_without_oom() {
        let bomb_bytes = zlib_zeros((MAX_DECOMPRESSED_STREAM_BYTES as usize) + 1024);
        assert!(bomb_bytes.len() < 256 * 1024, "expected tiny compressed bomb");

        let bomb = Stream::new(dictionary! { "Filter" => "FlateDecode" }, bomb_bytes.clone());
        let err = decompress_stream_strict(&bomb).expect_err("FlateDecode bomb must fail closed");
        assert!(err.contains("limit"), "unexpected error message: {err}");

        // With DecodeParms present, the cap must still trip before invoking lopdf's predictor path.
        let bomb_parms = Stream::new(
            dictionary! {
                "Filter" => "FlateDecode",
                "DecodeParms" => dictionary! { "Predictor" => 12, "Columns" => 4 },
            },
            bomb_bytes,
        );
        let err_parms = decompress_stream_strict(&bomb_parms)
            .expect_err("FlateDecode+DecodeParms bomb must fail closed");
        assert!(err_parms.contains("limit"), "unexpected error message: {err_parms}");

        // Valid small FlateDecode stream still round-trips cleanly.
        let payload = b"BT /F1 12 Tf (SAFE) Tj ET".to_vec();
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
        enc.write_all(&payload).unwrap();
        let ok_stream = Stream::new(dictionary! { "Filter" => "FlateDecode" }, enc.finish().unwrap());
        assert_eq!(decompress_stream_strict(&ok_stream).unwrap(), payload);
    }

    #[test]
    fn decompress_stream_strict_rejects_chained_flate_bomb() {
        let inner = zlib_zeros((MAX_DECOMPRESSED_STREAM_BYTES as usize) + 1024);
        let mut outer_enc = ZlibEncoder::new(Vec::new(), Compression::best());
        outer_enc.write_all(&inner).unwrap();
        let chained = Stream::new(
            dictionary! { "Filter" => vec![Object::Name(b"FlateDecode".to_vec()), Object::Name(b"FlateDecode".to_vec())] },
            outer_enc.finish().unwrap(),
        );
        let err = decompress_stream_strict(&chained).expect_err("chained FlateDecode bomb must fail");
        assert!(err.contains("limit"), "unexpected error message: {err}");
    }

    fn png_up_encode(rows: &[&[u8]]) -> (Vec<u8>, Vec<u8>) {
        let cols = rows[0].len();
        let mut expected = Vec::with_capacity(rows.len() * cols);
        let mut encoded = Vec::with_capacity(rows.len() * (cols + 1));
        let mut prev = vec![0u8; cols];
        for row in rows {
            expected.extend_from_slice(row);
            encoded.push(2); // PNG Up predictor
            for c in 0..cols {
                encoded.push(row[c].wrapping_sub(prev[c]));
            }
            prev.copy_from_slice(row);
        }
        (expected, encoded)
    }

    fn ascii85_encode(data: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(data.len() * 5 / 4 + 4);
        for chunk in data.chunks(4) {
            let mut block = [0u8; 4];
            block[..chunk.len()].copy_from_slice(chunk);
            let mut val = u32::from_be_bytes(block);
            if chunk.len() == 4 && val == 0 {
                out.push(b'z');
                continue;
            }
            let mut digits = [0u8; 5];
            for d in digits.iter_mut().rev() {
                *d = (val % 85) as u8 + b'!';
                val /= 85;
            }
            out.extend_from_slice(&digits[..chunk.len() + 1]);
        }
        out.extend_from_slice(b"~>");
        out
    }

    #[test]
    fn decompress_stream_strict_flate_predictor_round_trip() {
        let rows: [&[u8]; 3] = [&[10, 20, 30, 40], &[15, 25, 35, 50], &[15, 22, 40, 45]];
        let (expected, predicted) = png_up_encode(&rows);
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
        enc.write_all(&predicted).unwrap();
        let stream = Stream::new(
            dictionary! {
                "Filter" => "FlateDecode",
                "DecodeParms" => dictionary! { "Predictor" => 12, "Columns" => 4 },
            },
            enc.finish().unwrap(),
        );
        assert_eq!(decompress_stream_strict(&stream).unwrap(), expected);
    }

    #[test]
    fn decompress_stream_strict_ascii85_flate_array_decode_parms_round_trip() {
        let rows: [&[u8]; 3] = [&[10, 20, 30, 40], &[15, 25, 35, 50], &[15, 22, 40, 45]];
        let (expected, predicted) = png_up_encode(&rows);
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
        enc.write_all(&predicted).unwrap();
        let a85 = ascii85_encode(&enc.finish().unwrap());
        let stream = Stream::new(
            dictionary! {
                "Filter" => vec![
                    Object::Name(b"ASCII85Decode".to_vec()),
                    Object::Name(b"FlateDecode".to_vec()),
                ],
                "DecodeParms" => vec![
                    Object::Null,
                    Object::Dictionary(dictionary! { "Predictor" => 12, "Columns" => 4 }),
                ],
            },
            a85,
        );
        assert_eq!(decompress_stream_strict(&stream).unwrap(), expected);
    }
}
