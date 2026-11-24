//! Bounded separable Catmull-Rom resampling over a *borrowed* RGB8 frame.
//!
//! Why this exists: `image::imageops::resize` needs an owned `ImageBuffer`,
//! so the CLIP / PicoDet preprocess paths had to clone the whole decoded
//! plane (`rgb.to_vec()`) before downscaling it to 224/416 — 17,978,112 B
//! for a 2448x2448 photo, allocated through the infallible allocator at the
//! exact moment the process died with `0xc0000409` (see the 2026-11-23
//! daemon stderr: 25 ORT `bad allocation` + `memory allocation of 17978112
//! bytes failed`). The clone also scaled with the source, and the resize
//! destination grew with the aspect ratio (a 1x8192 frame wanted ~1.2 GiB).
//!
//! This module keeps the *same* math as `image` 0.25 `resize` (vertical
//! sample into f32 rows, then horizontal sample with per-output-pixel
//! normalized Catmull-Rom weights, clamp to [0,255], round-half-away) but
//! reads the source in place and only materializes what the caller keeps:
//!
//! - one intermediate row of `src_w * 4` f32 (<= 128 KiB at the 8192-px
//!   decode axis cap), rebuilt per output row and reused;
//! - the normalized CHW destination (`3 * crop_w * crop_h` f32 — 602 KiB
//!   for CLIP, 1.9 MiB for PicoDet), reserved with `try_reserve_exact`.
//!
//! The crop window is applied *after* the resample in output space, so the
//! centre-crop semantics of the official CLIP transform are unchanged; the
//! intermediate keeps the full `dst_w` grid, so only rows/columns inside
//! the crop are ever produced. Total live bytes are therefore independent
//! of the source resolution and of the aspect ratio.

#[derive(Debug)]
pub(crate) enum ResampleError {
    Input(String),
    ResourceLimit(String),
}

pub(crate) struct ResamplePlan {
    /// Size of the full resampled grid (before the crop window).
    pub dst_w: u32,
    pub dst_h: u32,
    /// Crop window in resampled space; must lie inside `dst_w x dst_h`.
    pub crop_x: u32,
    pub crop_y: u32,
    pub crop_w: u32,
    pub crop_h: u32,
    /// Per-channel standardization applied to the rounded u8 value:
    /// `(v / 255 - mean[c]) / std[c]`.
    pub mean: [f32; 3],
    pub std: [f32; 3],
}

/// Catmull-Rom (Mitchell-Netravali b=0, c=0.5), identical to
/// `image::imageops::FilterType::CatmullRom`.
fn catmullrom_kernel(x: f32) -> f32 {
    let a = x.abs();
    let b = 0.0f32;
    let c = 0.5f32;
    let k = if a < 1.0 {
        (12.0 - 9.0 * b - 6.0 * c) * a.powi(3)
            + (-18.0 + 12.0 * b + 6.0 * c) * a.powi(2)
            + (6.0 - 2.0 * b)
    } else if a < 2.0 {
        (-b - 6.0 * c) * a.powi(3)
            + (6.0 * b + 30.0 * c) * a.powi(2)
            + (-12.0 * b - 48.0 * c) * a
            + (8.0 * b + 24.0 * c)
    } else {
        0.0
    };
    k / 6.0
}

const SUPPORT: f32 = 2.0;

fn try_zeroed_f32(len: usize) -> Result<Vec<f32>, ResampleError> {
    let mut out: Vec<f32> = Vec::new();
    out.try_reserve_exact(len)
        .map_err(|e| ResampleError::ResourceLimit(format!("f32 buffer {len}: {e}")))?;
    out.resize(len, 0.0);
    Ok(out)
}

/// Filter tap window for one output coordinate, mirroring `image`
/// `vertical_sample`/`horizontal_sample` (`input = (out + 0.5) * ratio`,
/// clamped to `[0, src_len)`, `sratio` floored at 1.0 for upscales).
fn tap_window(out_index: u32, src_len: u32, dst_len: u32) -> (u32, u32, f32, f32) {
    let ratio = src_len as f32 / dst_len as f32;
    let sratio = if ratio < 1.0 { 1.0 } else { ratio };
    let support = SUPPORT * sratio;
    let input = (out_index as f32 + 0.5) * ratio;
    let left = ((input - support).floor() as i64).clamp(0, src_len as i64 - 1) as u32;
    let right = ((input + support).ceil() as i64).clamp(left as i64 + 1, src_len as i64) as u32;
    (left, right, ratio, sratio)
}

