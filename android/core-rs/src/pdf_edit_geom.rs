//! Low-level `lopdf` document I/O, page-spec parsing, geometry/box inheritance, and object helpers
//! shared by `pdf_edit`.

use lopdf::{Dictionary, Document, Object, ObjectId};

pub(crate) fn load_doc(pdf_bytes: &[u8], password: &str) -> Result<Document, String> {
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

pub(crate) fn save_doc_bytes(doc: &mut Document, compress: bool) -> Result<Vec<u8>, String> {
    if compress {
        doc.prune_objects();
        doc.compress();
    }
    let mut out = Vec::new();
    doc.save_to(&mut out)
        .map_err(|e| format!("Failed serializing PDF: {e}"))?;
    Ok(out)
}

pub(crate) fn parse_page_spec(spec: &str, total_pages: usize, ordered: bool) -> Vec<usize> {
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

pub(crate) fn page_mediabox(doc: &Document, page_id: ObjectId) -> (f64, f64, f64, f64) {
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

pub(crate) fn inherited_cropbox(doc: &Document, page_id: ObjectId) -> Option<(f64, f64, f64, f64)> {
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

pub(crate) fn page_crop_or_mediabox(doc: &Document, page_id: ObjectId) -> (f64, f64, f64, f64) {
    inherited_cropbox(doc, page_id).unwrap_or_else(|| page_mediabox(doc, page_id))
}

pub(crate) fn page_rotation(doc: &Document, page_id: ObjectId) -> i64 {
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

pub(crate) fn inherited_resources_dict(doc: &Document, page_id: ObjectId) -> Dictionary {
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
pub(crate) fn display_pct_to_user_rect(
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

pub(crate) fn page_size(doc: &Document, page_id: ObjectId) -> (f64, f64) {
    let (x0, y0, x1, y1) = page_mediabox(doc, page_id);
    ((x1 - x0).max(1.0), (y1 - y0).max(1.0))
}

pub(crate) fn obj_f64(obj: &Object) -> Option<f64> {
    match obj {
        Object::Integer(i) => Some(*i as f64),
        Object::Real(f) => Some(*f as f64),
        _ => None,
    }
}

pub(crate) fn obj_string_lossy(obj: &Object) -> String {
    match obj {
        Object::String(bytes, _) => decode_pdf_text_string(bytes),
        Object::Name(bytes) => String::from_utf8_lossy(bytes).into_owned(),
        Object::Integer(i) => i.to_string(),
        Object::Real(f) => f.to_string(),
        Object::Boolean(b) => if *b { "true" } else { "false" }.to_string(),
        _ => String::new(),
    }
}

pub(crate) fn decode_pdf_text_string(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xFE, 0xFF]) && bytes.len() >= 4 {
        let mut units = Vec::with_capacity((bytes.len() - 2) / 2);
        for chunk in bytes[2..].as_chunks::<2>().0 {
            units.push(u16::from_be_bytes([chunk[0], chunk[1]]));
        }
        return String::from_utf16_lossy(&units);
    }
    bytes.iter().map(|&b| b as char).collect()
}

pub(crate) fn resolve_obj<'a>(doc: &'a Document, obj: &'a Object) -> &'a Object {
    match obj {
        Object::Reference(id) => doc.get_object(*id).unwrap_or(obj),
        _ => obj,
    }
}
