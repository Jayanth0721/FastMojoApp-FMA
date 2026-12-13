"""Dependency-free ISO/IEC 18004 QR Code SVG generator (Byte mode, Level M, V1-V10)."""

from __future__ import annotations

import html

# (version, size, total_codewords, ec_per_block, g1_count, g1_data, g2_count, g2_data, align_coords)
_VERSION_SPECS: tuple[tuple[int, int, int, int, int, int, int, int, tuple[int, ...]], ...] = (
    (1, 21, 26, 10, 1, 16, 0, 0, ()),
    (2, 25, 44, 16, 1, 28, 0, 0, (6, 18)),
    (3, 29, 70, 26, 1, 44, 0, 0, (6, 22)),
    (4, 33, 100, 18, 2, 32, 0, 0, (6, 26)),
    (5, 37, 134, 24, 2, 43, 0, 0, (6, 30)),
    (6, 41, 172, 16, 4, 27, 0, 0, (6, 34)),
    (7, 45, 196, 18, 4, 31, 0, 0, (6, 22, 38)),
    (8, 49, 242, 22, 2, 38, 2, 39, (6, 24, 42)),
    (9, 53, 292, 22, 3, 36, 2, 37, (6, 26, 46)),
    (10, 57, 346, 26, 4, 43, 1, 44, (6, 28, 50)),
)

# Precompute GF(256) log / antilog tables for primitive polynomial 0x11D
_GF_EXP = [0] * 512
_GF_LOG = [0] * 256
_x = 1
for _i in range(255):
    _GF_EXP[_i] = _x
    _GF_LOG[_x] = _i
    _x <<= 1
    if _x & 0x100:
        _x ^= 0x11D
for _i in range(255, 512):
    _GF_EXP[_i] = _GF_EXP[_i - 255]


def _gf_mul(a: int, b: int) -> int:
    if a == 0 or b == 0:
        return 0
    return _GF_EXP[_GF_LOG[a] + _GF_LOG[b]]


def _rs_generator_poly(degree: int) -> list[int]:
    poly = [1]
    for i in range(degree):
        nxt = [0] * (len(poly) + 1)
        factor = _GF_EXP[i]
        for j, coef in enumerate(poly):
            nxt[j] ^= coef
            nxt[j + 1] ^= _gf_mul(coef, factor)
        poly = nxt
    return poly


def _rs_remainder(data: list[int], degree: int) -> list[int]:
    gen = _rs_generator_poly(degree)
    res = list(data) + [0] * degree
    for i in range(len(data)):
        coef = res[i]
        if coef != 0:
            for j in range(1, len(gen)):
                res[i + j] ^= _gf_mul(gen[j], coef)
    return res[len(data) :]


def _select_spec(byte_len: int) -> tuple[int, int, int, int, int, int, int, int, tuple[int, ...]]:
    for spec in _VERSION_SPECS:
        data_cw = spec[4] * spec[5] + spec[6] * spec[7]
        if byte_len <= data_cw - 2:
            return spec
    raise ValueError(f"QR payload too long ({byte_len} bytes; max 214)")


def _encode_data_codewords(payload: bytes, total_data_cw: int) -> list[int]:
    bits: list[int] = []

    def push_bits(val: int, count: int) -> None:
        for shift in range(count - 1, -1, -1):
            bits.append((val >> shift) & 1)

    push_bits(0b0100, 4)  # Byte mode
    push_bits(len(payload), 8)
    for b in payload:
        push_bits(b, 8)

    cap_bits = total_data_cw * 8
    term = min(4, cap_bits - len(bits))
    push_bits(0, term)
    while len(bits) % 8 != 0:
        bits.append(0)

    codewords: list[int] = []
    for i in range(0, len(bits), 8):
        val = 0
        for b in bits[i : i + 8]:
            val = (val << 1) | b
        codewords.append(val)

    pad_bytes = (0xEC, 0x11)
    idx = 0
    while len(codewords) < total_data_cw:
        codewords.append(pad_bytes[idx & 1])
        idx += 1
    return codewords