/// Normalized kernel weights for `out_index`. Accumulation order matches
/// `image`, so sums are bit-identical. A non-finite or zero weight sum
/// would make `image` panic in `to_u8().unwrap()`; here it degrades to
/// nearest-neighbour instead of aborting.
fn fill_weights(
    weights: &mut Vec<f32>,
    out_index: u32,
    left: u32,
    right: u32,
    ratio: f32,
    sratio: f32,
) -> Result<(), ResampleError> {
    let input = (out_index as f32 + 0.5) * ratio - 0.5;
    let taps = (right - left) as usize;
    weights.clear();
    weights
        .try_reserve(taps)
        .map_err(|e| ResampleError::ResourceLimit(format!("weights {taps}: {e}")))?;
    let mut sum = 0.0f32;
    for i in left..right {
        let w = catmullrom_kernel((i as f32 - input) / sratio);
        weights.push(w);
        sum += w;
    }
    if !sum.is_finite() || sum == 0.0 {
        weights.clear();
        let nearest = ((out_index as f32 + 0.5) * ratio).floor() as i64;
        let nearest = nearest.clamp(left as i64, right as i64 - 1) as u32;
        weights.extend((left..right).map(|i| if i == nearest { 1.0 } else { 0.0 }));
        return Ok(());
    }
    for w in weights.iter_mut() {
        *w /= sum;
    }
    Ok(())
}

/// Resamples `src_w x src_h` RGB8 into the crop window of the
/// `dst_w x dst_h` grid and returns normalized CHW f32 planes.
pub(crate) fn rgb_catmullrom_crop_chw(
    rgb: &[u8],
    src_w: u32,
    src_h: u32,
    plan: &ResamplePlan,
) -> Result<Vec<f32>, ResampleError> {
    if src_w == 0 || src_h == 0 || plan.dst_w == 0 || plan.dst_h == 0 {
        return Err(ResampleError::Input("zero-sized resample".to_owned()));
    }
    let crop_end_w = plan
        .crop_x
        .checked_add(plan.crop_w)
        .ok_or_else(|| ResampleError::Input("crop window overflow".to_owned()))?;
    let crop_end_h = plan
        .crop_y
        .checked_add(plan.crop_h)
        .ok_or_else(|| ResampleError::Input("crop window overflow".to_owned()))?;
    if plan.crop_w == 0 || plan.crop_h == 0 || crop_end_w > plan.dst_w || crop_end_h > plan.dst_h {
        return Err(ResampleError::Input(
            "crop window outside dst grid".to_owned(),
        ));
    }
    let src_len = (src_w as usize)
        .checked_mul(src_h as usize)
        .and_then(|p| p.checked_mul(3))
        .ok_or_else(|| ResampleError::Input("source size overflow".to_owned()))?;
    if rgb.len() < src_len {
        return Err(ResampleError::Input(format!(
            "rgb buffer {} does not match {src_w}x{src_h}x3",
            rgb.len()
        )));
    }
    let plane = (plan.crop_w as usize)
        .checked_mul(plan.crop_h as usize)
        .ok_or_else(|| ResampleError::Input("crop plane overflow".to_owned()))?;
    let total = plane
        .checked_mul(3)
        .ok_or_else(|| ResampleError::Input("crop plane overflow".to_owned()))?;
    let row_len = (src_w as usize)
        .checked_mul(4)
        .ok_or_else(|| ResampleError::Input("row size overflow".to_owned()))?;
    let mut out = try_zeroed_f32(total)?;
    let mut row = try_zeroed_f32(row_len)?;
    let mut weights: Vec<f32> = Vec::new();
    let src_w_us = src_w as usize;
    for oy in plan.crop_y..crop_end_h {
        let (left, right, ratio, sratio) = tap_window(oy, src_h, plan.dst_h);
        fill_weights(&mut weights, oy, left, right, ratio, sratio)?;
        row.fill(0.0);
        for i in left..right {
            let w = weights[(i - left) as usize];
            let base = i as usize * src_w_us * 3;
            let row_i = &rgb[base..base + src_w_us * 3];
            for x in 0..src_w_us {
                let src = x * 3;
                let cell = x * 4;
                row[cell] += f32::from(row_i[src]) * w;
                row[cell + 1] += f32::from(row_i[src + 1]) * w;
                row[cell + 2] += f32::from(row_i[src + 2]) * w;
            }
        }
        let out_row = (oy - plan.crop_y) as usize * plan.crop_w as usize;
        for ox in plan.crop_x..crop_end_w {
            let (left, right, ratio, sratio) = tap_window(ox, src_w, plan.dst_w);
            fill_weights(&mut weights, ox, left, right, ratio, sratio)?;
            let cell = out_row + (ox - plan.crop_x) as usize;
            for c in 0..3 {
                let mut t = 0.0f32;
                for i in left..right {
                    t += row[i as usize * 4 + c] * weights[(i - left) as usize];
                }
                let q = t.clamp(0.0, 255.0).round() as u8;
                out[c * plane + cell] = (f32::from(q) / 255.0 - plan.mean[c]) / plan.std[c];
            }
        }
    }
    Ok(out)
}
#[cfg(test)]
mod tests {
    use super::*;
    use image::imageops::FilterType;

