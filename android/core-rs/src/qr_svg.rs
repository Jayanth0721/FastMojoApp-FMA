//! Dependency-free ISO/IEC 18004 QR Code SVG generator (Byte mode, Level M, V1–V10).

struct VersionSpec {
    version: usize,
    size: usize,
    ec_per_block: usize,
    g1_count: usize,
    g1_data: usize,
    g2_count: usize,
    g2_data: usize,
    align_coords: &'static [usize],
}

const VERSION_SPECS: &[VersionSpec] = &[
    VersionSpec { version: 1, size: 21, ec_per_block: 10, g1_count: 1, g1_data: 16, g2_count: 0, g2_data: 0, align_coords: &[] },
    VersionSpec { version: 2, size: 25, ec_per_block: 16, g1_count: 1, g1_data: 28, g2_count: 0, g2_data: 0, align_coords: &[6, 18] },
    VersionSpec { version: 3, size: 29, ec_per_block: 26, g1_count: 1, g1_data: 44, g2_count: 0, g2_data: 0, align_coords: &[6, 22] },
    VersionSpec { version: 4, size: 33, ec_per_block: 18, g1_count: 2, g1_data: 32, g2_count: 0, g2_data: 0, align_coords: &[6, 26] },
    VersionSpec { version: 5, size: 37, ec_per_block: 24, g1_count: 2, g1_data: 43, g2_count: 0, g2_data: 0, align_coords: &[6, 30] },
    VersionSpec { version: 6, size: 41, ec_per_block: 16, g1_count: 4, g1_data: 27, g2_count: 0, g2_data: 0, align_coords: &[6, 34] },
    VersionSpec { version: 7, size: 45, ec_per_block: 18, g1_count: 4, g1_data: 31, g2_count: 0, g2_data: 0, align_coords: &[6, 22, 38] },
    VersionSpec { version: 8, size: 49, ec_per_block: 22, g1_count: 2, g1_data: 38, g2_count: 2, g2_data: 39, align_coords: &[6, 24, 42] },
    VersionSpec { version: 9, size: 53, ec_per_block: 22, g1_count: 3, g1_data: 36, g2_count: 2, g2_data: 37, align_coords: &[6, 26, 46] },
    VersionSpec { version: 10, size: 57, ec_per_block: 26, g1_count: 4, g1_data: 43, g2_count: 1, g2_data: 44, align_coords: &[6, 28, 50] },
];

const fn build_gf_tables() -> ([u8; 512], [u8; 256]) {
    let mut exp = [0u8; 512];
    let mut log = [0u8; 256];
    let mut x: u16 = 1;
    let mut i = 0;
    while i < 255 {
        exp[i] = x as u8;
        log[x as usize] = i as u8;
        x <<= 1;
        if (x & 0x100) != 0 {
            x ^= 0x11D;
        }
        i += 1;
    }
    let mut j = 255;
    while j < 512 {
        exp[j] = exp[j - 255];
        j += 1;
    }
    (exp, log)
}

const GF_TABLES: ([u8; 512], [u8; 256]) = build_gf_tables();

#[inline]
fn gf_mul(a: u8, b: u8) -> u8 {
    if a == 0 || b == 0 {
        return 0;
    }
    let idx = GF_TABLES.1[a as usize] as usize + GF_TABLES.1[b as usize] as usize;
    GF_TABLES.0[idx]
}

fn rs_generator_poly(degree: usize) -> Vec<u8> {
    let mut poly = vec![1u8];
    for &factor in GF_TABLES.0.iter().take(degree) {
        let mut next = vec![0u8; poly.len() + 1];
        for (j, &coef) in poly.iter().enumerate() {
            next[j] ^= coef;
            next[j + 1] ^= gf_mul(coef, factor);
        }
        poly = next;
    }
    poly
}

