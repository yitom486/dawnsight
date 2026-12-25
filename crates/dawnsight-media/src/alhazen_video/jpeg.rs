//! Self-contained pure-Rust ITU-T T.81 baseline sequential DCT JPEG (JFIF YCbCr 4:2:0) encoder.
//!
//! Zero external dependencies, Apache-2.0 first-party code. Produces standard JFIF files
//! (`FF D8 .. FF D9`) decodable by browsers, VLMs, libjpeg, Pillow, and FFmpeg.

use std::sync::OnceLock;

use crate::error::MediaError;

const ZIGZAG: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20,
    13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59,
    52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

/// ITU-T T.81 Annex K.1 standard luminance quantization table (row-major).
const STD_LUMA_QUANT: [u8; 64] = [
    16, 11, 10, 16, 24, 40, 51, 61, 12, 12, 14, 19, 26, 58, 60, 55, 14, 13, 16, 24, 40, 57, 69, 56,
    14, 17, 22, 29, 51, 87, 80, 62, 18, 22, 37, 56, 68, 109, 103, 77, 24, 35, 55, 64, 81, 104, 113,
    92, 49, 64, 78, 87, 103, 121, 120, 101, 72, 92, 95, 98, 112, 100, 103, 99,
];

/// ITU-T T.81 Annex K.1 standard chrominance quantization table (row-major).
const STD_CHROMA_QUANT: [u8; 64] = [
    17, 18, 24, 47, 99, 99, 99, 99, 18, 21, 26, 66, 99, 99, 99, 99, 24, 26, 56, 99, 99, 99, 99, 99,
    47, 66, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
    99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
];

/// ITU-T T.81 Table K.3 (DC luminance).
const DC_LUMA_BITS: [u8; 16] = [0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0];
const DC_LUMA_VALS: [u8; 12] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];

/// ITU-T T.81 Table K.4 (DC chrominance).
const DC_CHROMA_BITS: [u8; 16] = [0, 3, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0];
const DC_CHROMA_VALS: [u8; 12] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];

/// ITU-T T.81 Table K.5 (AC luminance).
const AC_LUMA_BITS: [u8; 16] = [0, 2, 1, 3, 3, 2, 4, 3, 5, 5, 4, 4, 0, 0, 1, 125];
const AC_LUMA_VALS: [u8; 162] = [
    0x01, 0x02, 0x03, 0x00, 0x04, 0x11, 0x05, 0x12, 0x21, 0x31, 0x41, 0x06, 0x13, 0x51, 0x61, 0x07,
    0x22, 0x71, 0x14, 0x32, 0x81, 0x91, 0xA1, 0x08, 0x23, 0x42, 0xB1, 0xC1, 0x15, 0x52, 0xD1, 0xF0,
    0x24, 0x33, 0x62, 0x72, 0x82, 0x09, 0x0A, 0x16, 0x17, 0x18, 0x19, 0x1A, 0x25, 0x26, 0x27, 0x28,
    0x29, 0x2A, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3A, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49,
    0x4A, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5A, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69,
    0x6A, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7A, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89,
    0x8A, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9A, 0xA2, 0xA3, 0xA4, 0xA5, 0xA6, 0xA7,
    0xA8, 0xA9, 0xAA, 0xB2, 0xB3, 0xB4, 0xB5, 0xB6, 0xB7, 0xB8, 0xB9, 0xBA, 0xC2, 0xC3, 0xC4, 0xC5,
    0xC6, 0xC7, 0xC8, 0xC9, 0xCA, 0xD2, 0xD3, 0xD4, 0xD5, 0xD6, 0xD7, 0xD8, 0xD9, 0xDA, 0xE1, 0xE2,
    0xE3, 0xE4, 0xE5, 0xE6, 0xE7, 0xE8, 0xE9, 0xEA, 0xF1, 0xF2, 0xF3, 0xF4, 0xF5, 0xF6, 0xF7, 0xF8,
    0xF9, 0xFA,
];