    /// Deterministic LCG frames: full 0..=255 channel coverage, no fixture.
    fn frame(w: u32, h: u32) -> Vec<u8> {
        let mut state = 0x1234_5678u32;
        let mut out = Vec::with_capacity(w as usize * h as usize * 3);
        for _ in 0..w as usize * h as usize * 3 {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            out.push((state >> 24) as u8);
        }
        out
    }

    /// The exact pre-2026-11-24 implementation (clone + image resize +
    /// crop + normalize). Kept only as the numerical oracle, so its
    /// signature mirrors the old call site verbatim.
    #[allow(clippy::too_many_arguments)]
    fn legacy_chw(
        rgb: &[u8],
        w: u32,
        h: u32,
        new_w: u32,
        new_h: u32,
        crop_x: u32,
        crop_y: u32,
        crop_w: u32,
        crop_h: u32,
        mean: [f32; 3],
        std: [f32; 3],
    ) -> Vec<f32> {
        let img = image::RgbImage::from_raw(w, h, rgb.to_vec()).expect("legacy frame");
        let resized = image::imageops::resize(&img, new_w, new_h, FilterType::CatmullRom);
        let plane = crop_w as usize * crop_h as usize;
        let mut pixels = vec![0f32; 3 * plane];
        for y in 0..crop_h {
            for x in 0..crop_w {
                let px = resized.get_pixel(crop_x + x, crop_y + y);
                let cell = y as usize * crop_w as usize + x as usize;
                for (c, channel) in px.0.iter().enumerate() {
                    pixels[c * plane + cell] = (f32::from(*channel) / 255.0 - mean[c]) / std[c];
                }
            }
        }
        pixels
    }

    fn assert_bit_identical(got: &[f32], want: &[f32], label: &str) {
        assert_eq!(got.len(), want.len(), "{label}: length");
        for (i, (g, e)) in got.iter().zip(want.iter()).enumerate() {
            assert_eq!(g.to_bits(), e.to_bits(), "{label}: cell {i}: {g} != {e}");
        }
    }

    const CLIP_MEAN: [f32; 3] = [0.481_454_7, 0.457_827_5, 0.408_210_7];
    const CLIP_STD: [f32; 3] = [0.268_629_6, 0.261_302_6, 0.275_777_1];
    const IMAGENET_MEAN: [f32; 3] = [0.485, 0.456, 0.406];
    const IMAGENET_STD: [f32; 3] = [0.229, 0.224, 0.225];

    fn clip_plan(w: u32, h: u32) -> (ResamplePlan, u32, u32) {
        let side = 224u32;
        let (new_w, new_h) = if w <= h {
            (side, (h as f32 / w as f32 * side as f32).round() as u32)
        } else {
            ((w as f32 / h as f32 * side as f32).round() as u32, side)
        };
        let plan = ResamplePlan {
            dst_w: new_w,
            dst_h: new_h,
            crop_x: (new_w - side) / 2,
            crop_y: (new_h - side) / 2,
            crop_w: side,
            crop_h: side,
            mean: CLIP_MEAN,
            std: CLIP_STD,
        };
        (plan, new_w, new_h)
    }

    #[test]
    fn clip_preprocess_is_bit_identical_to_legacy_resize_across_sizes() {
        // Square, portrait, landscape, tiny, odd, and two extreme ratios.
        for (w, h) in [
            (224u32, 224u32),
            (2, 2),
            (37, 11),
            (11, 37),
            (233, 120),
            (120, 233),
            (1, 97),
            (97, 1),
            (3, 511),
        ] {
            let rgb = frame(w, h);
            let (plan, new_w, new_h) = clip_plan(w, h);
            let got = rgb_catmullrom_crop_chw(&rgb, w, h, &plan).expect("new path");
            let want = legacy_chw(
                &rgb,
                w,
                h,
                new_w,
                new_h,
                plan.crop_x,
                plan.crop_y,
                224,
                224,
                CLIP_MEAN,
                CLIP_STD,
            );
            assert_bit_identical(&got, &want, &format!("clip {w}x{h} -> {new_w}x{new_h}"));
        }
    }

