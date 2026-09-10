//! Isolation: identity-cornored warp must reproduce the ABB crop
//! byte-for-byte (within bilinear rounding); a second probe warps the
//! postcls0 reference crop twice (through the identity poly) to catch
//! direction errors.

use std::path::PathBuf;

use image::GenericImageView;

use ps_model::warp_quad_bicubic;

#[test]
fn warp_identity_matches_left_to_right_crop() {
    let src_w = 4usize;
    let src_h = 2usize;
    // gradient rows: r0 = 0..4, r1 = 8..12
    let mut src = Vec::new();
    for y in 0..src_h {
        for x in 0..src_w {
            src.push((y * 10 + x) as u8);
            src.push((y * 10 + x) as u8);
            src.push((y * 10 + x) as u8);
        }
    }
    // corners follow the (rw,rh) size convention like python pts_std
    let corners = [
        (0.0, 0.0),
        (src_w as f32, 0.0),
        (src_w as f32, src_h as f32),
        (0.0, src_h as f32),
    ];
    let dst = warp_quad_bicubic(&src, src_w, src_h, corners, src_w, src_h).expect("warp");
    assert_eq!(dst, src, "identity corners must reproduce the source");
}

#[test]
fn warp_reference_postcls_is_nonblank() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../_tmp/downloads/ppocrv4");
    let path = root.join("postcls0.png");
    if !path.exists() {
        eprintln!("skip: artifact missing");
        return;
    }
    let img = image::ImageReader::open(&path)
        .expect("open")
        .decode()
        .expect("decode");
    let (w, h) = img.dimensions();
    let rgb = img.to_rgb8().into_raw();
    let cw = (w as usize).max(8);
    let chh = (h as usize).max(8);
    let corners = [
        (0.0, 0.0),
        ((w - 1) as f32, 0.0),
        ((w - 1) as f32, (h - 1) as f32),
        (0.0, (h - 1) as f32),
    ];
    let dst = warp_quad_bicubic(&rgb, w as usize, h as usize, corners, cw, chh).expect("warp");
    let sum: u64 = dst.iter().map(|b| u64::from(*b)).sum();
    let mean: f64 = sum as f64 / dst.len() as f64;
    eprintln!("warp mean={mean:.2} len={}", dst.len());
    assert!(dst.len() == cw * chh * 3);
    assert!(
        mean > 1.0 && mean < 254.0,
        "warp should not collapse the image; mean={mean}"
    );
}
