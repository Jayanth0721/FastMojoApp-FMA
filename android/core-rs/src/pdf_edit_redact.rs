//! PDF content-stream redaction engine, zlib/stream decompression, and matrix helpers
//! shared by pdf_edit.

use std::collections::{BTreeMap, HashSet};
use std::io::{Read, Write};

use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use flate2::Compression;
use lopdf::content::{Content, Operation};
use lopdf::{Dictionary, Document, Object, ObjectId, Stream};

use crate::pdf_edit_geom::{obj_f64, resolve_obj};

pub(crate) const MAX_REDACT_FORM_DEPTH: u8 = 4;
pub(crate) const MAX_DECOMPRESSED_STREAM_BYTES: u64 = 64 * 1024 * 1024; // 64 MiB

pub(crate) fn zlib_compress(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
    use std::io::Write;
    enc.write_all(bytes)
        .map_err(|e| format!("Zlib compress failed: {e}"))?;
    enc.finish()
        .map_err(|e| format!("Zlib finish failed: {e}"))
}

pub(crate) fn approx_char_width(byte: u8, font_size: f64) -> f64 {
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

pub(crate) fn mul_mat(a: [f64; 6], b: [f64; 6]) -> [f64; 6] {
    [
        a[0] * b[0] + a[1] * b[2],
        a[0] * b[1] + a[1] * b[3],
        a[2] * b[0] + a[3] * b[2],
        a[2] * b[1] + a[3] * b[3],
        a[4] * b[0] + a[5] * b[2] + b[4],
        a[4] * b[1] + a[5] * b[3] + b[5],
    ]
}

pub(crate) fn transform_pt(x: f64, y: f64, m: [f64; 6]) -> (f64, f64) {
    (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5])
}

pub(crate) fn rects_overlap(a: (f64, f64, f64, f64), b: (f64, f64, f64, f64)) -> bool {
    a.0 < b.2 && a.2 > b.0 && a.1 < b.3 && a.3 > b.1
}

pub(crate) fn collect_cid_fonts(doc: &Document, resources: &Dictionary) -> HashSet<Vec<u8>> {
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

pub(crate) fn parse_matrix_6(obj: &Object) -> Option<[f64; 6]> {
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
pub(crate) struct RedactGraphicsState {
    pub(crate) ctm: [f64; 6],
    pub(crate) font_size: f64,
    pub(crate) leading: f64,
    pub(crate) char_space: f64,
    pub(crate) word_space: f64,
    pub(crate) h_scale: f64,
    pub(crate) font_name: Vec<u8>,
}

pub(crate) fn filter_text_bytes(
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

pub(crate) struct RedactOutcome {
    pub(crate) bytes: Vec<u8>,
    pub(crate) changed: bool,
    pub(crate) replaced_xobjects: Vec<(Vec<u8>, ObjectId)>,
}

/// Filters overlapping text operators out of a PDF content stream (and recursively any
/// invoked Form XObjects) so redacted text is physically removed. Fails closed (`Err`)
/// whenever a stream cannot be decoded, re-encoded, or safely redacted.
pub(crate) fn redact_content_stream(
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

pub(crate) fn read_bounded(reader: impl std::io::Read, limit: u64, label: &str) -> Result<Vec<u8>, String> {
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

pub(crate) fn decode_parms_for_filter(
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
pub(crate) fn decompress_stream_strict(stream: &Stream) -> Result<Vec<u8>, String> {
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

pub(crate) fn read_page_content_strict(doc: &Document, page_id: ObjectId) -> Result<Vec<u8>, String> {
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