fn rs_remainder(data: &[u8], degree: usize) -> Vec<u8> {
    let gen = rs_generator_poly(degree);
    let mut res = Vec::with_capacity(data.len() + degree);
    res.extend_from_slice(data);
    res.resize(data.len() + degree, 0);

    for i in 0..data.len() {
        let coef = res[i];
        if coef != 0 {
            for j in 1..gen.len() {
                res[i + j] ^= gf_mul(gen[j], coef);
            }
        }
    }
    res[data.len()..].to_vec()
}

fn select_spec(byte_len: usize) -> Result<&'static VersionSpec, String> {
    for spec in VERSION_SPECS {
        let data_cw = spec.g1_count * spec.g1_data + spec.g2_count * spec.g2_data;
        let overhead_cw = if spec.version >= 10 { 3 } else { 2 };
        if byte_len <= data_cw.saturating_sub(overhead_cw) {
            return Ok(spec);
        }
    }
    Err(format!("QR payload too long ({byte_len} bytes; max 213)"))
}

fn push_bits(bits: &mut Vec<u8>, val: usize, count: usize) {
    for shift in (0..count).rev() {
        bits.push(((val >> shift) & 1) as u8);
    }
}

fn encode_data_codewords(payload: &[u8], version: usize, total_data_cw: usize) -> Vec<u8> {
    let mut bits = Vec::with_capacity(total_data_cw * 8);
    push_bits(&mut bits, 0b0100, 4); // Byte mode indicator
    let count_bits = if version >= 10 { 16 } else { 8 };
    push_bits(&mut bits, payload.len(), count_bits);
    for &b in payload {
        push_bits(&mut bits, b as usize, 8);
    }

    let cap_bits = total_data_cw * 8;
    let term = (cap_bits - bits.len()).min(4);
    push_bits(&mut bits, 0, term);
    while bits.len() % 8 != 0 {
        bits.push(0);
    }

    let mut codewords = Vec::with_capacity(total_data_cw);
    let (byte_chunks, _) = bits.as_chunks::<8>();
    for chunk in byte_chunks {
        let mut val = 0u8;
        for &b in chunk {
            val = (val << 1) | b;
        }
        codewords.push(val);
    }

    const PAD_BYTES: [u8; 2] = [0xEC, 0x11];
    let mut idx = 0usize;
    while codewords.len() < total_data_cw {
        codewords.push(PAD_BYTES[idx & 1]);
        idx += 1;
    }
    codewords
}

fn interleave_blocks(data: &[u8], spec: &VersionSpec) -> Vec<u8> {
    let mut blocks_d: Vec<&[u8]> = Vec::with_capacity(spec.g1_count + spec.g2_count);
    let mut blocks_ec: Vec<Vec<u8>> = Vec::with_capacity(spec.g1_count + spec.g2_count);
    let mut offset = 0usize;

    for (count, size) in [(spec.g1_count, spec.g1_data), (spec.g2_count, spec.g2_data)] {
        for _ in 0..count {
            let blk = &data[offset..offset + size];
            offset += size;
            blocks_d.push(blk);
            blocks_ec.push(rs_remainder(blk, spec.ec_per_block));
        }
    }

    let max_d = blocks_d.iter().map(|b| b.len()).max().unwrap_or(0);
    let mut out = Vec::with_capacity(data.len() + (blocks_ec.len() * spec.ec_per_block));
    for i in 0..max_d {
        for blk in &blocks_d {
            if i < blk.len() {
                out.push(blk[i]);
            }
        }
    }
    for i in 0..spec.ec_per_block {
        for blk in &blocks_ec {
            out.push(blk[i]);
        }
    }
    out
}

fn bch_format_bits(ec_level_bits: u32, mask_pattern: u32) -> u32 {
    let data = (ec_level_bits << 3) | mask_pattern;
    let mut rem = data << 10;
    for i in (0..=4).rev() {
        if (rem & (1 << (i + 10))) != 0 {
            rem ^= 0x537 << i;
        }
    }
    ((data << 10) | rem) ^ 0x5412
}

fn bch_version_bits(version: usize) -> u32 {
    let v = version as u32;
    let mut rem = v << 12;
    for i in (0..=5).rev() {
        if (rem & (1 << (i + 12))) != 0 {
            rem ^= 0x1F25 << i;
        }
    }
    (v << 12) | rem
}