def _interleave_blocks(
    data: list[int],
    ec_per_block: int,
    g1_count: int,
    g1_data: int,
    g2_count: int,
    g2_data: int,
) -> list[int]:
    blocks_d: list[list[int]] = []
    blocks_ec: list[list[int]] = []
    offset = 0
    for count, size in ((g1_count, g1_data), (g2_count, g2_data)):
        for _ in range(count):
            blk = data[offset : offset + size]
            offset += size
            blocks_d.append(blk)
            blocks_ec.append(_rs_remainder(blk, ec_per_block))

    out: list[int] = []
    max_d = max(len(b) for b in blocks_d)
    for i in range(max_d):
        for blk in blocks_d:
            if i < len(blk):
                out.append(blk[i])
    for i in range(ec_per_block):
        for blk in blocks_ec:
            out.append(blk[i])
    return out


def _bch_format_bits(ec_level_bits: int, mask_pattern: int) -> int:
    data = (ec_level_bits << 3) | mask_pattern
    rem = data << 10
    for i in range(4, -1, -1):
        if rem & (1 << (i + 10)):
            rem ^= 0x537 << i
    return ((data << 10) | rem) ^ 0x5412


def _bch_version_bits(version: int) -> int:
    rem = version << 12
    for i in range(5, -1, -1):
        if rem & (1 << (i + 12)):
            rem ^= 0x1F25 << i
    return (version << 12) | rem


def _build_base_matrix(size: int, align: tuple[int, ...], version: int) -> tuple[list[list[bool]], list[list[bool]]]:
    modules = [[False] * size for _ in range(size)]
    is_func = [[False] * size for _ in range(size)]

    def set_fn(r: int, c: int, val: bool) -> None:
        modules[r][c] = val
        is_func[r][c] = True

    # Finder patterns + 1px separators
    for r0, c0 in ((0, 0), (0, size - 7), (size - 7, 0)):
        for dr in range(-1, 8):
            for dc in range(-1, 8):
                r, c = r0 + dr, c0 + dc
                if 0 <= r < size and 0 <= c < size:
                    in_outer = dr in (0, 6) and 0 <= dc <= 6 or dc in (0, 6) and 0 <= dr <= 6
                    in_inner = 2 <= dr <= 4 and 2 <= dc <= 4
                    set_fn(r, c, in_outer or in_inner)

    # Alignment patterns
    for r_c in align:
        for c_c in align:
            if (r_c <= 8 and c_c <= 8) or (r_c <= 8 and c_c >= size - 9) or (r_c >= size - 9 and c_c <= 8):
                continue
            for dr in range(-2, 3):
                for dc in range(-2, 3):
                    val = max(abs(dr), abs(dc)) != 1
                    set_fn(r_c + dr, c_c + dc, val)

    # Timing strips + dark module
    for i in range(8, size - 8):
        bit = (i % 2) == 0
        if not is_func[6][i]:
            set_fn(6, i, bit)
        if not is_func[i][6]:
            set_fn(i, 6, bit)
    set_fn(size - 8, 8, True)

    # Reserve format info strips
    for i in range(9):
        if i != 6:
            is_func[8][i] = True
            is_func[i][8] = True
    for i in range(8):
        is_func[8][size - 1 - i] = True
        if i < 7:
            is_func[size - 1 - i][8] = True

    # Reserve & write version info for V7+
    if version >= 7:
        vbits = _bch_version_bits(version)
        for i in range(18):
            bit = bool((vbits >> i) & 1)
            a = size - 11 + (i % 3)
            b = i // 3
            set_fn(b, a, bit)
            set_fn(a, b, bit)

    return modules, is_func


def _place_codewords(modules: list[list[bool]], is_func: list[list[bool]], codewords: list[int]) -> None:
    size = len(modules)
    bit_stream: list[bool] = []
    for cw in codewords:
        for shift in range(7, -1, -1):
            bit_stream.append(bool((cw >> shift) & 1))

    bit_idx = 0
    upward = True
    col = size - 1
    while col >= 1:
        if col == 6:
            col -= 1
        rows = range(size - 1, -1, -1) if upward else range(size)
        for r in rows:
            for c in (col, col - 1):
                if not is_func[r][c]:
                    modules[r][c] = bit_stream[bit_idx] if bit_idx < len(bit_stream) else False
                    bit_idx += 1
        col -= 2
        upward = not upward