/// ITU-T T.81 Table K.6 (AC chrominance).
const AC_CHROMA_BITS: [u8; 16] = [0, 2, 1, 2, 4, 4, 3, 4, 7, 5, 4, 4, 0, 1, 2, 119];
const AC_CHROMA_VALS: [u8; 162] = [
    0x00, 0x01, 0x02, 0x03, 0x11, 0x04, 0x05, 0x21, 0x31, 0x06, 0x12, 0x41, 0x51, 0x07, 0x61, 0x71,
    0x13, 0x22, 0x32, 0x81, 0x08, 0x14, 0x42, 0x91, 0xA1, 0xB1, 0xC1, 0x09, 0x23, 0x33, 0x52, 0xF0,
    0x15, 0x62, 0x72, 0xD1, 0x0A, 0x16, 0x24, 0x34, 0xE1, 0x25, 0xF1, 0x17, 0x18, 0x19, 0x1A, 0x26,
    0x27, 0x28, 0x29, 0x2A, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3A, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48,
    0x49, 0x4A, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5A, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68,
    0x69, 0x6A, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7A, 0x82, 0x83, 0x84, 0x85, 0x86, 0x87,
    0x88, 0x89, 0x8A, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9A, 0xA2, 0xA3, 0xA4, 0xA5,
    0xA6, 0xA7, 0xA8, 0xA9, 0xAA, 0xB2, 0xB3, 0xB4, 0xB5, 0xB6, 0xB7, 0xB8, 0xB9, 0xBA, 0xC2, 0xC3,
    0xC4, 0xC5, 0xC6, 0xC7, 0xC8, 0xC9, 0xCA, 0xD2, 0xD3, 0xD4, 0xD5, 0xD6, 0xD7, 0xD8, 0xD9, 0xDA,
    0xE2, 0xE3, 0xE4, 0xE5, 0xE6, 0xE7, 0xE8, 0xE9, 0xEA, 0xF2, 0xF3, 0xF4, 0xF5, 0xF6, 0xF7, 0xF8,
    0xF9, 0xFA,
];

struct Tables {
    cos: [[f32; 8]; 8],
    dc_luma: [(u16, u8); 12],
    dc_chroma: [(u16, u8); 12],
    ac_luma: [(u16, u8); 256],
    ac_chroma: [(u16, u8); 256],
}

fn tables() -> &'static Tables {
    static TABLES: OnceLock<Tables> = OnceLock::new();
    TABLES.get_or_init(|| {
        let mut cos = [[0.0f32; 8]; 8];
        let inv_sqrt2 = std::f64::consts::FRAC_1_SQRT_2;
        for (u, row) in cos.iter_mut().enumerate() {
            let cu = if u == 0 { inv_sqrt2 } else { 1.0 };
            for (x, cell) in row.iter_mut().enumerate() {
                let angle = ((2 * x + 1) * u) as f64 * std::f64::consts::PI / 16.0;
                *cell = (0.5 * cu * angle.cos()) as f32;
            }
        }
        Tables {
            cos,
            dc_luma: build_huffman::<12>(&DC_LUMA_BITS, &DC_LUMA_VALS),
            dc_chroma: build_huffman::<12>(&DC_CHROMA_BITS, &DC_CHROMA_VALS),
            ac_luma: build_huffman::<256>(&AC_LUMA_BITS, &AC_LUMA_VALS),
            ac_chroma: build_huffman::<256>(&AC_CHROMA_BITS, &AC_CHROMA_VALS),
        }
    })
}

fn build_huffman<const N: usize>(bits: &[u8; 16], vals: &[u8]) -> [(u16, u8); N] {
    let mut lut = [(0u16, 0u8); N];
    let mut code = 0u32;
    let mut idx = 0usize;
    for (len_minus_1, &count) in bits.iter().enumerate() {
        let len = (len_minus_1 + 1) as u8;
        for _ in 0..count {
            if let Some(&sym) = vals.get(idx) {
                if let Some(slot) = lut.get_mut(usize::from(sym)) {
                    *slot = (code as u16, len);
                }
            }
            code += 1;
            idx += 1;
        }
        code <<= 1;
    }
    lut
}

