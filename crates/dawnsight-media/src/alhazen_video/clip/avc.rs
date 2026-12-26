//! Constrained Baseline, progressive 4:2:0. One independently decodable I_PCM
//! slice per IDR picture. No prediction, reference pictures, or source NALs.

use super::RgbFrame;

#[derive(Default)]
struct Bits {
    bytes: Vec<u8>,
    used: u8,
}

impl Bits {
    fn bit(&mut self, bit: bool) {
        if self.used == 0 {
            self.bytes.push(0);
        }
        let i = self.bytes.len() - 1;
        self.bytes[i] |= u8::from(bit) << (7 - self.used);
        self.used = (self.used + 1) & 7;
    }

    // Unsigned Exp-Golomb. Also used for signed syntax elements with value 0.
    fn ue(&mut self, value: u32) {
        let code = value + 1;
        let n = code.ilog2();
        for _ in 0..n {
            self.bit(false);
        }
        for i in (0..=n).rev() {
            self.bit((code >> i) & 1 != 0);
        }
    }

    fn nal(mut self, header: u8) -> Vec<u8> {
        self.bit(true); // rbsp_trailing_bits, remaining bits already zero
        let mut nal = Vec::with_capacity(1 + self.bytes.len());
        nal.push(header);
        let mut zeros = 0;
        for byte in self.bytes {
            if zeros == 2 && byte <= 3 {
                nal.push(3); // emulation_prevention_three_byte
                zeros = 0;
            }
            nal.push(byte);
            zeros = if byte == 0 { zeros + 1 } else { 0 };
        }
        nal
    }
}

pub(super) fn config(w: u32, h: u32) -> Vec<u8> {
    let mut sps = Bits::default();
    sps.bytes.extend([66, 0xc0, 31]); // constrained baseline, level 3.1
    sps.ue(0); // seq_parameter_set_id
    sps.ue(0); // 4-bit frame_num
    sps.ue(2); // pic_order_cnt_type
    sps.ue(1); // max_num_ref_frames
    sps.bit(false); // no frame_num gaps
    sps.ue(w.div_ceil(16) - 1);
    sps.ue(h.div_ceil(16) - 1);
    sps.bit(true); // frame_mbs_only_flag
    sps.bit(true); // direct_8x8_inference_flag
    sps.bit(true); // crop padded edges, measured in chroma samples
    sps.ue(0);
    sps.ue((w.next_multiple_of(16) - w) / 2);
    sps.ue(0);
    sps.ue((h.next_multiple_of(16) - h) / 2);
    sps.bit(false); // container provides timing
    let sps = sps.nal(0x67);

    let mut pps = Bits::default();
    pps.ue(0); // pic_parameter_set_id
    pps.ue(0); // seq_parameter_set_id
    pps.bit(false); // CAVLC
    pps.bit(false); // no bottom field order count
    pps.ue(0); // single slice group
    pps.ue(0); // num_ref_idx_l0_default_active_minus1
    pps.ue(0); // num_ref_idx_l1_default_active_minus1
    pps.bit(false); // no weighted prediction
    pps.bit(false);
    pps.bit(false); // weighted_bipred_idc = 0
    pps.ue(0); // QP offset
    pps.ue(0); // QS offset
    pps.ue(0); // chroma QP offset
    pps.bit(true); // deblocking_filter_control_present_flag
    pps.bit(false); // constrained_intra_pred_flag
    pps.bit(false); // redundant_pic_cnt_present_flag
    let pps = pps.nal(0x68);

    // AVCDecoderConfigurationRecord: four-byte NAL lengths, one SPS and one PPS.
    let mut config = vec![1, sps[1], sps[2], sps[3], 0xff, 0xe1];
    config.extend((sps.len() as u16).to_be_bytes());
    config.extend(sps);
    config.push(1);
    config.extend((pps.len() as u16).to_be_bytes());
    config.extend(pps);
    config
}

pub(super) fn picture(frame: &RgbFrame, index: usize) -> Vec<u8> {
    let mut slice = Bits::default();
    slice.ue(0); // first_mb_in_slice
    slice.ue(2); // I slice
    slice.ue(0); // PPS
    for _ in 0..4 {
        slice.bit(false); // frame_num = 0 for every IDR
    }
    slice.ue((index & 1) as u32); // consecutive IDRs must use different IDs
    slice.bit(false); // no_output_of_prior_pics_flag
    slice.bit(false); // long_term_reference_flag
    slice.ue(0); // slice_qp_delta
    slice.ue(1); // disable_deblocking_filter_idc
    for y in (0..frame.height as usize).step_by(16) {
        for x in (0..frame.width as usize).step_by(16) {
            slice.ue(25); // I_PCM
            slice.used = 0; // pcm_alignment_zero_bit
            slice.bytes.extend(block(frame, x, y));
        }
    }
    slice.nal(0x65)
}

// BT.601 limited range. Replicate only the visible edge of this picture into
// padding. Never read adjacent memory or bytes from another presentation time.
fn block(frame: &RgbFrame, x: usize, y: usize) -> [u8; 384] {
    let mut out = [0; 384];
    let width = frame.width as usize;
    let height = frame.height as usize;
    for j in 0..8 {
        for i in 0..8 {
            let mut cb = 0;
            let mut cr = 0;
            for dy in 0..2 {
                for dx in 0..2 {
                    let px = i * 2 + dx;
                    let py = j * 2 + dy;
                    let col = (x + px).min(width - 1);
                    let row = (y + py).min(height - 1);
                    let offset = (row * width + col) * 3;
                    let [r, g, b] = [0, 1, 2].map(|k| i32::from(frame.data[offset + k]));
                    out[py * 16 + px] = (16 + ((66 * r + 129 * g + 25 * b + 128) >> 8)) as u8;
                    cb += -38 * r - 74 * g + 112 * b;
                    cr += 112 * r - 94 * g - 18 * b;
                }
            }
            out[256 + j * 8 + i] = (128 + ((cb + 512) >> 10)) as u8;
            out[320 + j * 8 + i] = (128 + ((cr + 512) >> 10)) as u8;
        }
    }
    out
}