def _mask_bit(mask_idx: int, r: int, c: int) -> bool:
    if mask_idx == 0:
        return (r + c) % 2 == 0
    if mask_idx == 1:
        return r % 2 == 0
    if mask_idx == 2:
        return c % 3 == 0
    if mask_idx == 3:
        return (r + c) % 3 == 0
    if mask_idx == 4:
        return ((r // 2) + (c // 3)) % 2 == 0
    if mask_idx == 5:
        return ((r * c) % 2 + (r * c) % 3) == 0
    if mask_idx == 6:
        return (((r * c) % 2 + (r * c) % 3) % 2) == 0
    return (((r + c) % 2 + (r * c) % 3) % 2) == 0


def _apply_format(modules: list[list[bool]], mask_idx: int) -> None:
    size = len(modules)
    fmt = _bch_format_bits(0b00, mask_idx)  # Level M = 00
    for i in range(15):
        bit = bool((fmt >> i) & 1)
        if i < 6:
            modules[i][8] = bit
        elif i < 8:
            modules[i + 1][8] = bit
        else:
            modules[size - 15 + i][8] = bit

        if i < 8:
            modules[8][size - 1 - i] = bit
        elif i < 9:
            modules[8][15 - i] = bit
        else:
            modules[8][14 - i] = bit


def _penalty_score(modules: list[list[bool]]) -> int:
    size = len(modules)
    score = 0

    for line_is_row in (True, False):
        for a in range(size):
            run_color = None
            run_len = 0
            for b in range(size):
                val = modules[a][b] if line_is_row else modules[b][a]
                if val == run_color:
                    run_len += 1
                else:
                    if run_len >= 5:
                        score += 3 + (run_len - 5)
                    run_color = val
                    run_len = 1
            if run_len >= 5:
                score += 3 + (run_len - 5)

    for r in range(size - 1):
        for c in range(size - 1):
            v = modules[r][c]
            if v == modules[r][c + 1] == modules[r + 1][c] == modules[r + 1][c + 1]:
                score += 3

    pat_a = (True, False, True, True, True, False, True, False, False, False, False)
    pat_b = (False, False, False, False, True, False, True, True, True, False, True)
    for r in range(size):
        for c in range(size - 10):
            seg_r = tuple(modules[r][c + k] for k in range(11))
            seg_c = tuple(modules[c + k][r] for k in range(11))
            if seg_r == pat_a or seg_r == pat_b:
                score += 40
            if seg_c == pat_a or seg_c == pat_b:
                score += 40

    dark = sum(1 for row in modules for cell in row if cell)
    pct = abs((dark * 100) / (size * size) - 50)
    score += int(pct // 5) * 10
    return score


def encode_qr_matrix(text: str) -> list[list[bool]]:
    """Encode UTF-8 text into a Level-M ISO/IEC 18004 QR boolean matrix."""
    payload = text.encode("utf-8")
    version, size, _tot, ec_pb, g1c, g1d, g2c, g2d, align = _select_spec(len(payload))
    data = _encode_data_codewords(payload, g1c * g1d + g2c * g2d)
    stream = _interleave_blocks(data, ec_pb, g1c, g1d, g2c, g2d)

    base, is_func = _build_base_matrix(size, align, version)
    _place_codewords(base, is_func, stream)

    best_score = 10**9
    best_mat = base
    for mask_idx in range(8):
        cand = [row[:] for row in base]
        for r in range(size):
            for c in range(size):
                if not is_func[r][c] and _mask_bit(mask_idx, r, c):
                    cand[r][c] = not cand[r][c]
        _apply_format(cand, mask_idx)
        sc = _penalty_score(cand)
        if sc < best_score:
            best_score = sc
            best_mat = cand
    return best_mat


def render_qr_svg(text: str, pixel_size: int = 220, fg: str = "#090d16", bg: str = "#ffffff") -> str:
    """Render an inline crisp SVG QR code with 4-module quiet zone."""
    matrix = encode_qr_matrix(text)
    n = len(matrix)
    quiet = 4
    total = n + quiet * 2
    cmds: list[str] = []
    for r, row in enumerate(matrix):
        for c, on in enumerate(row):
            if on:
                cmds.append(f"M{c + quiet},{r + quiet}h1v1h-1z")
    path_d = "".join(cmds)
    label = html.escape(f"QR Code for {text}", quote=True)
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {total} {total}" '
        f'width="{pixel_size}" height="{pixel_size}" role="img" aria-label="{label}" '
        f'shape-rendering="crispEdges">'
        f'<rect width="{total}" height="{total}" fill="{bg}"/>'
        f'<path d="{path_d}" fill="{fg}"/>'
        f"</svg>"
    )