fn scale_quant_table(base: &[u8; 64], quality: u8) -> ([u8; 64], [f32; 64]) {
    let q = u32::from(quality.clamp(1, 100));
    let scale = if q < 50 { 5000 / q } else { 200 - q * 2 };
    let mut zigzag_q = [1u8; 64];
    let mut inv_q = [1.0f32; 64];
    for (k, &nat_idx) in ZIGZAG.iter().enumerate() {
        let val = ((u32::from(base[nat_idx]) * scale + 50) / 100).clamp(1, 255) as u8;
        zigzag_q[k] = val;
        inv_q[k] = 1.0 / f32::from(val);
    }
    (zigzag_q, inv_q)
}

/// Map FFmpeg MJPEG `-q:v` (`2..=31`, lower is higher quality) to standard JPEG quality (`1..=100`).
pub fn ffmpeg_q_to_jpeg_quality(q: u8) -> u8 {
    match q {
        0..=2 => 94,
        3 => 88,
        4 => 84,
        5 => 79,
        6 => 74,
        7 => 68,
        other => 100u8.saturating_sub(other.saturating_mul(4)).clamp(20, 94),
    }
}

/// Encode tightly packed RGB24 (`width * height * 3`) into a standard JFIF baseline JPEG (4:2:0).
pub fn encode_rgb24(
    rgb: &[u8],
    width: u32,
    height: u32,
    quality: u8,
) -> Result<Vec<u8>, MediaError> {
    if width == 0 || height == 0 || width > u32::from(u16::MAX) || height > u32::from(u16::MAX) {
        return Err(MediaError::internal(Some("invalid jpeg dimensions")));
    }
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(3))
        .ok_or_else(|| MediaError::internal(Some("jpeg buffer size overflow")))?;
    if rgb.len() < expected {
        return Err(MediaError::internal(Some(
            "rgb buffer shorter than dimensions",
        )));
    }

    let tbl = tables();
    let (luma_q_zz, luma_inv_q) = scale_quant_table(&STD_LUMA_QUANT, quality);
    let (chroma_q_zz, chroma_inv_q) = scale_quant_table(&STD_CHROMA_QUANT, quality);

    let mut out = Vec::with_capacity((expected / 8).max(1024));
    // SOI
    out.extend_from_slice(&[0xFF, 0xD8]);
    // APP0 JFIF 1.01
    out.extend_from_slice(&[
        0xFF, 0xE0, 0x00, 0x10, b'J', b'F', b'I', b'F', 0x00, 0x01, 0x01, 0x00, 0x00, 0x01, 0x00,
        0x01, 0x00, 0x00,
    ]);
    // DQT (0 = luminance, 1 = chrominance)
    write_dqt(&mut out, 0, &luma_q_zz);
    write_dqt(&mut out, 1, &chroma_q_zz);
    // SOF0 (8-bit baseline DCT, YCbCr 4:2:0)
    let w16 = width as u16;
    let h16 = height as u16;
    out.extend_from_slice(&[
        0xFF,
        0xC0,
        0x00,
        0x11,
        0x08,
        (h16 >> 8) as u8,
        h16 as u8,
        (w16 >> 8) as u8,
        w16 as u8,
        0x03,
        0x01,
        0x22,
        0x00, // Y: 2x2 sampling, quant table 0
        0x02,
        0x11,
        0x01, // Cb: 1x1 sampling, quant table 1
        0x03,
        0x11,
        0x01, // Cr: 1x1 sampling, quant table 1
    ]);
    // DHT (DC/AC luma + DC/AC chroma)
    write_dht(&mut out, 0x00, &DC_LUMA_BITS, &DC_LUMA_VALS);
    write_dht(&mut out, 0x10, &AC_LUMA_BITS, &AC_LUMA_VALS);
    write_dht(&mut out, 0x01, &DC_CHROMA_BITS, &DC_CHROMA_VALS);
    write_dht(&mut out, 0x11, &AC_CHROMA_BITS, &AC_CHROMA_VALS);
    // SOS
    out.extend_from_slice(&[
        0xFF, 0xDA, 0x00, 0x0C, 0x03, 0x01, 0x00, 0x02, 0x11, 0x03, 0x11, 0x00, 0x3F, 0x00,
    ]);

    let mut bw = BitWriter::new(&mut out);
    let mut prev_dc_y = 0i32;
    let mut prev_dc_cb = 0i32;
    let mut prev_dc_cr = 0i32;

    let w_usize = width as usize;
    let h_usize = height as usize;
    let mcu_cols = w_usize.div_ceil(16);
    let mcu_rows = h_usize.div_ceil(16);

    let mut y_mcu = [0.0f32; 256];
    let mut cb_block = [0.0f32; 64];
    let mut cr_block = [0.0f32; 64];
    let mut y_block = [0.0f32; 64];

    for mcu_y in 0..mcu_rows {
        let base_y = mcu_y * 16;
        for mcu_x in 0..mcu_cols {
            let base_x = mcu_x * 16;

            // Sample 16x16 RGB into level-shifted Y and 2x2-averaged Cb/Cr.
            for cy in 0..8 {
                let py0 = (base_y + cy * 2).min(h_usize - 1);
                let py1 = (base_y + cy * 2 + 1).min(h_usize - 1);
                let row0 = py0 * w_usize * 3;
                let row1 = py1 * w_usize * 3;
                for cx in 0..8 {
                    let px0 = (base_x + cx * 2).min(w_usize - 1) * 3;
                    let px1 = (base_x + cx * 2 + 1).min(w_usize - 1) * 3;

                    let p00 = (rgb[row0 + px0], rgb[row0 + px0 + 1], rgb[row0 + px0 + 2]);
                    let p01 = (rgb[row0 + px1], rgb[row0 + px1 + 1], rgb[row0 + px1 + 2]);
                    let p10 = (rgb[row1 + px0], rgb[row1 + px0 + 1], rgb[row1 + px0 + 2]);
                    let p11 = (rgb[row1 + px1], rgb[row1 + px1 + 1], rgb[row1 + px1 + 2]);

                    let (y00, cb00, cr00) = rgb_to_ycbcr(p00.0, p00.1, p00.2);
                    let (y01, cb01, cr01) = rgb_to_ycbcr(p01.0, p01.1, p01.2);
                    let (y10, cb10, cr10) = rgb_to_ycbcr(p10.0, p10.1, p10.2);
                    let (y11, cb11, cr11) = rgb_to_ycbcr(p11.0, p11.1, p11.2);

                    let m_row0 = (cy * 2) * 16 + cx * 2;
                    let m_row1 = (cy * 2 + 1) * 16 + cx * 2;
                    y_mcu[m_row0] = y00;
                    y_mcu[m_row0 + 1] = y01;
                    y_mcu[m_row1] = y10;
                    y_mcu[m_row1 + 1] = y11;

                    let c_idx = cy * 8 + cx;
                    cb_block[c_idx] = 0.25 * (cb00 + cb01 + cb10 + cb11);
                    cr_block[c_idx] = 0.25 * (cr00 + cr01 + cr10 + cr11);
                }
            }

            // 4 Y blocks in 4:2:0 scan order: (0,0), (8,0), (0,8), (8,8).
            for (oy, ox) in [(0usize, 0usize), (0, 8), (8, 0), (8, 8)] {
                for r in 0..8 {
                    let src_off = (oy + r) * 16 + ox;
                    y_block[r * 8..r * 8 + 8].copy_from_slice(&y_mcu[src_off..src_off + 8]);
                }
                encode_block(
                    &y_block,
                    &tbl.cos,
                    &luma_inv_q,
                    &mut prev_dc_y,
                    &tbl.dc_luma,
                    &tbl.ac_luma,
                    &mut bw,
                );
            }

            encode_block(
                &cb_block,
                &tbl.cos,
                &chroma_inv_q,
                &mut prev_dc_cb,
                &tbl.dc_chroma,
                &tbl.ac_chroma,
                &mut bw,
            );
            encode_block(
                &cr_block,
                &tbl.cos,
                &chroma_inv_q,
                &mut prev_dc_cr,
                &tbl.dc_chroma,
                &tbl.ac_chroma,
                &mut bw,
            );
        }
    }

    bw.flush();
    // EOI
    out.extend_from_slice(&[0xFF, 0xD9]);
    Ok(out)
}

