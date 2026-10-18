//! CPU software rasterizer for egui's tessellated meshes (v1.3 GPU-free front end).
//!
//! egui only produces triangle meshes (`epaint::ClippedPrimitive`); it ships no
//! rasterizer (emilk/egui#1129 is still open upstream). This module rasterizes
//! those meshes entirely on the CPU:
//!
//! - half-plane triangle fill with a top-left edge rule (GPU-compatible
//!   ownership of shared edges, so feathered seams are never double-blended);
//! - barycentric interpolation of per-vertex uv and premultiplied color
//!   (egui 0.36 / ecolor 0.36 store Color32 premultiplied);
//! - nearest / bilinear texture sampling from a bounded premultiplied RGBA8
//!   texture store fed by `epaint::TexturesDelta`;
//! - premultiplied SrcOver compositing into an RGBA8 framebuffer, matching
//!   what eframe's GL backend produces for an opaque window.
//!
//! No GPU, hard caps on texture bytes and framebuffer pixels. SIMD is only
//! reached through runtime feature detection; non-x86_64 keeps a safe scalar
//! fallback with identical SrcOver rounding.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};

use egui::epaint::textures::{TextureFilter, TextureOptions, TexturesDelta};
use egui::epaint::{ClippedPrimitive, ImageDelta, Mesh, Primitive, TextureId, Vertex};
use egui::{Color32, Pos2, Rect, pos2};

