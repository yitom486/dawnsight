//! Prepare Linux fallback textures for an SDR surface. The planar shader
//! expects 8-bit SDR. HDR must retain its precision until tone mapping.
use alhazen_core::{convert, decode::YuvFrame};
use std::borrow::Cow;

pub(super) enum Image<'a> {
    Planar(Cow<'a, YuvFrame>),
    Bgra(Vec<u8>),
}

pub(super) fn prepare(frame: &YuvFrame) -> alhazen_core::Result<Image<'_>> {
    if frame.color.transfer.is_hdr() {
        let mut pixels = Vec::new();
        convert::frame_to_bgra(frame, &mut pixels)?;
        Ok(Image::Bgra(pixels))
    } else if frame.u16_planes().is_some() {
        Ok(Image::Planar(Cow::Owned(convert::to_8bit(frame))))
    } else {
        Ok(Image::Planar(Cow::Borrowed(frame)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alhazen_core::color::{tonemap, ColorInfo, ColorMatrix, Transfer};
    use alhazen_core::decode::{PixelLayout, YuvPlanes};

    fn gray_ramp(transfer: Transfer) -> YuvFrame {
        let mut color = ColorInfo::sdr(ColorMatrix::Bt2020, false);
        color.transfer = transfer;
        YuvFrame {
            width: 4,
            height: 2,
            layout: PixelLayout::I420,
            planes: YuvPlanes::U16([
                vec![64, 283, 502, 721, 65, 284, 503, 722],
                vec![512; 2],
                vec![512; 2],
            ]),
            bit_depth: 10,
            strides: [4, 2, 2],
            color,
            pts: std::time::Duration::ZERO,
        }
    }

    #[test]
    fn hdr_fallback_matches_the_reference_curve_before_quantization() {
        for transfer in [Transfer::Pq, Transfer::Hlg] {
            let frame = gray_ramp(transfer);
            let Image::Bgra(bytes) = prepare(&frame).unwrap() else {
                panic!("HDR reached the SDR planar shader");
            };
            assert_eq!(bytes.len(), 8 * 4);
            for (&y, pixel) in frame.u16_planes().unwrap()[0]
                .iter()
                .zip(bytes.as_chunks::<4>().0)
            {
                let level = (f64::from(y) - 64.0) / 876.0;
                let rgb = tonemap::tonemap_pixel(
                    [level; 3],
                    transfer,
                    frame.color.primaries,
                    tonemap::DEFAULT_PEAK_NITS,
                );
                for (channel, expected) in pixel[..3].iter().zip(rgb.into_iter().rev()) {
                    assert!(
                        channel.abs_diff((expected * 255.0).round() as u8) <= 1,
                        "{transfer:?}, Y={y}, got {pixel:?}, expected {rgb:?}"
                    );
                }
                assert_eq!(pixel[3], 255);
            }
        }
    }

    #[test]
    fn sdr_keeps_planar_upload_and_borrows_eight_bit_frames() {
        let frame = gray_ramp(Transfer::Sdr);
        let Image::Planar(Cow::Owned(narrow)) = prepare(&frame).unwrap() else {
            panic!("expected an 8-bit copy");
        };
        assert_eq!(
            narrow.u8_planes().unwrap()[0],
            [16, 70, 125, 180, 16, 71, 125, 180]
        );
        assert_eq!(narrow.color, frame.color);
        assert!(matches!(
            prepare(&narrow),
            Ok(Image::Planar(Cow::Borrowed(_)))
        ));
    }
}