#[inline]
fn set_fn(modules: &mut [Vec<bool>], is_func: &mut [Vec<bool>], r: usize, c: usize, val: bool) {
    modules[r][c] = val;
    is_func[r][c] = true;
}

fn build_base_matrix(spec: &VersionSpec) -> (Vec<Vec<bool>>, Vec<Vec<bool>>) {
    let size = spec.size;
    let mut modules = vec![vec![false; size]; size];
    let mut is_func = vec![vec![false; size]; size];

    // Finder patterns + 1px white separators
    for (r0, c0) in [(0isize, 0isize), (0, (size - 7) as isize), ((size - 7) as isize, 0)] {
        for dr in -1..=7 {
            for dc in -1..=7 {
                let r = r0 + dr;
                let c = c0 + dc;
                if r >= 0 && r < size as isize && c >= 0 && c < size as isize {
                    let in_outer = ((dr == 0 || dr == 6) && (0..=6).contains(&dc))
                        || ((dc == 0 || dc == 6) && (0..=6).contains(&dr));
                    let in_inner = (2..=4).contains(&dr) && (2..=4).contains(&dc);
                    set_fn(&mut modules, &mut is_func, r as usize, c as usize, in_outer || in_inner);
                }
            }
        }
    }

    // Alignment patterns
    for &r_c in spec.align_coords {
        for &c_c in spec.align_coords {
            if (r_c <= 8 && c_c <= 8)
                || (r_c <= 8 && c_c >= size - 9)
                || (r_c >= size - 9 && c_c <= 8)
            {
                continue;
            }
            for dr in -2isize..=2 {
                for dc in -2isize..=2 {
                    let val = dr.abs().max(dc.abs()) != 1;
                    set_fn(
                        &mut modules,
                        &mut is_func,
                        (r_c as isize + dr) as usize,
                        (c_c as isize + dc) as usize,
                        val,
                    );
                }
            }
        }
    }

    // Timing strips + dark module
    for i in 8..(size - 8) {
        let bit = (i % 2) == 0;
        if !is_func[6][i] {
            set_fn(&mut modules, &mut is_func, 6, i, bit);
        }
        if !is_func[i][6] {
            set_fn(&mut modules, &mut is_func, i, 6, bit);
        }
    }
    set_fn(&mut modules, &mut is_func, size - 8, 8, true);

    // Reserve format info strips
    for i in 0..9 {
        if i != 6 {
            is_func[8][i] = true;
            is_func[i][8] = true;
        }
    }
    for i in 0..8 {
        is_func[8][size - 1 - i] = true;
        if i < 7 {
            is_func[size - 1 - i][8] = true;
        }
    }

    // Version info blocks for V7+
    if spec.version >= 7 {
        let vbits = bch_version_bits(spec.version);
        for i in 0..18 {
            let bit = ((vbits >> i) & 1) != 0;
            let a = size - 11 + (i % 3);
            let b = i / 3;
            set_fn(&mut modules, &mut is_func, b, a, bit);
            set_fn(&mut modules, &mut is_func, a, b, bit);
        }
    }

    (modules, is_func)
}

fn place_codewords(modules: &mut [Vec<bool>], is_func: &[Vec<bool>], codewords: &[u8]) {
    let size = modules.len();
    let mut bit_stream = Vec::with_capacity(codewords.len() * 8);
    for &cw in codewords {
        for shift in (0..8).rev() {
            bit_stream.push(((cw >> shift) & 1) != 0);
        }
    }

    let mut bit_idx = 0usize;
    let mut upward = true;
    let mut col = (size - 1) as isize;

    while col >= 1 {
        if col == 6 {
            col -= 1;
        }
        let rows: Box<dyn Iterator<Item = usize>> = if upward {
            Box::new((0..size).rev())
        } else {
            Box::new(0..size)
        };
        for r in rows {
            for c in [col as usize, (col - 1) as usize] {
                if !is_func[r][c] {
                    modules[r][c] = bit_stream.get(bit_idx).copied().unwrap_or(false);
                    bit_idx += 1;
                }
            }
        }
        col -= 2;
        upward = !upward;
    }
}