/// Premultiplied SrcOver for a span of RGBA8 pixels.
///
/// The scalar expression matches the SSE4.1 fast path exactly: each channel is
/// rounded with `(x + 127) / 255`, and the source term is added with u8
/// saturation. This is the same formulation used by mature egui CPU backends.
fn blend_pixel_span_scalar(dst: &mut [[u8; 4]], src: [u8; 4]) {
    for pixel in dst {
        *pixel = blend_pixel_scalar_one(*pixel, src);
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse4.1")]
unsafe fn blend_pixel_span_sse41(dst: &mut [[u8; 4]], src: [u8; 4]) {
    use std::arch::x86_64::*;

    if dst.is_empty() {
        return;
    }

    let src32 = u32::from_le_bytes(src);
    let src64 = u64::from(src32) | (u64::from(src32) << 32);
    let src8 = _mm_set1_epi64x(src64 as i64);
    let inverse_alpha = (0xFF_i16).wrapping_sub(i16::from(src[3]));
    let inverse_alpha16 = _mm_set1_epi16(inverse_alpha);
    let round_bit = _mm_set1_epi16(0x0080);
    let round_div = _mm_set1_epi16(0x0101);

    let (pairs, tail) = dst.as_chunks_mut::<2>();
    for pair in pairs {
        let bytes: &mut [u8; 8] = pair
            .as_flattened_mut()
            .try_into()
            .expect("two RGBA pixels are eight bytes");
        let loaded = i64::from_le_bytes(*bytes);
        let dst8 = _mm_cvtsi64_si128(loaded);
        let dst16 = _mm_cvtepu8_epi16(dst8);
        let scaled = _mm_mullo_epi16(dst16, inverse_alpha16);
        let rounded = _mm_add_epi16(scaled, round_bit);
        let divided = _mm_mulhi_epu16(rounded, round_div);
        let packed = _mm_packus_epi16(divided, divided);
        let blended = _mm_adds_epu8(packed, src8);
        *bytes = (_mm_cvtsi128_si64(blended) as u64).to_le_bytes();
    }

    for pixel in tail {
        *pixel = blend_pixel_scalar_one(*pixel, src);
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn blend_pixel_span_avx2(dst: &mut [[u8; 4]], src: [u8; 4]) {
    use std::arch::x86_64::*;

    if dst.is_empty() {
        return;
    }

    let src32 = u32::from_le_bytes(src);
    let src8 = _mm_set1_epi32(src32 as i32);
    let inverse_alpha = (0xFF_i16).wrapping_sub(i16::from(src[3]));
    let inverse_alpha16 = _mm256_set1_epi16(inverse_alpha);
    let round_bit = _mm256_set1_epi16(0x0080);
    let round_div = _mm256_set1_epi16(0x0101);

    let (quads, tail) = dst.as_chunks_mut::<4>();
    for quad in quads {
        let bytes: &mut [u8; 16] = quad
            .as_flattened_mut()
            .try_into()
            .expect("four RGBA pixels are sixteen bytes");
        let loaded: [u32; 4] = std::array::from_fn(|index| {
            u32::from_le_bytes(bytes[index * 4..index * 4 + 4].try_into().unwrap())
        });
        let dst8 = _mm_setr_epi32(
            loaded[0] as i32,
            loaded[1] as i32,
            loaded[2] as i32,
            loaded[3] as i32,
        );
        let dst16 = _mm256_cvtepu8_epi16(dst8);
        let scaled = _mm256_mullo_epi16(dst16, inverse_alpha16);
        let rounded = _mm256_add_epi16(scaled, round_bit);
        let divided = _mm256_mulhi_epu16(rounded, round_div);
        let low16 = _mm256_castsi256_si128(divided);
        let high16 = _mm256_extracti128_si256(divided, 1);
        let packed = _mm_packus_epi16(low16, high16);
        let blended = _mm_adds_epu8(packed, src8);
        let low64 = _mm_cvtsi128_si64(blended) as u64;
        let high128 = _mm_unpackhi_epi64(blended, _mm_setzero_si128());
        let high64 = _mm_cvtsi128_si64(high128) as u64;
        bytes[..8].copy_from_slice(&low64.to_le_bytes());
        bytes[8..].copy_from_slice(&high64.to_le_bytes());
    }

    for pixel in tail {
        *pixel = blend_pixel_scalar_one(*pixel, src);
    }
}

#[inline]
fn blend_pixel_scalar_one(dst: [u8; 4], src: [u8; 4]) -> [u8; 4] {
    let mut blended = [0; 4];
    let inverse_alpha = 255 - usize::from(src[3]);
    for (index, output) in blended.iter_mut().enumerate() {
        *output = src[index].saturating_add(
            u8::try_from((usize::from(dst[index]) * inverse_alpha + 127) / 255).unwrap_or(u8::MAX),
        );
    }
    blended
}

#[inline]
fn blend_pixel_span(dst: &mut [[u8; 4]], src: [u8; 4]) {
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("avx2") {
        // SAFETY: the AVX2 feature was just detected on the current CPU.
        unsafe { blend_pixel_span_avx2(dst, src) };
        return;
    }

    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("sse4.1") {
        // SAFETY: the SSE4.1 feature was just detected on the current CPU.
        unsafe { blend_pixel_span_sse41(dst, src) };
        return;
    }

    blend_pixel_span_scalar(dst, src);
}

/// Hard cap on the total texture bytes (AGENTS.md: every cache has a hard bound).
pub const MAX_TEXTURE_BYTES: usize = 128 * 1024 * 1024;
/// Hard cap on a single texture side, so a corrupt delta cannot force a huge
/// allocation (AGENTS.md allocation rules).
const MAX_TEXTURE_SIDE: usize = 16_384;
/// Hard cap on framebuffer pixels (~64 MB at 4 bytes/pixel), far above the
/// largest Full Search window.
const MAX_FRAME_PIXELS: usize = 16_777_216;
/// Damage rectangles redrawn in one pass. If egui emits a larger edit, fall
/// back to the whole frame instead of building an unbounded damage list.
pub const MAX_DAMAGE_RECTS: usize = 64;
/// Signatures tracked between passes. UI passes above this bound are rare and
/// are always repainted in full.
pub const MAX_DAMAGE_SIGNATURES: usize = 4_096;

/// Raster-input identity from the previous pass.
#[derive(Debug, Clone, PartialEq)]
pub struct DamageSnapshot {
    pub signatures: Vec<u64>,
    pub rects: Vec<Rect>,
}

/// Whether two frames have the same raster input, and the rectangles that
/// changed when they do not.
#[derive(Debug, Clone, PartialEq)]
pub struct DamagePlan {
    pub unchanged: bool,
    pub snapshot: DamageSnapshot,
    pub rects: Vec<Rect>,
}

/// Returns true when two indexed triangles form one axis-aligned rectangle.
///
/// The area sum rejects two triangles that only share the bounding box without
/// covering it, while the corner check rejects curved or diagonal paths that
/// happen to reach the same total area.
fn solid_quad(
    v0: &Vertex,
    v1: &Vertex,
    v2: &Vertex,
    v3: &Vertex,
    v4: &Vertex,
    v5: &Vertex,
) -> bool {
    let vertices = [v0, v1, v2, v3, v4, v5];
    let mut min_x = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for vertex in vertices {
        min_x = min_x.min(vertex.pos.x);
        max_x = max_x.max(vertex.pos.x);
        min_y = min_y.min(vertex.pos.y);
        max_y = max_y.max(vertex.pos.y);
        if vertex.color != v0.color || vertex.uv != v0.uv {
            return false;
        }
    }
    let width = max_x - min_x;
    let height = max_y - min_y;
    if width <= 0.0 || height <= 0.0 {
        return false;
    }
    let area2 = cross(v0.pos, v1.pos, v2.pos).abs() + cross(v3.pos, v4.pos, v5.pos).abs();
    if (area2 - 2.0 * width * height).abs() > 1.0 {
        return false;
    }
    let is_corner =
        |pos: Pos2| (pos.x == min_x || pos.x == max_x) && (pos.y == min_y || pos.y == max_y);
    vertices.iter().all(|vertex| is_corner(vertex.pos))
}

/// Half-plane intersection for one row of a CCW triangle.
///
/// `w` is the edge function at the first candidate pixel centre and `step`
/// its change for each +1 pixel. Solving `w + n * step >= 0` gives a
/// contiguous span; this keeps large constant-colour triangles from paying
/// three edge tests per pixel. `None` means the row is outside the triangle.
fn triangle_row_span(
    w0: f32,
    w1: f32,
    w2: f32,
    step0: f32,
    step1: f32,
    step2: f32,
    columns: usize,
) -> Option<(usize, usize)> {
    let mut start = 0usize;
    let mut end = columns;
    for (weight, step) in [(w0, step0), (w1, step1), (w2, step2)] {
        if step == 0.0 {
            if weight < 0.0 {
                return None;
            }
        } else if step > 0.0 {
            if weight < 0.0 {
                let enter = (-weight / step).ceil();
                let Ok(enter) = usize::try_from(enter.max(0.0) as u64) else {
                    return None;
                };
                start = start.max(enter);
            }
        } else {
            if weight < 0.0 {
                return None;
            }
            let leave = (weight / -step).floor() + 1.0;
            let Ok(leave) = usize::try_from(leave.max(0.0) as u64) else {
                return None;
            };
            end = end.min(leave);
        }
    }
    if start >= end {
        None
    } else {
        Some((start, end))
    }
}

/// A premultiplied RGBA8 texture (row-major, top to bottom).
pub struct CpuTexture {
    pub width: usize,
    pub height: usize,
    /// Premultiplied RGBA8.
    pub data: Vec<u8>,
    pub options: TextureOptions,
    /// True only when every texel is premultiplied white/alpha (`R=G=B=A`).
    /// egui's font atlas has this shape, so it can be sampled as a scalar
    /// alpha mask instead of four independent colour channels.
    pub is_alpha_mask: bool,
}

impl CpuTexture {
    fn bytes(&self) -> usize {
        self.width * self.height * 4
    }

    /// Recomputes the alpha-mask property after a whole or partial update.
    fn update_alpha_mask(&mut self) {
        self.is_alpha_mask = self
            .data
            .as_chunks::<4>()
            .0
            .iter()
            .all(|pixel| pixel[0] == pixel[1] && pixel[1] == pixel[2] && pixel[2] == pixel[3]);
    }

    /// Grows the buffer (zero-filled, transparent) to cover `(min_w, min_h)`.
    /// Returns `false` when the growth would exceed the hard caps.
    fn ensure(&mut self, min_w: usize, min_h: usize) -> bool {
        if min_w > MAX_TEXTURE_SIDE || min_h > MAX_TEXTURE_SIDE {
            return false;
        }
        if min_w <= self.width && min_h <= self.height {
            return true;
        }
        let new_w = self.width.max(min_w);
        let new_h = self.height.max(min_h);
        let new_bytes = new_w.checked_mul(new_h).and_then(|p| p.checked_mul(4));
        let Some(new_bytes) = new_bytes else {
            return false;
        };
        if new_bytes > MAX_TEXTURE_BYTES {
            return false;
        }
        let old_w = self.width;
        let mut data = vec![0u8; new_bytes];
        // Copy old rows; the new area stays transparent.
        for row in 0..self.height {
            let src = row * old_w * 4;
            let dst = row * new_w * 4;
            data[dst..dst + old_w * 4].copy_from_slice(&self.data[src..src + old_w * 4]);
        }
        self.data = data;
        self.width = new_w;
        self.height = new_h;
        true
    }

    /// Writes a premultiplied region at `(x, y)`.
    fn blit(&mut self, x: usize, y: usize, src_w: usize, src_h: usize, pixels: &[Color32]) {
        for row in 0..src_h {
            let dst = ((y + row) * self.width + x) * 4;
            for col in 0..src_w {
                let p = pixels[row * src_w + col];
                let o = dst + col * 4;
                self.data[o] = p.r();
                self.data[o + 1] = p.g();
                self.data[o + 2] = p.b();
                self.data[o + 3] = p.a();
            }
        }
    }
}

impl Default for CpuTexture {
    fn default() -> Self {
        Self {
            width: 0,
            height: 0,
            data: Vec::new(),
            options: TextureOptions::LINEAR,
            is_alpha_mask: false,
        }
    }
}

/// Bounded CPU texture store mirroring `epaint::TextureManager` deltas.
#[derive(Default)]
pub struct TextureStore {
    textures: HashMap<TextureId, CpuTexture>,
    /// Total live texture bytes, for the hard cap.
    live_bytes: usize,
}

impl TextureStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get(&self, id: &TextureId) -> Option<&CpuTexture> {
        self.textures.get(id)
    }

    /// Applies one frame's texture deltas; must run before painting.
    ///
    /// Consumes the delta (epaint's `TexturesDelta` asserts, in debug builds,
    /// that every delta was handled before drop).
    pub fn apply(&mut self, mut delta: TexturesDelta) {
        let set = std::mem::take(&mut delta.set);
        let free = std::mem::take(&mut delta.free);
        for (id, deltas) in set {
            for image_delta in deltas {
                self.apply_one(id, &image_delta);
            }
        }
        for id in free {
            if let Some(tex) = self.textures.remove(&id) {
                self.live_bytes = self.live_bytes.saturating_sub(tex.bytes());
            }
        }
    }

    fn apply_one(&mut self, id: TextureId, delta: &ImageDelta) {
        let [w, h] = delta.image.size();
        let pixels = match &delta.image {
            egui::epaint::ImageData::Color(image) => image.pixels.as_slice(),
        };
        match delta.pos {
            None => {
                // Whole-texture replacement.
                let Some(bytes) = w.checked_mul(h).and_then(|p| p.checked_mul(4)) else {
                    return;
                };
                if bytes > MAX_TEXTURE_BYTES || w > MAX_TEXTURE_SIDE || h > MAX_TEXTURE_SIDE {
                    return;
                }
                let mut tex = CpuTexture {
                    width: w,
                    height: h,
                    data: vec![0u8; bytes],
                    options: delta.options,
                    is_alpha_mask: false,
                };
                tex.blit(0, 0, w, h, pixels);
                tex.update_alpha_mask();
                if let Some(old) = self.textures.insert(id, tex) {
                    self.live_bytes = self.live_bytes.saturating_sub(old.bytes());
                }
                self.live_bytes = self.live_bytes.saturating_add(bytes);
            }
            Some([x, y]) => {
                // Partial update (font atlas growth, small patches).
                let grown = {
                    let tex = self.textures.entry(id).or_default();
                    tex.options = delta.options;
                    let before = tex.bytes();
                    if !tex.ensure(x + w, y + h) {
                        return;
                    }
                    tex.blit(x, y, w, h, pixels);
                    tex.update_alpha_mask();
                    tex.bytes().saturating_sub(before)
                };
                // `ensure` grows the buffer, so the accounting has to follow it:
                // otherwise `live_bytes` drifts below the truth and the hard cap
                // stops bounding anything.
                self.live_bytes = self.live_bytes.saturating_add(grown);
            }
        }
    }
}

/// A CPU rasterization target: premultiplied RGBA8, row-major.
pub struct FrameBuffer {
    pub width: usize,
    pub height: usize,
    /// Premultiplied RGBA8. `epaint` ships premultiplied `Color32` and a
    /// premultiplied font atlas, and `blend_pixel` composites with
    /// premultiplied SrcOver, so the buffer has to be premultiplied too.
    /// `App` clears with an opaque color, which keeps every destination pixel
    /// opaque, so here premultiplied and straight bytes coincide.
    pub data: Vec<u8>,
}

impl FrameBuffer {
    /// Allocates a buffer; returns `None` when the size exceeds the hard cap.
    pub fn new(width: usize, height: usize) -> Option<Self> {
        let pixels = width.checked_mul(height)?;
        if pixels > MAX_FRAME_PIXELS {
            return None;
        }
        let bytes = pixels.checked_mul(4)?;
        Some(Self {
            width,
            height,
            data: vec![0u8; bytes],
        })
    }

    /// Fills the whole buffer with a color (background clear).
    #[cfg(test)]
    pub fn clear(&mut self, color: Color32) {
        let c = [color.r(), color.g(), color.b(), color.a()];
        let data = &mut self.data;
        let mut o = 0;
        while o + 4 <= data.len() {
            data[o..o + 4].copy_from_slice(&c);
            o += 4;
        }
    }

    /// Rasterizes all primitives, clipped to each `ClippedPrimitive::clip_rect`.
    #[cfg(test)]
    pub fn draw_primitives(&mut self, primitives: &[ClippedPrimitive], textures: &TextureStore) {
        self.draw_primitives_intersecting(primitives, textures, Rect::EVERYTHING);
    }

    /// Rasterizes only the primitives intersecting `damage`, clipped to the
    /// intersection of their egui clip rect and `damage`.
    pub fn draw_primitives_intersecting(
        &mut self,
        primitives: &[ClippedPrimitive],
        textures: &TextureStore,
        damage: Rect,
    ) {
        for clipped in primitives {
            let Some(bounds) = primitive_rect(clipped) else {
                continue;
            };
            if !bounds.intersects(damage) {
                continue;
            }
            let clip = clipped.clip_rect.intersect(damage);
            if !clip.is_positive() {
                continue;
            }
            match &clipped.primitive {
                Primitive::Mesh(mesh) => self.draw_mesh(mesh, &clip, textures),
                Primitive::Callback(_) => {
                    // ps-gui never emits callbacks; nothing to draw.
                }
            }
        }
    }

    fn draw_mesh(&mut self, mesh: &Mesh, clip: &Rect, textures: &TextureStore) {
        let Some(texture) = textures.get(&mesh.texture_id) else {
            // Texture not uploaded (should not happen within a frame; deltas are
            // applied before painting). Drawing nothing is the safe fallback.
            return;
        };
        let tex_w = texture.width.max(1);
        let tex_h = texture.height.max(1);

        let buf_w = self.width as f32;
        let buf_h = self.height as f32;
        // Clip rect to the framebuffer, in pixel space.
        let clip_l = clip.left().max(0.0).min(buf_w);
        let clip_r = clip.right().max(0.0).min(buf_w);
        let clip_t = clip.top().max(0.0).min(buf_h);
        let clip_b = clip.bottom().max(0.0).min(buf_h);
        if clip_r <= clip_l || clip_b <= clip_t {
            return;
        }

        let mut tri = 0;
        while tri + 2 < mesh.indices.len() {
            if tri + 6 <= mesh.indices.len() {
                let (Some(v0), Some(v1), Some(v2), Some(v3), Some(v4), Some(v5)) = (
                    mesh.vertices.get(mesh.indices[tri] as usize),
                    mesh.vertices.get(mesh.indices[tri + 1] as usize),
                    mesh.vertices.get(mesh.indices[tri + 2] as usize),
                    mesh.vertices.get(mesh.indices[tri + 3] as usize),
                    mesh.vertices.get(mesh.indices[tri + 4] as usize),
                    mesh.vertices.get(mesh.indices[tri + 5] as usize),
                ) else {
                    tri += 3;
                    continue;
                };
                if solid_quad(v0, v1, v2, v3, v4, v5) {
                    self.draw_solid_quad(
                        v0, v1, v2, clip_l, clip_r, clip_t, clip_b, texture, tex_w, tex_h,
                    );
                    tri += 6;
                    continue;
                }
            }
            let (i0, i1, i2) = (
                mesh.indices[tri] as usize,
                mesh.indices[tri + 1] as usize,
                mesh.indices[tri + 2] as usize,
            );
            tri += 3;
            let (Some(v0), Some(v1), Some(v2)) = (
                mesh.vertices.get(i0),
                mesh.vertices.get(i1),
                mesh.vertices.get(i2),
            ) else {
                continue;
            };
            self.draw_triangle(
                v0, v1, v2, clip_l, clip_r, clip_t, clip_b, texture, tex_w, tex_h,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_solid_quad(
        &mut self,
        v0: &Vertex,
        v1: &Vertex,
        v2: &Vertex,
        clip_l: f32,
        clip_r: f32,
        clip_t: f32,
        clip_b: f32,
        texture: &CpuTexture,
        tex_w: usize,
        tex_h: usize,
    ) {
        let min_x_f = v0.pos.x.min(v1.pos.x).min(v2.pos.x);
        let max_x_f = v0.pos.x.max(v1.pos.x).max(v2.pos.x);
        let min_y_f = v0.pos.y.min(v1.pos.y).min(v2.pos.y);
        let max_y_f = v0.pos.y.max(v1.pos.y).max(v2.pos.y);
        let min_x = min_x_f.max(clip_l).floor().max(0.0) as usize;
        let max_x = max_x_f.min(clip_r).ceil().min(self.width as f32) as usize;
        let min_y = min_y_f.max(clip_t).floor().max(0.0) as usize;
        let max_y = max_y_f.min(clip_b).ceil().min(self.height as f32) as usize;
        if max_x <= min_x || max_y <= min_y {
            return;
        }

        let (src_r, src_g, src_b, src_a) = if texture.options.magnification == TextureFilter::Linear
        {
            sample_bilinear(texture, v0.uv.x, v0.uv.y, tex_w, tex_h)
        } else {
            sample_nearest(texture, v0.uv.x, v0.uv.y, tex_w, tex_h)
        };
        let color = v0.color;
        let sr = src_r * color.r() as f32 / 255.0;
        let sg = src_g * color.g() as f32 / 255.0;
        let sb = src_b * color.b() as f32 / 255.0;
        let sa = src_a * color.a() as f32 / 255.0;
        let round = |value: f32| value.round().clamp(0.0, 255.0) as u8;
        let solid = [round(sr), round(sg), round(sb), round(sa)];
        for y in min_y..max_y {
            let row = (y * self.width + min_x) * 4;
            let end = (y * self.width + max_x) * 4;
            if sa == 255.0 {
                for pixel in self.data[row..end].as_chunks_mut::<4>().0 {
                    pixel.copy_from_slice(&solid);
                }
            } else {
                blend_pixel_span(self.data[row..end].as_chunks_mut::<4>().0, solid);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_triangle(
        &mut self,
        v0: &Vertex,
        v1: &Vertex,
        v2: &Vertex,
        clip_l: f32,
        clip_r: f32,
        clip_t: f32,
        clip_b: f32,
        texture: &CpuTexture,
        tex_w: usize,
        tex_h: usize,
    ) {
        // Normalize winding to CCW (y-down): swap so signed area > 0.
        //
        // `area2` has to be *negated together with the swap*, because the very
        // same value later becomes the barycentric divisor. Keeping the old
        // negative sign while the vertices were already swapped made every
        // clockwise triangle interpolate with negative weights that sum to -1:
        // a solid egui selection blue (0, 92, 128) over a (27, 27, 27) clear
        // became 0 + 27*2 / -92 + 27*2 -> 0 / -128 + 27*2 -> 0, i.e. exactly
        // the dark red (54, 0, 0) that the whole UI was showing.
        let (v0, mut v1, mut v2) = (*v0, *v1, *v2);
        let mut area2 = cross(v0.pos, v1.pos, v2.pos);
        if area2 == 0.0 {
            return; // degenerate
        }
        if area2 < 0.0 {
            std::mem::swap(&mut v1, &mut v2);
            area2 = -area2;
        }

        let same_uv = v0.uv == v1.uv && v0.uv == v2.uv;
        let same_color = v0.color == v1.color && v0.color == v2.color;
        if same_uv && same_color {
            self.draw_constant_triangle(
                &v0, &v1, &v2, area2, clip_l, clip_r, clip_t, clip_b, texture, tex_w, tex_h,
            );
            return;
        }

        // Pixel bbox, clamped to clip rect and framebuffer.
        let min_x = v0.pos.x.min(v1.pos.x).min(v2.pos.x).max(clip_l);
        let max_x = v0.pos.x.max(v1.pos.x).max(v2.pos.x).min(clip_r);
        let min_y = v0.pos.y.min(v1.pos.y).min(v2.pos.y).max(clip_t);
        let max_y = v0.pos.y.max(v1.pos.y).max(v2.pos.y).min(clip_b);
        if max_x <= min_x || max_y <= min_y {
            return;
        }
        let x0 = min_x.floor().max(0.0) as usize;
        let x1 = max_x.ceil().min(self.width as f32) as usize;
        let y0 = min_y.floor().max(0.0) as usize;
        let y1 = max_y.ceil().min(self.height as f32) as usize;

        let inv_area = 1.0 / area2;
        // Texture lookup mode.
        let bilinear = texture.options.magnification == TextureFilter::Linear;

        // Edge functions are affine, so evaluate each row once and advance the
        // normalized barycentrics with an added step per pixel. This is the
        // same scanline ownership model used by the mature software backends;
        // it removes the old per-pixel three-edge rejection scan, which
        // dominates textured text/fill meshes.
        let step_w0_x = (v1.pos.y - v2.pos.y) * inv_area;
        let step_w1_x = (v2.pos.y - v0.pos.y) * inv_area;
        let step_w2_x = (v0.pos.y - v1.pos.y) * inv_area;
        let step_u_x = step_w0_x * v0.uv.x + step_w1_x * v1.uv.x + step_w2_x * v2.uv.x;
        let step_v_x = step_w0_x * v0.uv.y + step_w1_x * v1.uv.y + step_w2_x * v2.uv.y;
        let step_cr_x = step_w0_x * v0.color.r() as f32
            + step_w1_x * v1.color.r() as f32
            + step_w2_x * v2.color.r() as f32;
        let step_cg_x = step_w0_x * v0.color.g() as f32
            + step_w1_x * v1.color.g() as f32
            + step_w2_x * v2.color.g() as f32;
        let step_cb_x = step_w0_x * v0.color.b() as f32
            + step_w1_x * v1.color.b() as f32
            + step_w2_x * v2.color.b() as f32;
        let step_ca_x = step_w0_x * v0.color.a() as f32
            + step_w1_x * v1.color.a() as f32
            + step_w2_x * v2.color.a() as f32;

        for y in y0..y1 {
            let py = y as f32 + 0.5;
            let base_x = x0 as f32 + 0.5;
            let p = Pos2::new(base_x, py);
            let w0 = cross(v1.pos, v2.pos, p);
            let w1 = cross(v2.pos, v0.pos, p);
            let w2 = cross(v0.pos, v1.pos, p);
            let Some((start, end)) = triangle_row_span(
                w0,
                w1,
                w2,
                step_w0_x / inv_area,
                step_w1_x / inv_area,
                step_w2_x / inv_area,
                x1 - x0,
            ) else {
                continue;
            };
            let left = x0 + start;
            let right = x0 + end;
            let first_x = left as f32 + 0.5;
            let w0 = w0 * inv_area + step_w0_x * (first_x - base_x);
            let w1 = w1 * inv_area + step_w1_x * (first_x - base_x);
            let w2 = w2 * inv_area + step_w2_x * (first_x - base_x);
            let mut u = w0 * v0.uv.x + w1 * v1.uv.x + w2 * v2.uv.x;
            let mut v = w0 * v0.uv.y + w1 * v1.uv.y + w2 * v2.uv.y;
            let mut cr =
                w0 * v0.color.r() as f32 + w1 * v1.color.r() as f32 + w2 * v2.color.r() as f32;
            let mut cg =
                w0 * v0.color.g() as f32 + w1 * v1.color.g() as f32 + w2 * v2.color.g() as f32;
            let mut cb =
                w0 * v0.color.b() as f32 + w1 * v1.color.b() as f32 + w2 * v2.color.b() as f32;
            let mut ca =
                w0 * v0.color.a() as f32 + w1 * v1.color.a() as f32 + w2 * v2.color.a() as f32;

            for x in left..right {
                // Sample the texture (premultiplied RGBA, like egui's atlas).
                let (tr, tg, tb, ta) = if texture.is_alpha_mask {
                    let alpha = sample_bilinear_alpha(texture, u, v, tex_w, tex_h);
                    (alpha, alpha, alpha, alpha)
                } else if bilinear {
                    sample_bilinear(texture, u, v, tex_w, tex_h)
                } else {
                    sample_nearest(texture, u, v, tex_w, tex_h)
                };

                // Shader: texture * vertex color (component-wise, straight).
                let sr = (tr * cr) / 255.0;
                let sg = (tg * cg) / 255.0;
                let sb = (tb * cb) / 255.0;
                let sa = (ta * ca) / 255.0;

                let src = [
                    sr.round().clamp(0.0, 255.0) as u8,
                    sg.round().clamp(0.0, 255.0) as u8,
                    sb.round().clamp(0.0, 255.0) as u8,
                    sa.round().clamp(0.0, 255.0) as u8,
                ];
                self.blend_pixel_u8(x, y, src);
                u += step_u_x;
                v += step_v_x;
                cr += step_cr_x;
                cg += step_cg_x;
                cb += step_cb_x;
                ca += step_ca_x;
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_constant_triangle(
        &mut self,
        v0: &Vertex,
        v1: &Vertex,
        v2: &Vertex,
        area2: f32,
        clip_l: f32,
        clip_r: f32,
        clip_t: f32,
        clip_b: f32,
        texture: &CpuTexture,
        tex_w: usize,
        tex_h: usize,
    ) {
        let min_x_f = v0.pos.x.min(v1.pos.x).min(v2.pos.x).max(clip_l);
        let max_x_f = v0.pos.x.max(v1.pos.x).max(v2.pos.x).min(clip_r);
        let min_y_f = v0.pos.y.min(v1.pos.y).min(v2.pos.y).max(clip_t);
        let max_y_f = v0.pos.y.max(v1.pos.y).max(v2.pos.y).min(clip_b);
        let x0 = min_x_f.floor().max(0.0) as usize;
        let x1 = max_x_f.ceil().min(self.width as f32) as usize;
        let y0 = min_y_f.floor().max(0.0) as usize;
        let y1 = max_y_f.ceil().min(self.height as f32) as usize;
        if x0 >= x1 || y0 >= y1 {
            return;
        }

        let (src_r, src_g, src_b, src_a) = if texture.options.magnification == TextureFilter::Linear
        {
            sample_bilinear(texture, v0.uv.x, v0.uv.y, tex_w, tex_h)
        } else {
            sample_nearest(texture, v0.uv.x, v0.uv.y, tex_w, tex_h)
        };
        let color = v0.color;
        let sr = src_r * color.r() as f32 / 255.0;
        let sg = src_g * color.g() as f32 / 255.0;
        let sb = src_b * color.b() as f32 / 255.0;
        let sa = src_a * color.a() as f32 / 255.0;
        let opaque = sa == 255.0;
        let solid = [
            sr.round().clamp(0.0, 255.0) as u8,
            sg.round().clamp(0.0, 255.0) as u8,
            sb.round().clamp(0.0, 255.0) as u8,
            sa.round().clamp(0.0, 255.0) as u8,
        ];

        let step0 = v1.pos.y - v2.pos.y;
        let step1 = v2.pos.y - v0.pos.y;
        let step2 = v0.pos.y - v1.pos.y;
        for y in y0..y1 {
            let py = y as f32 + 0.5;
            let base_x = x0 as f32 + 0.5;
            let w0 = cross(v1.pos, v2.pos, Pos2::new(base_x, py));
            let w1 = cross(v2.pos, v0.pos, Pos2::new(base_x, py));
            let w2 = cross(v0.pos, v1.pos, Pos2::new(base_x, py));
            let Some((start, end)) = triangle_row_span(w0, w1, w2, step0, step1, step2, x1 - x0)
            else {
                continue;
            };
            let left = x0 + start;
            let right = x0 + end;
            let row_start = (y * self.width + left) * 4;
            let row_end = (y * self.width + right) * 4;
            if opaque {
                for pixel in self.data[row_start..row_end].as_chunks_mut::<4>().0 {
                    pixel.copy_from_slice(&solid);
                }
            } else {
                blend_pixel_span(self.data[row_start..row_end].as_chunks_mut::<4>().0, solid);
            }
        }
        debug_assert!(area2 > 0.0);
    }

    #[inline]
    fn blend_pixel_u8(&mut self, x: usize, y: usize, src: [u8; 4]) {
        let o = (y * self.width + x) * 4;
        let inverse_alpha = 255 - usize::from(src[3]);
        self.data[o] = src[0].saturating_add(
            u8::try_from((self.data[o] as usize * inverse_alpha + 127) / 255).unwrap_or(u8::MAX),
        );
        self.data[o + 1] = src[1].saturating_add(
            u8::try_from((self.data[o + 1] as usize * inverse_alpha + 127) / 255)
                .unwrap_or(u8::MAX),
        );
        self.data[o + 2] = src[2].saturating_add(
            u8::try_from((self.data[o + 2] as usize * inverse_alpha + 127) / 255)
                .unwrap_or(u8::MAX),
        );
        self.data[o + 3] = src[3].saturating_add(
            u8::try_from((self.data[o + 3] as usize * inverse_alpha + 127) / 255)
                .unwrap_or(u8::MAX),
        );
    }

    /// Converts to the `u32` layout softbuffer's Win32 backend expects:
    /// `0x00RRGGBB`, highest byte unused.
    ///
    /// Verified against the backend source rather than trusted from memory: it
    /// builds the DIB with `BI_BITFIELDS` and fills `bmiColors` through
    /// `RGBQUAD { rgbRed: 0xff, .. }`-style literals, and because `RGBQUAD`
    /// declares its fields in `blue, green, red, reserved` order the three
    /// masks come out as `0x00FF0000 / 0x0000FF00 / 0x000000FF` - i.e. red in
    /// bits 16..=23, exactly the layout written here.
    pub fn write_xrgb(&self, dst: &mut [u32]) {
        for (i, out) in dst.iter_mut().take(self.data.len() / 4).enumerate() {
            let o = i * 4;
            *out = xrgb_pixel(self.data[o], self.data[o + 1], self.data[o + 2]);
        }
    }

    /// Clears one physical-pixel rectangle without disturbing the rest of a
    /// cached frame.
    pub fn clear_rect(&mut self, damage: Rect, color: Color32) {
        let Some((x0, y0, x1, y1)) = pixel_bounds(damage, self.width, self.height) else {
            return;
        };
        let color = [color.r(), color.g(), color.b(), color.a()];
        for y in y0..y1 {
            let Some(start) = y
                .checked_mul(self.width)
                .and_then(|offset| offset.checked_add(x0))
                .and_then(|offset| offset.checked_mul(4))
            else {
                continue;
            };
            let Some(end) = start.checked_add(x1.saturating_sub(x0).saturating_mul(4)) else {
                continue;
            };
            let Some(row) = self.data.get_mut(start..end) else {
                continue;
            };
            for pixel in row.as_chunks_mut::<4>().0 {
                pixel.copy_from_slice(&color);
            }
        }
    }

    /// Copies one closed-open pixel rectangle into a top-down XRGB surface.
    /// Returns `false` when the request would overflow either surface.
    pub fn write_xrgb_rect(
        &self,
        dst: &mut [u32],
        dst_width: usize,
        (x0, y0, x1, y1): (usize, usize, usize, usize),
    ) -> bool {
        if x1 < x0 || y1 < y0 || x1 > self.width || y1 > self.height || x1 > dst_width {
            return false;
        }
        let columns = x1 - x0;
        for y in y0..y1 {
            let (Some(src_start), Some(src_end), Some(dst_start), Some(dst_end)) = (
                y.checked_mul(self.width)
                    .and_then(|row| row.checked_add(x0))
                    .and_then(|offset| offset.checked_mul(4)),
                y.checked_mul(self.width)
                    .and_then(|row| row.checked_add(x1))
                    .and_then(|offset| offset.checked_mul(4)),
                y.checked_mul(dst_width).and_then(|row| row.checked_add(x0)),
                y.checked_mul(dst_width)
                    .and_then(|row| row.checked_add(x0))
                    .and_then(|offset| offset.checked_add(columns)),
            ) else {
                return false;
            };
            let (Some(source), Some(target)) = (
                self.data.get(src_start..src_end),
                dst.get_mut(dst_start..dst_end),
            ) else {
                return false;
            };
            for (pixel, input) in target.iter_mut().zip(source.as_chunks::<4>().0) {
                *pixel = xrgb_pixel(input[0], input[1], input[2]);
            }
        }
        true
    }
}

/// Physical pixel bounds of an egui rect, clamped to `width` x `height`.
#[must_use]
pub fn pixel_bounds(
    rect: Rect,
    width: usize,
    height: usize,
) -> Option<(usize, usize, usize, usize)> {
    let coordinate = |value: f32| {
        value
            .is_finite()
            .then(|| value.floor().max(0.0) as i64)
            .and_then(|value| usize::try_from(value).ok())
    };
    let x0 = coordinate(rect.left())?.min(width);
    let y0 = coordinate(rect.top())?.min(height);
    let x1 = coordinate(rect.right().ceil())?.min(width);
    let y1 = coordinate(rect.bottom().ceil())?.min(height);
    (x1 >= x0 && y1 >= y0).then_some((x0, y0, x1, y1))
}

/// Packs RGBA8 bytes into the `0x00RRGGBB` layout a Win32 32 bpp DIB uses (and
/// therefore the layout both presenters hand to GDI). Alpha is dropped: the app
/// clears with an opaque colour and every presented pixel stays opaque.
#[must_use]
pub fn xrgb_pixel(r: u8, g: u8, b: u8) -> u32 {
    (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b)
}

/// The on-screen bounds of one primitive, after its egui clip is applied.
#[must_use]
pub fn primitive_rect(primitive: &ClippedPrimitive) -> Option<Rect> {
    match &primitive.primitive {
        Primitive::Mesh(mesh) => {
            let mut min_x = f32::INFINITY;
            let mut min_y = f32::INFINITY;
            let mut max_x = f32::NEG_INFINITY;
            let mut max_y = f32::NEG_INFINITY;
            for vertex in &mesh.vertices {
                if !vertex.pos.x.is_finite() || !vertex.pos.y.is_finite() {
                    return None;
                }
                min_x = min_x.min(vertex.pos.x);
                min_y = min_y.min(vertex.pos.y);
                max_x = max_x.max(vertex.pos.x);
                max_y = max_y.max(vertex.pos.y);
            }
            let bounds = Rect::from_min_max(pos2(min_x, min_y), pos2(max_x, max_y));
            let visible = bounds.intersect(primitive.clip_rect);
            visible.is_positive().then_some(visible)
        }
        Primitive::Callback(_) => Some(primitive.clip_rect),
    }
}

/// Builds a bounded damage plan by comparing stable primitive signatures.
#[must_use]
pub fn damage_plan(
    previous: Option<&DamageSnapshot>,
    primitives: &[ClippedPrimitive],
) -> DamagePlan {
    if primitives.len() > MAX_DAMAGE_SIGNATURES {
        return full_damage();
    }
    let signatures = primitives
        .iter()
        .map(primitive_signature)
        .collect::<Vec<_>>();
    let Some(rects) = primitives
        .iter()
        .map(primitive_rect)
        .collect::<Option<Vec<_>>>()
    else {
        return full_damage();
    };
    let Some(previous) = previous else {
        return full_damage();
    };
    if signatures == previous.signatures && rects == previous.rects {
        return DamagePlan {
            unchanged: true,
            snapshot: DamageSnapshot { signatures, rects },
            rects: Vec::new(),
        };
    }
    if signatures.len() != previous.signatures.len() || rects.len() != previous.rects.len() {
        return full_damage();
    }

    let mut changed = Vec::new();
    for index in 0..signatures.len() {
        if signatures[index] == previous.signatures[index] && rects[index] == previous.rects[index]
        {
            continue;
        }
        if changed.len() >= MAX_DAMAGE_RECTS {
            return full_damage();
        }
        changed.push(previous.rects[index].union(rects[index]));
    }
    DamagePlan {
        unchanged: false,
        snapshot: DamageSnapshot { signatures, rects },
        rects: merge_damage_rects(changed),
    }
}

#[must_use]
fn full_damage() -> DamagePlan {
    DamagePlan {
        unchanged: false,
        snapshot: DamageSnapshot {
            signatures: Vec::new(),
            rects: Vec::new(),
        },
        rects: vec![Rect::EVERYTHING],
    }
}

fn merge_damage_rects(rects: Vec<Rect>) -> Vec<Rect> {
    let mut merged: Vec<Rect> = Vec::with_capacity(rects.len().min(MAX_DAMAGE_RECTS));
    for mut rect in rects {
        for existing in &mut merged {
            if existing.intersects(rect) {
                *existing = existing.union(rect);
                rect = Rect::NOTHING;
                break;
            }
        }
        if rect != Rect::NOTHING {
            if merged.len() >= MAX_DAMAGE_RECTS {
                return vec![Rect::EVERYTHING];
            }
            merged.push(rect);
        }
    }
    merged
}

fn primitive_signature(primitive: &ClippedPrimitive) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    hash_rect(&primitive.clip_rect, &mut hasher);
    match &primitive.primitive {
        Primitive::Mesh(mesh) => {
            mesh.texture_id.hash(&mut hasher);
            mesh.indices.hash(&mut hasher);
            for vertex in &mesh.vertices {
                vertex.pos.x.to_bits().hash(&mut hasher);
                vertex.pos.y.to_bits().hash(&mut hasher);
                vertex.uv.x.to_bits().hash(&mut hasher);
                vertex.uv.y.to_bits().hash(&mut hasher);
                vertex.color.hash(&mut hasher);
            }
        }
        Primitive::Callback(callback) => hash_rect(&callback.rect, &mut hasher),
    }
    hasher.finish()
}

fn hash_rect(rect: &Rect, hasher: &mut std::collections::hash_map::DefaultHasher) {
    rect.min.x.to_bits().hash(hasher);
    rect.min.y.to_bits().hash(hasher);
    rect.max.x.to_bits().hash(hasher);
    rect.max.y.to_bits().hash(hasher);
}

/// Writes `src` into an `dst_width` x `dst_height` XRGB destination and fills
/// every pixel `src` does not cover with `pad`.
///
/// Presentation uses this when the OS client area grew past the region the
/// last paint rasterized: the uncovered rows are filled with the panel colour
/// the app itself clears with, instead of keeping the black of a freshly
/// allocated DIB. Never allocates; anything outside `dst` is simply not
/// written, and a row `src` cannot supply degrades to the pad colour.
pub fn write_xrgb_padded(
    src: &FrameBuffer,
    dst: &mut [u32],
    dst_width: usize,
    dst_height: usize,
    pad: u32,
) {
    if dst_width == 0 {
        return;
    }
    for y in 0..dst_height {
        let Some(start) = y.checked_mul(dst_width) else {
            break;
        };
        let Some(end) = start.checked_add(dst_width) else {
            break;
        };
        let Some(row) = dst.get_mut(start..end) else {
            break;
        };
        let copy_cols = if y < src.height {
            src.width.min(dst_width)
        } else {
            0
        };
        let (head, tail) = row.split_at_mut(copy_cols);
        let src_row = (y * src.width) * 4;
        let src_end = (y * src.width + copy_cols) * 4;
        match src.data.get(src_row..src_end) {
            Some(bytes) => {
                for (out, px) in head.iter_mut().zip(bytes.as_chunks::<4>().0) {
                    *out = xrgb_pixel(px[0], px[1], px[2]);
                }
            }
            None => {
                row.fill(pad);
                continue;
            }
        }
        tail.fill(pad);
    }
}

#[inline]
fn cross(a: Pos2, b: Pos2, c: Pos2) -> f32 {
    (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)
}

fn sample_nearest(
    texture: &CpuTexture,
    u: f32,
    v: f32,
    tex_w: usize,
    tex_h: usize,
) -> (f32, f32, f32, f32) {
    // Texel centers at (i + 0.5); clamp to edge.
    let tx = ((u * tex_w as f32 - 0.5).round() as i64).clamp(0, tex_w as i64 - 1) as usize;
    let ty = ((v * tex_h as f32 - 0.5).round() as i64).clamp(0, tex_h as i64 - 1) as usize;
    let o = (ty * tex_w + tx) * 4;
    (
        texture.data[o] as f32,
        texture.data[o + 1] as f32,
        texture.data[o + 2] as f32,
        texture.data[o + 3] as f32,
    )
}

fn sample_bilinear(
    texture: &CpuTexture,
    u: f32,
    v: f32,
    tex_w: usize,
    tex_h: usize,
) -> (f32, f32, f32, f32) {
    // Continuous texel coordinate; center of texel i is at i + 0.5, sampled
    // with GL `CLAMP_TO_EDGE` semantics (what egui's GL backend uses): the
    // weights are clamped into 0..=1 so every sample stays a convex
    // combination of real texels.
    //
    // The clamp is load-bearing, not cosmetic. Solid fills carry uv (0, 0),
    // because the default white texture is the atlas origin texel, and before
    // the clamp the corner weights went negative and extrapolated up to 4x the
    // 0..=255 range (measured 573.75 at uv (0, 0)). Those over-range values
    // then multiplied the vertex color and were clamped channel by channel, so
    // *every* solid fill in the UI came out with a shifted hue - egui's
    // selection blue (0, 92, 128) rendered as dark red.
    let fx = (u * tex_w as f32 - 0.5).max(0.0);
    let fy = (v * tex_h as f32 - 0.5).max(0.0);
    let x0 = (fx.floor() as usize).min(tex_w - 1);
    let y0 = (fy.floor() as usize).min(tex_h - 1);
    let x1 = (x0 + 1).min(tex_w - 1);
    let y1 = (y0 + 1).min(tex_h - 1);
    let wx = (fx - x0 as f32).clamp(0.0, 1.0);
    let wy = (fy - y0 as f32).clamp(0.0, 1.0);
    let o00 = (y0 * tex_w + x0) * 4;
    let o10 = (y0 * tex_w + x1) * 4;
    let o01 = (y1 * tex_w + x0) * 4;
    let o11 = (y1 * tex_w + x1) * 4;
    let mut out = [0.0f32; 4];
    for (c, out) in out.iter_mut().enumerate() {
        let t00 = texture.data[o00 + c] as f32;
        let t10 = texture.data[o10 + c] as f32;
        let t01 = texture.data[o01 + c] as f32;
        let t11 = texture.data[o11 + c] as f32;
        let top = t00 * (1.0 - wx) + t10 * wx;
        let bot = t01 * (1.0 - wx) + t11 * wx;
        *out = top * (1.0 - wy) + bot * wy;
    }
    (out[0], out[1], out[2], out[3])
}

/// Bilinear alpha sample for premultiplied white/alpha textures.
///
/// Sampling the scalar alpha and returning `alpha` for all four channels is
/// mathematically identical to sampling the full RGBA texture when the stored
/// texture satisfies `R=G=B=A`. The font atlas can therefore skip 12 of the 16
/// channel interpolations without changing the output.
fn sample_bilinear_alpha(texture: &CpuTexture, u: f32, v: f32, tex_w: usize, tex_h: usize) -> f32 {
    let fx = (u * tex_w as f32 - 0.5).max(0.0);
    let fy = (v * tex_h as f32 - 0.5).max(0.0);
    let x0 = (fx.floor() as usize).min(tex_w - 1);
    let y0 = (fy.floor() as usize).min(tex_h - 1);
    let x1 = (x0 + 1).min(tex_w - 1);
    let y1 = (y0 + 1).min(tex_h - 1);
    let wx = (fx - x0 as f32).clamp(0.0, 1.0);
    let wy = (fy - y0 as f32).clamp(0.0, 1.0);
    let a00 = texture.data[(y0 * tex_w + x0) * 4 + 3] as f32;
    let a10 = texture.data[(y0 * tex_w + x1) * 4 + 3] as f32;
    let a01 = texture.data[(y1 * tex_w + x0) * 4 + 3] as f32;
    let a11 = texture.data[(y1 * tex_w + x1) * 4 + 3] as f32;
    let top = a00 * (1.0 - wx) + a10 * wx;
    let bottom = a01 * (1.0 - wx) + a11 * wx;
    top * (1.0 - wy) + bottom * wy
}

// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use egui::epaint::{ColorImage, ImageData};
    use egui::pos2;

    fn color(r: u8, g: u8, b: u8, a: u8) -> Color32 {
        Color32::from_rgba_unmultiplied(r, g, b, a)
    }

    fn vertex(x: f32, y: f32, u: f32, v: f32, c: Color32) -> Vertex {
        Vertex {
            pos: pos2(x, y),
            uv: pos2(u, v),
            color: c,
        }
    }

    fn pixel(buf: &FrameBuffer, x: usize, y: usize) -> [u8; 4] {
        let o = (y * buf.width + x) * 4;
        [
            buf.data[o],
            buf.data[o + 1],
            buf.data[o + 2],
            buf.data[o + 3],
        ]
    }

    fn deterministic_pixels(count: usize) -> Vec<[u8; 4]> {
        let mut state = 0x1234_5678_9abc_def0_u64;
        let mut next = move || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 32) as u8
        };
        (0..count)
            .map(|_| [next(), next(), next(), next()])
            .collect()
    }

    #[test]
    fn scalar_blend_matches_premultiplied_srcover() {
        let src: [u8; 4] = [80, 120, 200, 96];
        let expected: Vec<[u8; 4]> = deterministic_pixels(12)
            .into_iter()
            .map(|dst| {
                let mut result = [0; 4];
                let inverse_alpha = 255 - usize::from(src[3]);
                for (index, output) in result.iter_mut().enumerate() {
                    *output = src[index].saturating_add(
                        u8::try_from((usize::from(dst[index]) * inverse_alpha + 127) / 255)
                            .unwrap_or(u8::MAX),
                    );
                }
                result
            })
            .collect();

        let mut actual = deterministic_pixels(12);
        blend_pixel_span_scalar(&mut actual, src);
        assert_eq!(actual, expected);
    }

    #[test]
    fn simd_blend_matches_scalar_for_span_and_tail() {
        #[cfg(target_arch = "x86_64")]
        if std::arch::is_x86_feature_detected!("avx2") {
            let src: [u8; 4] = [255, 16, 128, 1];
            for count in [0, 1, 3, 4, 5, 8, 12, 64, 65] {
                let mut expected = deterministic_pixels(count);
                blend_pixel_span_scalar(&mut expected, src);
                let mut actual = deterministic_pixels(count);
                // SAFETY: AVX2 was detected on the current CPU above.
                unsafe { blend_pixel_span_avx2(&mut actual, src) };
                assert_eq!(actual, expected, "AVX2 pixel count {count}");
            }
        }

        #[cfg(target_arch = "x86_64")]
        if std::arch::is_x86_feature_detected!("sse4.1") {
            let src = [255, 16, 128, 1];
            for count in [0, 1, 2, 3, 8, 9, 64, 65] {
                let mut expected = deterministic_pixels(count);
                blend_pixel_span_scalar(&mut expected, src);
                let mut actual = deterministic_pixels(count);
                // SAFETY: SSE4.1 was detected on the current CPU above.
                unsafe { blend_pixel_span_sse41(&mut actual, src) };
                assert_eq!(actual, expected, "pixel count {count}");
            }
        }
    }

    #[test]
    fn clear_fills_every_pixel_with_the_color() {
        let mut buf = FrameBuffer::new(4, 3).unwrap();
        buf.clear(Color32::from_rgba_premultiplied(12, 34, 56, 78));
        for y in 0..3 {
            for x in 0..4 {
                assert_eq!(pixel(&buf, x, y), [12, 34, 56, 78]);
            }
        }
    }

    #[test]
    fn solid_triangle_fills_its_bbox_pixels() {
        // Right triangle (CCW in y-down), fully opaque red: vertices
        // (1,1), (5,1), (1,5). Interior is x >= 1, y >= 1, x + y <= 6; the
        // top-left edge rule includes the x+y == 6 boundary pixels.
        let mut buf = FrameBuffer::new(10, 10).unwrap();
        buf.clear(color(0, 0, 0, 255));
        let mesh = Mesh {
            texture_id: TextureId::Managed(0),
            vertices: vec![
                vertex(1.0, 1.0, 0.0, 0.0, color(255, 0, 0, 255)),
                vertex(5.0, 1.0, 0.0, 0.0, color(255, 0, 0, 255)),
                vertex(1.0, 5.0, 0.0, 0.0, color(255, 0, 0, 255)),
            ],
            indices: vec![0, 1, 2],
        };
        // Provide the texture store with a 1x1 white texture so sampling is
        // identity: white * vertex color == vertex color.
        let store = white_texture_store();
        buf.draw_primitives(
            &[clipped(
                &mesh,
                Rect::from_min_max(pos2(0.0, 0.0), pos2(10.0, 10.0)),
            )],
            &store,
        );

        // Filled (interior + top-left boundary): (1,1), (2,2), (4,1), (1,4).
        for (x, y) in [(1, 1), (2, 2), (4, 1), (1, 4)] {
            assert_eq!(
                pixel(&buf, x, y),
                [255, 0, 0, 255],
                "pixel ({x},{y}) should be red"
            );
        }
        // Background (strictly outside the triangle).
        for (x, y) in [(4, 2), (3, 3), (2, 4), (5, 5), (0, 0)] {
            assert_eq!(
                pixel(&buf, x, y),
                [0, 0, 0, 255],
                "pixel ({x},{y}) should stay background"
            );
        }
    }

    #[test]
    fn constant_triangle_matches_pixel_center_triangle_fill() {
        let store = white_texture_store();
        let clip = Rect::from_min_max(pos2(0.0, 0.0), pos2(16.0, 16.0));
        let triangles = [
            [pos2(2.0, 2.0), pos2(11.0, 2.0), pos2(2.0, 10.0)],
            [pos2(2.0, 10.0), pos2(11.0, 10.0), pos2(6.0, 2.0)],
            [pos2(2.0, 2.0), pos2(12.0, 7.0), pos2(2.0, 12.0)],
            [pos2(3.0, 1.5), pos2(9.0, 6.5), pos2(1.5, 11.0)],
        ];
        for points in triangles {
            let red = color(200, 50, 30, 255);
            let mut fast = FrameBuffer::new(16, 16).unwrap();
            fast.clear(color(0, 0, 0, 255));
            fast.draw_primitives(
                &[clipped(
                    &Mesh {
                        texture_id: TextureId::Managed(0),
                        vertices: vec![
                            vertex(points[0].x, points[0].y, 0.0, 0.0, red),
                            vertex(points[1].x, points[1].y, 0.0, 0.0, red),
                            vertex(points[2].x, points[2].y, 0.0, 0.0, red),
                        ],
                        indices: vec![0, 1, 2],
                    },
                    clip,
                )],
                &store,
            );
            let mut reference = FrameBuffer::new(16, 16).unwrap();
            reference.clear(color(0, 0, 0, 255));
            reference.draw_primitives(
                &[clipped(
                    &Mesh {
                        texture_id: TextureId::Managed(0),
                        vertices: vec![
                            vertex(points[0].x, points[0].y, 0.0, 0.0, red),
                            vertex(points[1].x, points[1].y, 0.001, 0.0, red),
                            vertex(points[2].x, points[2].y, 0.0, 0.001, red),
                        ],
                        indices: vec![0, 1, 2],
                    },
                    clip,
                )],
                &store,
            );
            assert_eq!(fast.data, reference.data);
        }
    }

    #[test]
    fn triangle_row_span_intersects_the_half_planes() {
        assert_eq!(
            triangle_row_span(-1.0, 20.0, 20.0, 0.5, 0.0, 0.0, 10),
            Some((2, 10))
        );
        assert_eq!(
            triangle_row_span(5.0, 20.0, 20.0, -2.0, 0.0, 0.0, 10),
            Some((0, 3))
        );
        assert_eq!(triangle_row_span(-1.0, 20.0, 20.0, 0.0, 0.0, 0.0, 10), None);
        assert_eq!(
            triangle_row_span(0.0, 20.0, 20.0, 0.0, 0.0, 0.0, 10),
            Some((0, 10))
        );
    }

    #[test]
    fn clip_rect_cuts_the_triangle() {
        let mut buf = FrameBuffer::new(10, 10).unwrap();
        buf.clear(color(0, 0, 0, 255));
        let mesh = Mesh {
            texture_id: TextureId::Managed(0),
            vertices: vec![
                vertex(0.0, 0.0, 0.0, 0.0, color(255, 0, 0, 255)),
                vertex(10.0, 0.0, 0.0, 0.0, color(255, 0, 0, 255)),
                vertex(0.0, 10.0, 0.0, 0.0, color(255, 0, 0, 255)),
            ],
            indices: vec![0, 1, 2],
        };
        let store = white_texture_store();
        // Only the top-left 3x3 quadrant is visible.
        let clip = Rect::from_min_max(pos2(0.0, 0.0), pos2(3.0, 3.0));
        buf.draw_primitives(&[clipped(&mesh, clip)], &store);
        assert_eq!(pixel(&buf, 1, 1), [255, 0, 0, 255]);
        assert_eq!(
            pixel(&buf, 4, 4),
            [0, 0, 0, 255],
            "outside clip stays background"
        );
        assert_eq!(
            pixel(&buf, 1, 5),
            [0, 0, 0, 255],
            "below clip stays background"
        );
    }

    #[test]
    fn damage_plan_detects_only_the_changed_primitive() {
        let old = clipped(
            &solid_quad_mesh(0.0, 0.0, 2.0, 2.0, color(255, 0, 0, 255)),
            Rect::from_min_max(pos2(0.0, 0.0), pos2(8.0, 8.0)),
        );
        let new = clipped(
            &solid_quad_mesh(4.0, 4.0, 6.0, 6.0, color(255, 0, 0, 255)),
            Rect::from_min_max(pos2(0.0, 0.0), pos2(8.0, 8.0)),
        );
        let snapshot = DamageSnapshot {
            signatures: vec![primitive_signature(&old)],
            rects: vec![primitive_rect(&old).unwrap()],
        };
        let plan = damage_plan(Some(&snapshot), std::slice::from_ref(&new));
        assert!(!plan.unchanged);
        assert_eq!(
            plan.rects,
            vec![Rect::from_min_max(pos2(0.0, 0.0), pos2(6.0, 6.0))]
        );

        let same = damage_plan(Some(&plan.snapshot), &[new]);
        assert!(same.unchanged);
        assert!(same.rects.is_empty());
    }

    #[test]
    fn damage_plan_falls_back_when_primitive_count_or_damage_is_unbounded() {
        let quad = clipped(
            &solid_quad_mesh(0.0, 0.0, 1.0, 1.0, color(255, 0, 0, 255)),
            Rect::from_min_max(pos2(0.0, 0.0), pos2(8.0, 8.0)),
        );
        let old = DamageSnapshot {
            signatures: vec![primitive_signature(&quad), 0],
            rects: vec![primitive_rect(&quad).unwrap(), Rect::NOTHING],
        };
        assert_eq!(
            damage_plan(Some(&old), std::slice::from_ref(&quad)),
            full_damage_public()
        );

        let old = DamageSnapshot {
            signatures: Vec::new(),
            rects: Vec::new(),
        };
        assert_eq!(
            damage_plan(Some(&old), &vec![quad; MAX_DAMAGE_RECTS + 1]),
            full_damage_public()
        );
    }

    fn full_damage_public() -> DamagePlan {
        DamagePlan {
            unchanged: false,
            snapshot: DamageSnapshot {
                signatures: Vec::new(),
                rects: Vec::new(),
            },
            rects: vec![Rect::EVERYTHING],
        }
    }

    #[test]
    fn raster_benchmark_reports_smoke_baseline() {
        const WIDTH: usize = 1280;
        const HEIGHT: usize = 800;
        const RUNS: usize = 21;

        let image = ColorImage {
            size: [64, 64],
            source_size: egui::Vec2::new(64.0, 64.0),
            pixels: vec![Color32::from_rgba_unmultiplied(64, 64, 64, 64); 64 * 64],
        };
        let mut store = TextureStore::default();
        store.apply(delta_whole(
            TextureId::Managed(0),
            image,
            TextureOptions::LINEAR,
        ));

        let mut mesh = Mesh {
            texture_id: TextureId::Managed(0),
            vertices: Vec::new(),
            indices: Vec::new(),
        };
        const CELL: usize = 20;
        for y in 0..(HEIGHT / CELL) {
            for x in 0..(WIDTH / CELL) {
                let left = (x * CELL) as f32;
                let top = (y * CELL) as f32;
                let right = left + CELL as f32;
                let bottom = top + CELL as f32;
                let uv_scale = 1.0 / 64.0;
                let base = mesh.vertices.len() as u32;
                mesh.vertices.extend([
                    Vertex {
                        pos: pos2(left, top),
                        uv: pos2(0.0, 0.0),
                        color: Color32::from_rgba_unmultiplied(255, 255, 255, 255),
                    },
                    Vertex {
                        pos: pos2(right, top),
                        uv: pos2(CELL as f32 * uv_scale, 0.0),
                        color: Color32::from_rgba_unmultiplied(240, 240, 240, 255),
                    },
                    Vertex {
                        pos: pos2(right, bottom),
                        uv: pos2(CELL as f32 * uv_scale, CELL as f32 * uv_scale),
                        color: Color32::from_rgba_unmultiplied(224, 224, 224, 255),
                    },
                    Vertex {
                        pos: pos2(left, bottom),
                        uv: pos2(0.0, CELL as f32 * uv_scale),
                        color: Color32::from_rgba_unmultiplied(208, 208, 208, 255),
                    },
                ]);
                mesh.indices.extend_from_slice(&[
                    base,
                    base + 1,
                    base + 2,
                    base,
                    base + 2,
                    base + 3,
                ]);
            }
        }
        let primitive = ClippedPrimitive {
            clip_rect: Rect::from_min_size(Pos2::ZERO, egui::vec2(WIDTH as f32, HEIGHT as f32)),
            primitive: Primitive::Mesh(mesh),
        };
        let primitives = [primitive];
        let mut timings_ms = Vec::with_capacity(RUNS);

        for _ in 0..RUNS {
            let mut frame = FrameBuffer::new(WIDTH, HEIGHT).unwrap();
            frame.clear(Color32::from_rgba_premultiplied(27, 27, 27, 255));
            let started = std::time::Instant::now();
            frame.draw_primitives(&primitives, &store);
            std::hint::black_box(&frame.data);
            timings_ms.push(started.elapsed().as_secs_f64() * 1000.0);
        }
        timings_ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let percentile = |index: usize| timings_ms[index.min(RUNS - 1)];
        const TRIANGLES: usize = (WIDTH / CELL) * (HEIGHT / CELL) * 2;
        eprintln!(
            "raster benchmark: full-frame p50={:.3}ms p95={:.3}ms max={:.3}ms triangles={}",
            percentile(RUNS / 2),
            percentile((RUNS * 95).div_ceil(100) - 1),
            timings_ms[RUNS - 1],
            TRIANGLES,
        );
    }

    #[test]
    fn realistic_ui_benchmark_reports_typing_hover_and_scroll_damage() {
        const RUNS: usize = 15;
        let ctx = egui::Context::default();
        let mut query = String::new();
        let (_primitives, textures_delta) =
            run_realistic_ui_frame(&ctx, &mut query, None, pos2(640.0, 21.0));
        let mut textures = TextureStore::default();
        textures.apply(textures_delta);
        let clear = ctx.global_style().visuals.panel_fill;

        // The click selects the text field before synthetic IME text arrives.
        let focus = egui::Event::PointerButton {
            pos: pos2(640.0, 21.0),
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::default(),
        };
        let (_primitives, textures_delta) =
            run_realistic_ui_frame(&ctx, &mut query, Some(focus), pos2(640.0, 21.0));
        textures.apply(textures_delta);
        let focus_release = egui::Event::PointerButton {
            pos: pos2(640.0, 21.0),
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::default(),
        };
        let (_primitives, textures_delta) =
            run_realistic_ui_frame(&ctx, &mut query, Some(focus_release), pos2(640.0, 21.0));
        textures.apply(textures_delta);

        let mut full_ms = Vec::with_capacity(RUNS);
        for index in 0..RUNS {
            let letter = (b'a' + (index % 26) as u8) as char;
            let event = egui::Event::Text(letter.to_string());
            let (primitives, textures_delta) =
                run_realistic_ui_frame(&ctx, &mut query, Some(event), pos2(640.0, 21.0));
            textures.apply(textures_delta);
            let mut frame = FrameBuffer::new(1_280, 800).expect("typing frame");
            frame.clear(clear);
            let started = std::time::Instant::now();
            frame.draw_primitives(&primitives, &textures);
            std::hint::black_box(&frame.data);
            full_ms.push(started.elapsed().as_secs_f64() * 1_000.0);
        }
        assert_eq!(query.len(), RUNS);

        let mut hover_ms = Vec::with_capacity(RUNS);
        let mut hover_damage_rects = 0;
        let mut previous = None;
        for index in 0..RUNS {
            let pointer = pos2(720.0, 120.0 + index as f32);
            let (primitives, textures_delta) =
                run_realistic_ui_frame(&ctx, &mut query, None, pointer);
            textures.apply(textures_delta);
            let measured =
                measure_realistic_ui_damage(previous.as_ref(), &primitives, &textures, clear);
            hover_ms.push(measured.elapsed_ms);
            hover_damage_rects = hover_damage_rects.max(measured.damage_rect_count);
            previous = Some(measured.snapshot);
        }

        let mut scroll_ms = Vec::with_capacity(RUNS);
        let mut scroll_damage_rects = 0;
        for _ in 0..RUNS {
            let event = egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Line,
                delta: egui::vec2(0.0, 2.0),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::default(),
            };
            let (primitives, textures_delta) =
                run_realistic_ui_frame(&ctx, &mut query, Some(event), pos2(720.0, 400.0));
            textures.apply(textures_delta);
            let measured =
                measure_realistic_ui_damage(previous.as_ref(), &primitives, &textures, clear);
            scroll_ms.push(measured.elapsed_ms);
            scroll_damage_rects = scroll_damage_rects.max(measured.damage_rect_count);
            previous = Some(measured.snapshot);
        }

        let percentile = |mut values: Vec<f64>| {
            values.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let index = |rank: f64| {
                ((rank * (values.len() - 1) as f64).round() as usize).min(values.len() - 1)
            };
            (
                values[index(0.50)],
                values[index(0.95)],
                values[index(0.99)],
            )
        };
        let (typing_p50, typing_p95, typing_p99) = percentile(full_ms);
        let (hover_p50, hover_p95, hover_p99) = percentile(hover_ms);
        let (scroll_p50, scroll_p95, scroll_p99) = percentile(scroll_ms);
        eprintln!(
            "real UI benchmark: typing full p50={typing_p50:.3}ms p95={typing_p95:.3}ms p99={typing_p99:.3}ms; hover damage p50={hover_p50:.3}ms p95={hover_p95:.3}ms p99={hover_p99:.3}ms max_rects={hover_damage_rects}; scroll damage p50={scroll_p50:.3}ms p95={scroll_p95:.3}ms p99={scroll_p99:.3}ms max_rects={scroll_damage_rects}"
        );
    }

    #[test]
    fn partial_clear_and_copy_are_bounded_to_their_rect() {
        let mut buf = FrameBuffer::new(4, 2).unwrap();
        buf.clear(color(0, 0, 0, 255));
        buf.clear_rect(
            Rect::from_min_max(pos2(1.0, 0.0), pos2(3.0, 1.0)),
            color(255, 0, 0, 255),
        );
        assert_eq!(pixel(&buf, 0, 0), [0, 0, 0, 255]);
        assert_eq!(pixel(&buf, 1, 0), [255, 0, 0, 255]);
        assert_eq!(pixel(&buf, 2, 0), [255, 0, 0, 255]);
        assert_eq!(pixel(&buf, 3, 0), [0, 0, 0, 255]);
        assert_eq!(pixel(&buf, 0, 1), [0, 0, 0, 255]);

        let mut out = vec![0x1234_5678_u32; 6];
        assert!(buf.write_xrgb_rect(&mut out, 3, (1, 0, 3, 1)));
        assert_eq!(out[0], 0x1234_5678);
        assert_eq!(out[1], 0x00FF_0000);
        assert_eq!(out[2], 0x00FF_0000);
        assert_eq!(out[3], 0x1234_5678);
        assert_eq!(out[4], 0x1234_5678);
        assert_eq!(out[5], 0x1234_5678);
        assert!(!buf.write_xrgb_rect(&mut out, 3, (0, 0, 4, 1)));
    }

    fn solid_quad_mesh(x0: f32, y0: f32, x1: f32, y1: f32, c: Color32) -> Mesh {
        Mesh {
            texture_id: TextureId::Managed(0),
            vertices: vec![
                vertex(x0, y0, 0.0, 0.0, c),
                vertex(x1, y0, 0.0, 0.0, c),
                vertex(x0, y1, 0.0, 0.0, c),
                vertex(x0, y1, 0.0, 0.0, c),
                vertex(x1, y0, 0.0, 0.0, c),
                vertex(x1, y1, 0.0, 0.0, c),
            ],
            indices: vec![0, 1, 2, 3, 4, 5],
        }
    }

    #[test]
    fn solid_quad_fills_pixel_centers_exactly() {
        let mut buf = FrameBuffer::new(6, 6).unwrap();
        buf.clear(color(0, 0, 0, 255));
        buf.draw_primitives(
            &[clipped(
                &solid_quad_mesh(1.2, 1.2, 4.8, 4.8, color(255, 0, 0, 255)),
                Rect::from_min_max(pos2(0.0, 0.0), pos2(6.0, 6.0)),
            )],
            &white_texture_store(),
        );
        for y in 1..5 {
            for x in 1..5 {
                assert_eq!(pixel(&buf, x, y), [255, 0, 0, 255]);
            }
        }
        assert_eq!(pixel(&buf, 0, 2), [0, 0, 0, 255]);
        assert_eq!(pixel(&buf, 5, 2), [0, 0, 0, 255]);
    }

    #[test]
    fn solid_quad_respects_clip_rect() {
        let mut buf = FrameBuffer::new(10, 10).unwrap();
        buf.clear(color(0, 0, 0, 255));
        buf.draw_primitives(
            &[clipped(
                &solid_quad_mesh(0.0, 0.0, 10.0, 10.0, color(255, 0, 0, 255)),
                Rect::from_min_max(pos2(2.0, 2.0), pos2(5.0, 5.0)),
            )],
            &white_texture_store(),
        );
        for y in 2..5 {
            for x in 2..5 {
                assert_eq!(pixel(&buf, x, y), [255, 0, 0, 255]);
            }
        }
        assert_eq!(pixel(&buf, 1, 3), [0, 0, 0, 255]);
        assert_eq!(pixel(&buf, 5, 3), [0, 0, 0, 255]);
    }

    #[test]
    fn translucent_solid_quad_blends_with_the_background() {
        let source = Color32::from_rgba_premultiplied(128, 0, 0, 128);
        assert_eq!(source.to_array(), [128, 0, 0, 128]);
        let mesh = solid_quad_mesh(0.0, 0.0, 4.0, 4.0, source);
        assert!(
            mesh.vertices
                .iter()
                .all(|v| v.color.to_array() == [128, 0, 0, 128])
        );
        assert!(solid_quad(
            &mesh.vertices[0],
            &mesh.vertices[1],
            &mesh.vertices[2],
            &mesh.vertices[3],
            &mesh.vertices[4],
            &mesh.vertices[5]
        ));
        let mut buf = FrameBuffer::new(4, 4).unwrap();
        buf.clear(color(0, 0, 0, 255));
        buf.draw_primitives(
            &[clipped(
                &mesh,
                Rect::from_min_max(pos2(0.0, 0.0), pos2(4.0, 4.0)),
            )],
            &white_texture_store(),
        );
        for y in 0..4 {
            for x in 0..4 {
                assert_eq!(pixel(&buf, x, y), [128, 0, 0, 255]);
            }
        }
    }

    #[test]
    fn texture_nearest_sampling_uses_texel_centers() {
        let mut buf = FrameBuffer::new(4, 1).unwrap();
        buf.clear(color(0, 0, 0, 255));
        // A 2x1 texture: left texel red, right texel blue.
        let image = ColorImage {
            size: [2, 1],
            source_size: egui::Vec2::new(2.0, 1.0),
            pixels: vec![color(255, 0, 0, 255), color(0, 0, 255, 255)],
        };
        let mut store = TextureStore::new();
        let id = TextureId::User(7);
        store.apply(delta_whole(id, image.clone(), TextureOptions::NEAREST));
        // A quad covering 0..4 px; uv 0..1. Texel centers at u=0.25 (red) and
        // u=0.75 (blue).
        let mesh = Mesh {
            texture_id: id,
            vertices: vec![
                vertex(0.0, 0.0, 0.0, 0.0, color(255, 255, 255, 255)),
                vertex(4.0, 0.0, 1.0, 0.0, color(255, 255, 255, 255)),
                vertex(0.0, 1.0, 0.0, 1.0, color(255, 255, 255, 255)),
                vertex(4.0, 1.0, 1.0, 1.0, color(255, 255, 255, 255)),
            ],
            indices: vec![0, 1, 2, 1, 3, 2],
        };
        buf.draw_primitives(
            &[clipped(
                &mesh,
                Rect::from_min_max(pos2(0.0, 0.0), pos2(4.0, 1.0)),
            )],
            &store,
        );
        // Pixel 0 center u = 0.125 -> nearest red; pixel 1 u=0.375 red;
        // pixel 2 u=0.625 blue; pixel 3 u=0.875 blue.
        assert_eq!(pixel(&buf, 0, 0), [255, 0, 0, 255]);
        assert_eq!(pixel(&buf, 1, 0), [255, 0, 0, 255]);
        assert_eq!(pixel(&buf, 2, 0), [0, 0, 255, 255]);
        assert_eq!(pixel(&buf, 3, 0), [0, 0, 255, 255]);
    }

    #[test]
    fn texture_store_partial_delta_grows_and_blits() {
        let mut store = TextureStore::new();
        let id = TextureId::default(); // font atlas
        // Initial glyph patch at (0,0) 2x2.
        store.apply(delta_partial(id, 0, 0, 2, 2, color(255, 255, 255, 255)));
        let tex = store.get(&id).unwrap();
        assert_eq!((tex.width, tex.height), (2, 2));
        // Second patch at (2,0) 2x2 grows the atlas to 4x2.
        store.apply(delta_partial(id, 2, 0, 2, 2, color(0, 255, 0, 255)));
        let tex = store.get(&id).unwrap();
        assert_eq!((tex.width, tex.height), (4, 2));
        assert_eq!(pixel_at(tex, 0, 0), [255, 255, 255, 255]);
        assert_eq!(pixel_at(tex, 3, 0), [0, 255, 0, 255]);
        assert_eq!(pixel_at(tex, 0, 1), [255, 255, 255, 255]);
    }

    #[test]
    fn texture_store_free_removes_and_whole_delta_replaces() {
        let mut store = TextureStore::new();
        let id = TextureId::User(3);
        store.apply(delta_whole(
            id,
            img_1x1(color(255, 0, 0, 255)),
            TextureOptions::LINEAR,
        ));
        assert!(store.get(&id).is_some());
        store.apply(delta_whole(
            id,
            img_1x1(color(0, 255, 0, 255)),
            TextureOptions::LINEAR,
        ));
        let tex = store.get(&id).unwrap();
        assert_eq!(tex.width, 1);
        assert_eq!(pixel_at(tex, 0, 0), [0, 255, 0, 255]);
        // Free.
        let mut delta = TexturesDelta::default();
        delta.free.insert(id);
        store.apply(delta);
        assert!(store.get(&id).is_none());
    }

    #[test]
    fn oversized_whole_delta_is_rejected() {
        let mut store = TextureStore::new();
        let huge = ColorImage {
            size: [MAX_TEXTURE_SIDE + 1, 1],
            source_size: egui::Vec2::splat(1.0),
            pixels: vec![color(1, 2, 3, 255); MAX_TEXTURE_SIDE + 1],
        };
        store.apply(delta_whole(
            TextureId::User(1),
            huge,
            TextureOptions::LINEAR,
        ));
        assert!(store.get(&TextureId::User(1)).is_none());
    }

    #[test]
    fn degenerate_triangle_is_skipped_without_panic() {
        let mut buf = FrameBuffer::new(4, 4).unwrap();
        buf.clear(color(0, 0, 0, 255));
        let mesh = Mesh {
            texture_id: TextureId::Managed(0),
            vertices: vec![
                vertex(1.0, 1.0, 0.0, 0.0, color(255, 0, 0, 255)),
                vertex(1.0, 1.0, 0.0, 0.0, color(255, 0, 0, 255)),
                vertex(2.0, 2.0, 0.0, 0.0, color(255, 0, 0, 255)),
            ],
            indices: vec![0, 1, 2],
        };
        let store = white_texture_store();
        buf.draw_primitives(
            &[clipped(
                &mesh,
                Rect::from_min_max(pos2(0.0, 0.0), pos2(4.0, 4.0)),
            )],
            &store,
        );
        assert_eq!(pixel(&buf, 1, 1), [0, 0, 0, 255]);
    }

    #[test]
    fn alpha_blending_is_premultiplied_src_over() {
        let mut buf = FrameBuffer::new(1, 1).unwrap();
        buf.clear(color(100, 100, 100, 255));
        // Half-opaque red over gray: out = 255*0.5 + 100*0.5 = 177.5 -> 178.
        let mesh = Mesh {
            texture_id: TextureId::Managed(0),
            vertices: vec![
                vertex(0.0, 0.0, 0.0, 0.0, color(255, 0, 0, 128)),
                vertex(1.0, 0.0, 0.0, 0.0, color(255, 0, 0, 128)),
                vertex(0.0, 1.0, 0.0, 0.0, color(255, 0, 0, 128)),
            ],
            indices: vec![0, 1, 2],
        };
        let store = white_texture_store();
        buf.draw_primitives(
            &[clipped(
                &mesh,
                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            )],
            &store,
        );
        // Premultiplied: src = vertex(128,0,0,128) * white = (128,0,0,128);
        // out = src + dst*(1-128/255) = (178, 50, 50, 255).
        assert_eq!(pixel(&buf, 0, 0), [178, 50, 50, 255]);
    }

    #[test]
    fn write_xrgb_swizzles_and_drops_alpha() {
        let mut buf = FrameBuffer::new(2, 1).unwrap();
        buf.data = vec![255, 128, 0, 255, 10, 20, 30, 40];
        let mut out = [0u32; 2];
        buf.write_xrgb(&mut out);
        assert_eq!(out[0], (255u32 << 16) | (128 << 8));
        assert_eq!(out[1], (10u32 << 16) | (20 << 8) | 30);
    }

    /// The packer is the single place the DIB pixel layout is decided, so the
    /// byte order and the dropped high byte are asserted directly.
    #[test]
    fn xrgb_pixel_packs_rgb_and_leaves_high_byte_zero() {
        assert_eq!(xrgb_pixel(0xff, 0x80, 0x00), 0x00ff_8000);
        assert_eq!(xrgb_pixel(0, 0, 0), 0);
        assert_eq!(xrgb_pixel(1, 2, 3), 0x0001_0203);
    }

    /// Padding is what keeps a client area that grew after the last paint from
    /// showing softbuffer's black DIB, so the exact-fit case must stay
    /// byte-identical to the plain writer.
    #[test]
    fn write_xrgb_padded_exact_fit_matches_write_xrgb() {
        let mut src = FrameBuffer::new(2, 2).unwrap();
        src.data = vec![1, 2, 3, 255, 4, 5, 6, 255, 7, 8, 9, 255, 10, 11, 12, 255];
        let mut padded = [0u32; 4];
        let mut plain = [0u32; 4];
        write_xrgb_padded(&src, &mut padded, 2, 2, 0x00ab_cdef);
        src.write_xrgb(&mut plain);
        assert_eq!(padded, plain);
    }

    #[test]
    fn write_xrgb_padded_fills_rows_below_the_source() {
        let mut src = FrameBuffer::new(2, 1).unwrap();
        src.data = vec![1, 2, 3, 255, 4, 5, 6, 255];
        let mut out = [0u32; 6];
        write_xrgb_padded(&src, &mut out, 2, 3, 0x00ab_cdef);
        assert_eq!(&out[0..2], &[0x0001_0203, 0x0004_0506]);
        assert_eq!(&out[2..6], &[0x00ab_cdef; 4]);
    }

    #[test]
    fn write_xrgb_padded_fills_columns_right_of_the_source() {
        let mut src = FrameBuffer::new(1, 2).unwrap();
        src.data = vec![1, 2, 3, 255, 4, 5, 6, 255];
        let mut out = [0u32; 4];
        write_xrgb_padded(&src, &mut out, 2, 2, 0x00ff_0000);
        assert_eq!(out, [0x0001_0203, 0x00ff_0000, 0x0004_0506, 0x00ff_0000]);
    }

    /// A destination shorter than one stride cannot be written; the writer must
    /// stop instead of panicking, because the surface size comes from the OS.
    #[test]
    fn write_xrgb_padded_tolerates_undersized_and_empty_destination() {
        let mut src = FrameBuffer::new(2, 2).unwrap();
        src.clear(Color32::WHITE);
        let white = 0x00ff_ffff;

        let mut empty = [0u32; 0];
        write_xrgb_padded(&src, &mut empty, 2, 2, 7);
        assert!(empty.is_empty());

        // A zero stride has no writable pixel; it must not divide or slice.
        let mut zero_stride = [0u32; 1];
        write_xrgb_padded(&src, &mut zero_stride, 0, 4, 9);
        assert_eq!(&zero_stride[..], &[0]);

        // Two rows fit, the third does not: the writer stops at the boundary and
        // leaves the untouched tail alone rather than panicking.
        let mut short = [0u32; 3];
        write_xrgb_padded(&src, &mut short, 2, 4, 9);
        assert_eq!(&short[..], &[white, white, 0]);
    }

    /// A source row the buffer cannot supply degrades to the pad colour; it must
    /// never index out of bounds (the frame is sized by the window, the OS).
    #[test]
    fn write_xrgb_padded_pads_rows_the_source_cannot_supply() {
        let short = FrameBuffer {
            width: 2,
            height: 2,
            data: vec![1, 2, 3, 255, 4, 5, 6, 255],
        };
        let mut out = [0u32; 4];
        write_xrgb_padded(&short, &mut out, 2, 2, 0x0011_2233);
        assert_eq!(out, [0x0001_0203, 0x0004_0506, 0x0011_2233, 0x0011_2233]);
    }

    /// End-to-end check against a real `egui::Context`: the panel fill, the
    /// widget fills and the glyphs must all land in the framebuffer.
    ///
    /// Regression guard for the uniformly black launcher: every solid fill egui
    /// emits samples the default 1x1 white texture, so a texture store that
    /// never receives it silently paints the window in the clear color alone.
    #[test]
    fn headless_egui_pass_paints_panel_widgets_and_glyphs() {
        let frame = headless_egui_frame(240, 120);
        let panel = pixel(&frame, 4, 60);
        assert!(
            panel[0] > 8 && panel[3] == 255,
            "panel fill never painted: {panel:?}"
        );
        assert!(
            distinct_colors(&frame) > 8,
            "flat frame, nothing was rasterized"
        );
    }

    /// The glyph layer must survive rasterization, otherwise the UI degrades to
    /// invisible text (the other half of the "all black" report).
    #[test]
    fn headless_egui_pass_renders_readable_text() {
        let frame = headless_egui_frame(240, 120);
        let panel = pixel(&frame, 4, 60);
        let mut differing = 0;
        for y in 8..32 {
            for x in 8..160 {
                if pixel(&frame, x, y) != panel {
                    differing += 1;
                }
            }
        }
        // A heading plus a CJK label is worth far more than this; the low bound
        // only catches a missing or blank font atlas.
        assert!(differing > 60, "glyph layer is missing: {differing}");
    }

    struct RealUiFrame {
        snapshot: DamageSnapshot,
        damage_rect_count: usize,
        elapsed_ms: f64,
    }

    /// Runs one pass through a real egui context with a search field, filter
    /// buttons and a virtualized result list. This is deliberately a stable
    /// "representative launcher" UI, not a hand-built triangle workload.
    fn run_realistic_ui_frame(
        ctx: &egui::Context,
        query: &mut String,
        event: Option<egui::Event>,
        pointer: Pos2,
    ) -> (Vec<ClippedPrimitive>, egui::TexturesDelta) {
        let mut events = Vec::with_capacity(2);
        if let Some(event) = event {
            events.push(event);
        }
        events.push(egui::Event::PointerMoved(pointer));
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1_280.0, 800.0))),
            events,
            ..Default::default()
        };
        let output = ctx.run_ui(raw, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                egui::Panel::top("benchmark_search").show(ui, |ui| {
                    ui.add_sized(
                        [ui.available_width(), 42.0],
                        egui::TextEdit::singleline(query)
                            .hint_text("搜索电脑上的任何内容")
                            .id_salt("benchmark_query"),
                    );
                    ui.horizontal(|ui| {
                        for label in ["全部", "文档", "图片", "视频", "音频"] {
                            let _ = ui.selectable_label(label == "视频", label);
                        }
                        let _ = ui.button("更多筛选");
                    });
                });
                egui::ScrollArea::vertical()
                    .id_salt("benchmark_results")
                    .show_rows(ui, 62.0, 1_000, |ui, range| {
                        for row in range {
                            egui::Frame::default().show(ui, |ui| {
                                ui.set_min_size(egui::vec2(ui.available_width(), 58.0));
                                ui.horizontal(|ui| {
                                    ui.strong(format!("Result {row}"));
                                    ui.label(format!(
                                        "C:\\library\\media\\video\\result-{row}.mp4"
                                    ));
                                    if row % 8 == pointer.y as usize % 8 {
                                        let _ = ui.button("Open");
                                    }
                                });
                            });
                        }
                    });
            });
        });
        let primitives = ctx.tessellate(output.shapes, output.pixels_per_point);
        (primitives, output.textures_delta)
    }

    /// Measures one changed real-UI frame. `textures` persists font-atlas
    /// changes; the framebuffer is a clean cache equivalent to the live window.
    fn measure_realistic_ui_damage(
        previous: Option<&DamageSnapshot>,
        primitives: &[ClippedPrimitive],
        textures: &TextureStore,
        clear: Color32,
    ) -> RealUiFrame {
        let plan = damage_plan(previous, primitives);
        let mut frame = FrameBuffer::new(1_280, 800).expect("benchmark frame");
        frame.clear(clear);
        let started = std::time::Instant::now();
        for damage in &plan.rects {
            frame.clear_rect(*damage, clear);
            frame.draw_primitives_intersecting(primitives, textures, *damage);
        }
        std::hint::black_box(&frame.data);
        RealUiFrame {
            snapshot: plan.snapshot,
            damage_rect_count: plan.rects.len(),
            elapsed_ms: started.elapsed().as_secs_f64() * 1_000.0,
        }
    }

    /// Renders a representative UI with a real `egui::Context` through the CPU
    /// rasterizer. `PS_GUI_DUMP=<dir>` also writes a PPM for visual inspection.
    fn headless_egui_frame(width: usize, height: usize) -> FrameBuffer {
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(width as f32, height as f32),
            )),
            ..Default::default()
        };
        let full_output = ctx.run_ui(raw, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                ui.heading("Personal Search");
                ui.label("搜索电脑上的任何内容");
                let _ = ui.button("打开");
            });
        });
        let clear = ctx.global_style().visuals.panel_fill;
        let primitives = ctx.tessellate(full_output.shapes, full_output.pixels_per_point);
        let mut textures = TextureStore::new();
        textures.apply(full_output.textures_delta);
        assert!(
            textures
                .get(&TextureId::default())
                .is_some_and(|texture| texture.width > 0),
            "egui must ship a default white texture for solid fills"
        );
        let mut frame = FrameBuffer::new(width, height).expect("frame");
        frame.clear(clear);
        frame.draw_primitives(&primitives, &textures);
        frame
    }

    /// The sampler must clamp at the texture edge instead of extrapolating.
    ///
    /// Regression guard for the wrong-hue UI: uv (0, 0) is the texel every
    /// solid fill samples, and extrapolating past it produced 573.75 there, so
    /// the per-channel clamp afterwards rewrote the hue of the whole interface.
    #[test]
    fn bilinear_clamps_at_the_edge_instead_of_extrapolating() {
        let tex = CpuTexture {
            width: 2,
            height: 2,
            // Origin texel is the white pixel solid fills sample; the rest of
            // the atlas is empty, so any extrapolation shows up immediately.
            data: vec![255, 255, 255, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
            options: TextureOptions::LINEAR,
            is_alpha_mask: false,
        };
        assert_eq!(
            sample_bilinear(&tex, 0.0, 0.0, 2, 2),
            (255.0, 255.0, 255.0, 255.0)
        );
        // A convex combination can never leave the corner range.
        for (u, v) in [(0.25, 0.25), (0.5, 0.5), (0.75, 0.25), (1.0, 1.0)] {
            let s = sample_bilinear(&tex, u, v, 2, 2);
            for channel in [s.0, s.1, s.2, s.3] {
                assert!((0.0..=255.0).contains(&channel), "uv {u},{v} -> {s:?}");
            }
        }
        // Out-of-range and NaN uv must clamp to a real texel, never index one.
        assert_eq!(sample_bilinear(&tex, -4.0, -4.0, 2, 2).0, 255.0);
        assert!(sample_bilinear(&tex, 9.0, 9.0, 2, 2).0 <= 255.0);
        assert_eq!(
            sample_bilinear(&tex, f32::NAN, f32::NAN, 2, 2),
            (255.0, 255.0, 255.0, 255.0)
        );
    }

    /// End-to-end hue guard: a fill egui asked for in an opaque color must
    /// reach the framebuffer with that color, not a hue-rotated imitation.
    #[test]
    fn headless_egui_selection_fill_keeps_eguis_hue() {
        let ctx = egui::Context::default();
        ctx.set_visuals(egui::Visuals::dark());
        let expected = ctx.global_style().visuals.selection.bg_fill;
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(240.0, 120.0),
            )),
            ..Default::default()
        };
        let full = ctx.run_ui(raw, |ui| {
            let _ = ui.selectable_label(true, "selected");
        });
        let primitives = ctx.tessellate(full.shapes, full.pixels_per_point);
        let mut textures = TextureStore::new();
        textures.apply(full.textures_delta);
        let mut frame = FrameBuffer::new(240, 120).expect("frame");
        frame.clear(ctx.global_style().visuals.panel_fill);
        frame.draw_primitives(&primitives, &textures);

        // Mode color of the strip right of the glyph run: the widget fill,
        // without the anti-aliased text on top of it.
        let mut seen = std::collections::BTreeMap::<[u8; 3], u32>::new();
        for y in 4..14usize {
            for x in 44..58usize {
                let p = pixel(&frame, x, y);
                *seen.entry([p[0], p[1], p[2]]).or_insert(0) += 1;
            }
        }
        let painted = *seen
            .iter()
            .max_by_key(|(_, count)| **count)
            .map(|(color, _)| color)
            .expect("the selection fill was never painted");
        let channels = [
            (painted[0], expected.r()),
            (painted[1], expected.g()),
            (painted[2], expected.b()),
        ];
        for (got, want) in channels {
            let delta = i16::from(got) - i16::from(want);
            assert!(
                delta.abs() <= 8,
                "selection fill drifted: got {painted:?}, egui asked {expected:?}"
            );
        }
    }

    #[test]
    fn winding_does_not_change_the_composited_color() {
        // The barycentric divisor used to keep the pre-swap sign, so clockwise
        // triangles interpolated with negative weights and every saturated fill
        // in the UI came out with a shifted hue. Solid blue over an opaque gray
        // clear is the smallest case that pins the fix.
        let mut store = TextureStore::new();
        store.textures.insert(
            egui::TextureId::Managed(0),
            CpuTexture {
                width: 2,
                height: 2,
                data: vec![255, 255, 255, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
                options: TextureOptions::LINEAR,
                is_alpha_mask: false,
            },
        );
        let blue = Color32::from_rgb(0, 92, 128);
        let clip = Rect::from_min_max(pos2(0.0, 0.0), pos2(24.0, 24.0));
        let paint = |indices: Vec<u32>| {
            let mesh = Mesh {
                texture_id: egui::TextureId::Managed(0),
                vertices: vec![
                    vertex(2.0, 2.0, 0.0, 0.0, blue),
                    vertex(18.0, 2.0, 0.0, 0.0, blue),
                    vertex(18.0, 18.0, 0.0, 0.0, blue),
                    vertex(2.0, 18.0, 0.0, 0.0, blue),
                ],
                indices,
            };
            let mut buf = FrameBuffer::new(24, 24).unwrap();
            buf.clear(Color32::from_rgb(27, 27, 27));
            buf.draw_primitives(&[clipped(&mesh, clip)], &store);
            pixel(&buf, 10, 10)
        };

        let ccw = paint(vec![0, 1, 2, 2, 1, 3]);
        let cw = paint(vec![0, 2, 1, 2, 3, 1]);
        assert_eq!(ccw, cw, "winding must not change the result");
        assert_eq!(&ccw[..3], &[0, 92, 128], "solid fill must keep its hue");
    }

    fn distinct_colors(frame: &FrameBuffer) -> usize {
        let mut seen = std::collections::HashSet::new();
        for chunk in frame.data.chunks(4) {
            seen.insert([chunk[0], chunk[1], chunk[2]]);
        }
        seen.len()
    }

    // ---- helpers ----

    fn clipped(mesh: &Mesh, clip: Rect) -> ClippedPrimitive {
        ClippedPrimitive {
            clip_rect: clip,
            primitive: Primitive::Mesh(mesh.clone()),
        }
    }

    fn img_1x1(c: Color32) -> ColorImage {
        ColorImage {
            size: [1, 1],
            source_size: egui::Vec2::splat(1.0),
            pixels: vec![c],
        }
    }

    fn white_texture_store() -> TextureStore {
        let mut store = TextureStore::new();
        store.apply(delta_whole(
            TextureId::Managed(0),
            img_1x1(color(255, 255, 255, 255)),
            TextureOptions::LINEAR,
        ));
        store
    }

    fn delta_whole(id: TextureId, image: ColorImage, options: TextureOptions) -> TexturesDelta {
        let mut delta = TexturesDelta::default();
        delta.set.insert(
            id,
            std::iter::once(ImageDelta::full(
                ImageData::Color(std::sync::Arc::new(image)),
                options,
            ))
            .collect(),
        );
        delta
    }

    fn delta_partial(
        id: TextureId,
        x: usize,
        y: usize,
        w: usize,
        h: usize,
        c: Color32,
    ) -> TexturesDelta {
        let mut delta = TexturesDelta::default();
        let image = ColorImage {
            size: [w, h],
            source_size: egui::Vec2::new(w as f32, h as f32),
            pixels: vec![c; w * h],
        };
        delta.set.insert(
            id,
            std::iter::once(ImageDelta::partial(
                [x, y],
                ImageData::Color(std::sync::Arc::new(image)),
                TextureOptions::LINEAR,
            ))
            .collect(),
        );
        delta
    }

    fn pixel_at(tex: &CpuTexture, x: usize, y: usize) -> [u8; 4] {
        let o = (y * tex.width + x) * 4;
        [
            tex.data[o],
            tex.data[o + 1],
            tex.data[o + 2],
            tex.data[o + 3],
        ]
    }
}
