//! Bounded H.264 SPS VUI timing reader for the Linux camera's coded rate.
//!
//! Syntax order follows FFmpeg's H.264 SPS/VUI readers:
//! https://github.com/FFmpeg/FFmpeg/blob/master/libavcodec/h264_ps.c
//! x264 writes the camera's time base into these VUI fields:
//! https://github.com/mstorsjo/x264/blob/master/encoder/set.c

use record_core::{error_codes, RecordError, Result};

const MAX_SPS_BYTES: usize = 4096;

fn invalid(cause: impl Into<String>) -> RecordError {
    RecordError::new(
        error_codes::CAPTURE,
        "Cannot read the camera's coded frame rate",
        cause,
    )
    .with_action("Use a camera encoding with progressive H.264 SPS timing information.")
}

struct Bits<'a> {
    data: &'a [u8],
    pos: usize,
}

impl Bits<'_> {
    fn bit(&mut self) -> Result<u32> {
        let byte = *self
            .data
            .get(self.pos / 8)
            .ok_or_else(|| invalid("SPS ends before its timing information"))?;
        let value = u32::from((byte >> (7 - self.pos % 8)) & 1);
        self.pos += 1;
        Ok(value)
    }

    fn bits(&mut self, count: usize) -> Result<u32> {
        if count > 32 {
            return Err(invalid("SPS field is too wide"));
        }
        let mut value = 0u32;
        for _ in 0..count {
            value = (value << 1) | self.bit()?;
        }
        Ok(value)
    }

    fn ue(&mut self) -> Result<u32> {
        let mut zeros = 0usize;
        while self.bit()? == 0 {
            zeros += 1;
            if zeros > 30 {
                return Err(invalid("SPS Exp-Golomb field is too wide"));
            }
        }
        let suffix = self.bits(zeros)?;
        Ok(((1u32 << zeros) - 1) + suffix)
    }

    fn se(&mut self) -> Result<i32> {
        let value = self.ue()?;
        let half = i32::try_from(value.div_ceil(2))
            .map_err(|_| invalid("SPS signed field is too wide"))?;
        Ok(if value & 1 == 0 { -half } else { half })
    }

    fn scaling_list(&mut self, size: usize) -> Result<()> {
        let mut last = 8i32;
        let mut next = 8i32;
        for _ in 0..size {
            if next != 0 {
                let delta = self.se()?;
                next = (last + delta).rem_euclid(256);
            }
            if next != 0 {
                last = next;
            }
        }
        Ok(())
    }
}

fn rbsp(nal: &[u8]) -> Result<Vec<u8>> {
    if nal.len() < 4 || nal.len() > MAX_SPS_BYTES {
        return Err(invalid("SPS NAL length is outside the supported bound"));
    }
    if nal[0] & 0x9f != 0x07 {
        return Err(invalid("Camera data is not an H.264 SPS NAL"));
    }
    let mut out = Vec::with_capacity(nal.len() - 1);
    let mut zeros = 0usize;
    for (index, &byte) in nal.iter().enumerate().skip(1) {
        if zeros >= 2 && byte == 3 {
            if !matches!(nal.get(index + 1), Some(0..=3)) {
                return Err(invalid("SPS emulation-prevention byte is malformed"));
            }
            zeros = 0;
            continue;
        }
        if zeros >= 2 && byte <= 2 {
            return Err(invalid("SPS contains an unescaped start-code sequence"));
        }
        out.push(byte);
        zeros = if byte == 0 { (zeros + 1).min(2) } else { 0 };
    }
    Ok(out)
}

fn gcd(mut a: u32, mut b: u32) -> u32 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