#[inline]
fn rgb_to_ycbcr(r: u8, g: u8, b: u8) -> (f32, f32, f32) {
    let rf = f32::from(r);
    let gf = f32::from(g);
    let bf = f32::from(b);
    let y = 0.299 * rf + 0.587 * gf + 0.114 * bf - 128.0;
    let cb = -0.168_736 * rf - 0.331_264 * gf + 0.5 * bf;
    let cr = 0.5 * rf - 0.418_688 * gf - 0.081_312 * bf;
    (y, cb, cr)
}

fn encode_block(
    block: &[f32; 64],
    cos: &[[f32; 8]; 8],
    inv_q_zz: &[f32; 64],
    prev_dc: &mut i32,
    dc_lut: &[(u16, u8); 12],
    ac_lut: &[(u16, u8); 256],
    bw: &mut BitWriter<'_>,
) {
    // Separable 2D FDCT: rows first, then columns.
    let mut tmp = [0.0f32; 64];
    for y in 0..8 {
        let row = &block[y * 8..y * 8 + 8];
        for u in 0..8 {
            let c = &cos[u];
            tmp[y * 8 + u] = row[0] * c[0]
                + row[1] * c[1]
                + row[2] * c[2]
                + row[3] * c[3]
                + row[4] * c[4]
                + row[5] * c[5]
                + row[6] * c[6]
                + row[7] * c[7];
        }
    }

    let mut dct = [0.0f32; 64];
    for v in 0..8 {
        let c = &cos[v];
        for u in 0..8 {
            dct[v * 8 + u] = tmp[u] * c[0]
                + tmp[8 + u] * c[1]
                + tmp[16 + u] * c[2]
                + tmp[24 + u] * c[3]
                + tmp[32 + u] * c[4]
                + tmp[40 + u] * c[5]
                + tmp[48 + u] * c[6]
                + tmp[56 + u] * c[7];
        }
    }

    // Quantize in zigzag order.
    let mut zz = [0i32; 64];
    for k in 0..64 {
        zz[k] = (dct[ZIGZAG[k]] * inv_q_zz[k]).round() as i32;
    }

    // Encode DC differential (clamped to ITU-T T.81 category <= 11).
    let dc = zz[0].clamp(-1024, 1023);
    let diff = (dc - *prev_dc).clamp(-2047, 2047);
    *prev_dc = dc;
    let (dc_cat, dc_bits) = encode_magnitude(diff);
    let (code, len) = dc_lut[usize::from(dc_cat)];
    bw.write_bits(code, len);
    if dc_cat > 0 {
        bw.write_bits(dc_bits, dc_cat);
    }

    // Encode AC coefficients with run-length coding.
    let mut last_nonzero = 63usize;
    while last_nonzero > 0 && zz[last_nonzero] == 0 {
        last_nonzero -= 1;
    }
    if last_nonzero == 0 {
        // EOB (0x00)
        let (code, len) = ac_lut[0x00];
        bw.write_bits(code, len);
        return;
    }

    let mut zero_run = 0u8;
    for &raw in &zz[1..=last_nonzero] {
        let coeff = raw.clamp(-1023, 1023);
        if coeff == 0 {
            zero_run += 1;
            continue;
        }
        while zero_run >= 16 {
            let (code, len) = ac_lut[0xF0];
            bw.write_bits(code, len);
            zero_run -= 16;
        }
        let (cat, bits) = encode_magnitude(coeff);
        let sym = usize::from((zero_run << 4) | cat);
        let (code, len) = ac_lut[sym];
        bw.write_bits(code, len);
        bw.write_bits(bits, cat);
        zero_run = 0;
    }

    if last_nonzero < 63 {
        let (code, len) = ac_lut[0x00];
        bw.write_bits(code, len);
    }
}

