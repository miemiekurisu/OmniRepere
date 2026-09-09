use image::{DynamicImage, ImageFormat};
#[test]
fn dump_jpeg_head() {
    let dir = std::env::temp_dir().join(format!("psd-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let img = DynamicImage::new_rgb8(48, 48);
    let rgb = img.to_rgb8();
    let path = dir.join("x.jpg");
    rgb.save_with_format(&path, ImageFormat::Jpeg).unwrap();
    let head = std::fs::read(&path).unwrap();
    println!(
        "len={} head={:02x?}",
        head.len().min(80),
        &head[..head.len().min(80)]
    );
    let _ = std::fs::remove_dir_all(&dir);
}