/// Reads only the coded nominal rate; container timestamps are not consulted.
pub(super) fn frame_rate(sps_nal: &[u8]) -> Result<(u32, u32)> {
    let data = rbsp(sps_nal)?;
    let mut b = Bits {
        data: &data,
        pos: 0,
    };
    let profile = b.bits(8)?;
    let constraints = b.bits(8)?;
    let _level = b.bits(8)?;
    if !matches!(
        profile,
        44 | 66
            | 77
            | 83
            | 86
            | 88
            | 100
            | 110
            | 118
            | 122
            | 128
            | 134
            | 135
            | 138
            | 139
            | 144
            | 244
    ) || constraints & 0x03 != 0
    {
        return Err(invalid("SPS profile or constraint flags are unsupported"));
    }
    if b.ue()? > 31 {
        return Err(invalid("SPS sequence ID is invalid"));
    }
    if !matches!(profile, 66 | 77 | 88) {
        let chroma = b.ue()?;
        if chroma > 3 {
            return Err(invalid("SPS chroma format is invalid"));
        }
        if chroma == 3 {
            b.bit()?;
        } // separate_colour_plane_flag
        if b.ue()? > 6 || b.ue()? > 6 {
            return Err(invalid("SPS bit depth is unsupported"));
        }
        b.bit()?; // qpprime_y_zero_transform_bypass_flag
        if b.bit()? != 0 {
            for i in 0..if chroma == 3 { 12 } else { 8 } {
                if b.bit()? != 0 {
                    b.scaling_list(if i < 6 { 16 } else { 64 })?;
                }
            }
        }
    }
    if b.ue()? > 12 {
        return Err(invalid("SPS frame-number width is unsupported"));
    }
    match b.ue()? {
        0 => {
            if b.ue()? > 12 {
                return Err(invalid("SPS picture-order width is unsupported"));
            }
        }
        1 => {
            b.bit()?;
            b.se()?;
            b.se()?;
            let count = b.ue()?;
            if count > 255 {
                return Err(invalid("SPS picture-order cycle is too long"));
            }
            for _ in 0..count {
                b.se()?;
            }
        }
        2 => {}
        _ => return Err(invalid("SPS picture-order type is invalid")),
    }
    if b.ue()? > 16 {
        return Err(invalid("SPS reference-frame count is unsupported"));
    }
    b.bit()?; // gaps_in_frame_num_value_allowed_flag
    if b.ue()? > 65535 || b.ue()? > 65535 {
        return Err(invalid("SPS picture size is unsupported"));
    }
    if b.bit()? == 0 {
        return Err(invalid("Interlaced H.264 SPS is unsupported"));
    }
    b.bit()?; // direct_8x8_inference_flag
    if b.bit()? != 0 {
        for _ in 0..4 {
            b.ue()?; // frame crop offsets
        }
    }
    if b.bit()? == 0 {
        return Err(invalid("SPS has no VUI timing information"));
    }
    if b.bit()? != 0 && b.bits(8)? == 255 {
        b.bits(16)?;
        b.bits(16)?;
    }
    if b.bit()? != 0 {
        b.bit()?; // overscan_appropriate_flag
    }
    if b.bit()? != 0 {
        b.bits(3)?; // video_format
        b.bit()?; // video_full_range_flag
        if b.bit()? != 0 {
            b.bits(8)?;
            b.bits(8)?;
            b.bits(8)?;
        }
    }
    if b.bit()? != 0 {
        b.ue()?;
        b.ue()?;
    }
    if b.bit()? == 0 {
        return Err(invalid("SPS VUI has no timing information"));
    }
    let units = b.bits(32)?;
    let scale = b.bits(32)?;
    let fixed = b.bit()?;
    if units == 0 || scale == 0 {
        return Err(invalid("SPS VUI timing values must be positive"));
    }
    if fixed == 0 {
        return Err(invalid("SPS does not declare a fixed frame rate"));
    }
    let denominator = u64::from(units) * 2;
    let divisor = gcd(scale, units) as u64;
    // Reduce against the full denominator, including the factor of two.
    let divisor = if (u64::from(scale) / divisor).is_multiple_of(2) {
        divisor * 2
    } else {
        divisor
    };
    let numerator = u64::from(scale) / divisor;
    let denominator = denominator / divisor;
    Ok((
        u32::try_from(numerator).map_err(|_| invalid("SPS frame rate is too large"))?,
        u32::try_from(denominator)
            .map_err(|_| invalid("SPS frame-rate denominator is too large"))?,
    ))
}