#[inline]
fn encode_magnitude(v: i32) -> (u8, u16) {
    if v == 0 {
        return (0, 0);
    }
    let abs = v.unsigned_abs();
    let cat = (32 - abs.leading_zeros()) as u8;
    let bits = if v > 0 {
        v as u16
    } else {
        ((1i32 << cat) - 1 + v) as u16
    };
    (cat, bits)
}

fn write_dqt(out: &mut Vec<u8>, id: u8, table_zz: &[u8; 64]) {
    out.extend_from_slice(&[0xFF, 0xDB, 0x00, 0x43, id]);
    out.extend_from_slice(table_zz);
}

fn write_dht(out: &mut Vec<u8>, tc_th: u8, bits: &[u8; 16], vals: &[u8]) {
    let len = (2 + 1 + 16 + vals.len()) as u16;
    out.extend_from_slice(&[0xFF, 0xC4, (len >> 8) as u8, len as u8, tc_th]);
    out.extend_from_slice(bits);
    out.extend_from_slice(vals);
}

struct BitWriter<'a> {
    out: &'a mut Vec<u8>,
    acc: u32,
    bits: u8,
}

impl<'a> BitWriter<'a> {
    fn new(out: &'a mut Vec<u8>) -> Self {
        Self {
            out,
            acc: 0,
            bits: 0,
        }
    }