#[inline]
fn mask_bit(mask_idx: u32, r: usize, c: usize) -> bool {
    match mask_idx {
        0 => (r + c).is_multiple_of(2),
        1 => r.is_multiple_of(2),
        2 => c.is_multiple_of(3),
        3 => (r + c).is_multiple_of(3),
        4 => ((r / 2) + (c / 3)).is_multiple_of(2),
        5 => ((r * c) % 2 + (r * c) % 3) == 0,
        6 => ((r * c) % 2 + (r * c) % 3).is_multiple_of(2),
        _ => ((r + c) % 2 + (r * c) % 3).is_multiple_of(2),
    }
}

fn apply_format(modules: &mut [Vec<bool>], mask_idx: u32) {
    let size = modules.len();
    let fmt = bch_format_bits(0b00, mask_idx); // Error correction level M = 00
    for i in 0..15 {
        let bit = ((fmt >> i) & 1) != 0;
        if i < 6 {
            modules[i][8] = bit;
        } else if i < 8 {
            modules[i + 1][8] = bit;
        } else {
            modules[size - 15 + i][8] = bit;
        }

        if i < 8 {
            modules[8][size - 1 - i] = bit;
        } else if i < 9 {
            modules[8][15 - i] = bit;
        } else {
            modules[8][14 - i] = bit;
        }
    }
}

fn penalty_score(modules: &[Vec<bool>]) -> i64 {
    let size = modules.len();
    let mut score = 0i64;

    // Rule 1: runs of >= 5 identical modules in rows/columns
    for line_is_row in [true, false] {
        for a in 0..size {
            let mut run_color: Option<bool> = None;
            let mut run_len = 0i64;
            for b in 0..size {
                let val = if line_is_row { modules[a][b] } else { modules[b][a] };
                if Some(val) == run_color {
                    run_len += 1;
                } else {
                    if run_len >= 5 {
                        score += 3 + (run_len - 5);
                    }
                    run_color = Some(val);
                    run_len = 1;
                }
            }
            if run_len >= 5 {
                score += 3 + (run_len - 5);
            }
        }
    }

    // Rule 2: 2x2 solid blocks
    for r in 0..(size - 1) {
        for c in 0..(size - 1) {
            let v = modules[r][c];
            if v == modules[r][c + 1] && v == modules[r + 1][c] && v == modules[r + 1][c + 1] {
                score += 3;
            }
        }
    }

    // Rule 3: finder-like 1:1:3:1:1 patterns
    const PAT_A: [bool; 11] = [true, false, true, true, true, false, true, false, false, false, false];
    const PAT_B: [bool; 11] = [false, false, false, false, true, false, true, true, true, false, true];
    for r in 0..size {
        for c in 0..=(size - 11) {
            let mut seg_r = [false; 11];
            let mut seg_c = [false; 11];
            for k in 0..11 {
                seg_r[k] = modules[r][c + k];
                seg_c[k] = modules[c + k][r];
            }
            if seg_r == PAT_A || seg_r == PAT_B {
                score += 40;
            }
            if seg_c == PAT_A || seg_c == PAT_B {
                score += 40;
            }
        }
    }

    // Rule 4: dark module balance
    let dark = modules.iter().flat_map(|row| row.iter()).filter(|&&c| c).count();
    let total = (size * size) as f64;
    let pct_diff = ((dark as f64 * 100.0) / total - 50.0).abs();
    score += ((pct_diff / 5.0).floor() as i64) * 10;
    score
}