    #[test]
    fn det_preprocess_is_bit_identical_to_legacy_squash_resize() {
        let side = 416u32;
        for (w, h) in [
            (416u32, 416u32),
            (832, 208),
            (208, 832),
            (1, 416),
            (416, 1),
            (7, 3),
            (300, 199),
        ] {
            let rgb = frame(w, h);
            let plan = ResamplePlan {
                dst_w: side,
                dst_h: side,
                crop_x: 0,
                crop_y: 0,
                crop_w: side,
                crop_h: side,
                mean: IMAGENET_MEAN,
                std: IMAGENET_STD,
            };
            let got = rgb_catmullrom_crop_chw(&rgb, w, h, &plan).expect("new path");
            let want = legacy_chw(
                &rgb,
                w,
                h,
                side,
                side,
                0,
                0,
                side,
                side,
                IMAGENET_MEAN,
                IMAGENET_STD,
            );
            assert_bit_identical(&got, &want, &format!("det {w}x{h}"));
        }
    }

    #[test]
    fn extreme_aspect_ratio_uses_bounded_scratch() {
        // The legacy path needed a 224 x 8192 grid (~5.5 MB u8) to crop 224;
        // the new path materializes only the destination and one row.
        let (w, h) = (8192u32, 1u32);
        let rgb = frame(w, h);
        let (plan, _, _) = clip_plan(w, h);
        let out = rgb_catmullrom_crop_chw(&rgb, w, h, &plan).expect("extreme ratio");
        assert_eq!(out.len(), 3 * 224 * 224);
        assert!(out.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn identity_resize_matches_source_values() {
        let (w, h) = (224u32, 224u32);
        let mut rgb = vec![0u8; (w * h * 3) as usize];
        for i in 0..(w * h) as usize {
            rgb[i * 3] = (i % 256) as u8;
            rgb[i * 3 + 1] = ((i / 3) % 256) as u8;
            rgb[i * 3 + 2] = ((i * 7) % 256) as u8;
        }
        let plan = ResamplePlan {
            dst_w: w,
            dst_h: h,
            crop_x: 0,
            crop_y: 0,
            crop_w: w,
            crop_h: h,
            mean: [0.0; 3],
            std: [1.0; 3],
        };
        let out = rgb_catmullrom_crop_chw(&rgb, w, h, &plan).expect("identity");
        let plane = (w * h) as usize;
        for i in 0..plane {
            assert_eq!(out[i], f32::from(rgb[i * 3]) / 255.0);
            assert_eq!(out[plane + i], f32::from(rgb[i * 3 + 1]) / 255.0);
            assert_eq!(out[2 * plane + i], f32::from(rgb[i * 3 + 2]) / 255.0);
        }
    }

    #[test]
    fn rejects_zero_dims_bad_buffer_and_out_of_grid_crop() {
        let rgb = frame(4, 4);
        let ok = ResamplePlan {
            dst_w: 4,
            dst_h: 4,
            crop_x: 0,
            crop_y: 0,
            crop_w: 4,
            crop_h: 4,
            mean: [0.0; 3],
            std: [1.0; 3],
        };
        assert!(matches!(
            rgb_catmullrom_crop_chw(&rgb, 0, 4, &ok),
            Err(ResampleError::Input(_))
        ));
        assert!(matches!(
            rgb_catmullrom_crop_chw(&rgb, 4, 0, &ok),
            Err(ResampleError::Input(_))
        ));
        assert!(matches!(
            rgb_catmullrom_crop_chw(&rgb[..5], 4, 4, &ok),
            Err(ResampleError::Input(_))
        ));
        let mut bad = ResamplePlan {
            dst_w: 4,
            dst_h: 4,
            crop_x: 3,
            crop_y: 3,
            crop_w: 2,
            crop_h: 2,
            mean: [0.0; 3],
            std: [1.0; 3],
        };
        assert!(matches!(
            rgb_catmullrom_crop_chw(&rgb, 4, 4, &bad),
            Err(ResampleError::Input(_))
        ));
        bad.crop_w = 0;
        bad.crop_x = 0;
        bad.crop_y = 0;
        bad.crop_h = 0;
        assert!(matches!(
            rgb_catmullrom_crop_chw(&rgb, 4, 4, &bad),
            Err(ResampleError::Input(_))
        ));
        // u32 boundary: crop_x + crop_w must not wrap.
        let wrap = ResamplePlan {
            dst_w: 4,
            dst_h: 4,
            crop_x: u32::MAX,
            crop_y: 0,
            crop_w: 2,
            crop_h: 1,
            mean: [0.0; 3],
            std: [1.0; 3],
        };
        assert!(matches!(
            rgb_catmullrom_crop_chw(&rgb, 4, 4, &wrap),
            Err(ResampleError::Input(_))
        ));
    }
}