    #[inline]
    fn write_bits(&mut self, value: u16, count: u8) {
        if count == 0 {
            return;
        }
        let mask = (1u32 << count) - 1;
        self.acc = (self.acc << count) | (u32::from(value) & mask);
        self.bits += count;
        while self.bits >= 8 {
            self.bits -= 8;
            let byte = ((self.acc >> self.bits) & 0xFF) as u8;
            self.out.push(byte);
            if byte == 0xFF {
                self.out.push(0x00);
            }
        }
    }

    fn flush(mut self) {
        if self.bits > 0 {
            let pad = 8 - self.bits;
            self.write_bits(((1u32 << pad) - 1) as u16, pad);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn huffman_tables_cover_every_standard_symbol_uniquely() {
        for (bits, vals) in [
            (&AC_LUMA_BITS, &AC_LUMA_VALS),
            (&AC_CHROMA_BITS, &AC_CHROMA_VALS),
        ] {
            let sum: usize = bits.iter().map(|&b| usize::from(b)).sum();
            assert_eq!(sum, vals.len());
            let mut seen = [false; 256];
            for &sym in vals {
                assert!(!seen[usize::from(sym)], "duplicate symbol {sym:#04x}");
                seen[usize::from(sym)] = true;
            }
            assert!(seen[0x00]);
            assert!(seen[0xF0]);
            for run in 0u8..16 {
                for cat in 1u8..=10 {
                    let sym = (run << 4) | cat;
                    assert!(seen[usize::from(sym)], "missing AC symbol {sym:#04x}");
                }
            }
        }
    }

    #[test]
    fn encodes_valid_jfif_for_even_and_odd_dimensions() {
        for (w, h) in [(16u32, 16u32), (63, 47), (320, 180)] {
            let mut rgb = vec![0u8; (w * h * 3) as usize];
            for y in 0..h {
                for x in 0..w {
                    let i = ((y * w + x) * 3) as usize;
                    rgb[i] = ((x * 255) / w.max(1)) as u8;
                    rgb[i + 1] = ((y * 255) / h.max(1)) as u8;
                    rgb[i + 2] = 128;
                }
            }
            let jpg = encode_rgb24(&rgb, w, h, 85).expect("encode jpeg");
            assert!(jpg.starts_with(&[0xFF, 0xD8, 0xFF, 0xE0]));
            assert!(jpg.ends_with(&[0xFF, 0xD9]));
            assert!(jpg.len() > 200);
        }
    }

    #[test]
    fn rejects_invalid_dimensions_and_short_buffer() {
        assert!(encode_rgb24(&[], 0, 10, 80).is_err());
        assert!(encode_rgb24(&[0u8; 10], 10, 10, 80).is_err());
    }
}