/// Encodes UTF-8 `text` into an ISO/IEC 18004 Level-M boolean QR matrix.
pub fn encode_qr_matrix(text: &str) -> Result<Vec<Vec<bool>>, String> {
    let payload = text.as_bytes();
    let spec = select_spec(payload.len())?;
    let total_data_cw = spec.g1_count * spec.g1_data + spec.g2_count * spec.g2_data;
    let data = encode_data_codewords(payload, spec.version, total_data_cw);
    let stream = interleave_blocks(&data, spec);

    let (mut base, is_func) = build_base_matrix(spec);
    place_codewords(&mut base, &is_func, &stream);

    let mut best_score = i64::MAX;
    let mut best_mat = base.clone();
    let size = spec.size;

    for mask_idx in 0..8u32 {
        let mut cand = base.clone();
        for r in 0..size {
            for c in 0..size {
                if !is_func[r][c] && mask_bit(mask_idx, r, c) {
                    cand[r][c] = !cand[r][c];
                }
            }
        }
        apply_format(&mut cand, mask_idx);
        let sc = penalty_score(&cand);
        if sc < best_score {
            best_score = sc;
            best_mat = cand;
        }
    }

    Ok(best_mat)
}

fn escape_xml_attr(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Renders an inline crisp SVG QR code with a 4-module quiet zone.
pub fn render_qr_svg(text: &str, pixel_size: u32) -> Result<String, String> {
    render_qr_svg_with_colors(text, pixel_size, "#090d16", "#ffffff")
}

/// Renders an inline crisp SVG QR code using custom foreground/background colors.
pub fn render_qr_svg_with_colors(
    text: &str,
    pixel_size: u32,
    fg: &str,
    bg: &str,
) -> Result<String, String> {
    let matrix = encode_qr_matrix(text)?;
    let n = matrix.len();
    let quiet = 4usize;
    let total = n + quiet * 2;
    let mut path_d = String::with_capacity(n * n * 10);

    for (r, row) in matrix.iter().enumerate() {
        for (c, &on) in row.iter().enumerate() {
            if on {
                use std::fmt::Write;
                let _ = write!(path_d, "M{},{}h1v1h-1z", c + quiet, r + quiet);
            }
        }
    }

    let label = escape_xml_attr(&format!("QR Code for {text}"));
    let fg_esc = escape_xml_attr(fg);
    let bg_esc = escape_xml_attr(bg);

    Ok(format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {total} {total}\" \
         width=\"{pixel_size}\" height=\"{pixel_size}\" role=\"img\" aria-label=\"{label}\" \
         shape-rendering=\"crispEdges\">\
         <rect width=\"{total}\" height=\"{total}\" fill=\"{bg_esc}\"/>\
         <path d=\"{path_d}\" fill=\"{fg_esc}\"/>\
         </svg>"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_qr_svg_versions_and_structure() {
        let long_tailnet = format!(
            "https://my-laptop.tailnet-abc.ts.net:8443/party/ABCDEF?tk={}",
            "x".repeat(70)
        );
        for txt in [
            "HELLO WORLD",
            "http://192.168.1.50:8000/party/K7M2P9?tk=abc123XYZ",
            long_tailnet.as_str(),
        ] {
            let mat = encode_qr_matrix(txt).expect("valid QR matrix");
            let n = mat.len();
            assert!(n >= 21);
            assert_eq!((n - 21) % 4, 0);
            // Top-left 7x7 finder row & white separator row check
            assert!((0..7).all(|c| mat[0][c]));
            assert!(!mat[7][0]);

            let svg = render_qr_svg(txt, 220).expect("valid QR SVG");
            assert!(svg.contains("<svg"));
            assert!(svg.contains("viewBox=\"0 0 "));
            assert!(svg.contains("<path "));
        }
    }

    #[test]
    fn test_qr_svg_escapes_xml_and_handles_v10_and_overflow() {
        let with_amp = "http://192.168.1.50:8765/party/K7M2P9?tk=abc&mode=\"test\"";
        let svg = render_qr_svg(with_amp, 200).unwrap();
        assert!(svg.contains("&amp;mode=&quot;test&quot;"));

        let v10_payload = "a".repeat(200);
        let mat = encode_qr_matrix(&v10_payload).unwrap();
        assert_eq!(mat.len(), 57);

        let too_long = "z".repeat(250);
        assert!(encode_qr_matrix(&too_long).is_err());
    }
}
