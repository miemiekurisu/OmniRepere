//! SIMD dot-product kernel (ps-vectors' only unsafe surface).
//!
//! Isolated from `lib.rs` so the FlatExact scan stays a plain-std audit
//! face; the runtime guard lives in `dot_fours_avx2`, the intrinsics
//! body in `dot_fours_avx2_inner` under `#[target_feature]`.

/// AVX2/FMA dot product (runtime-checked host; loadu semantics so no
/// alignment contract on row bytes). Returns None when the host lacks
/// the features so callers fall back to the scalar kernel.
pub fn dot_fours_avx2(a: &[f32], b: &[f32]) -> Option<f32> {
    let capable = std::is_x86_feature_detected!("avx2") && std::is_x86_feature_detected!("fma");
    dot_fours_avx2_if(capable, a, b)
}

/// Feature gate split out from the runtime probe so BOTH arms stay reachable
/// in tests on hosts that always report AVX2+FMA. `capable` must only be true
/// when the host really has both features.
pub(crate) fn dot_fours_avx2_if(capable: bool, a: &[f32], b: &[f32]) -> Option<f32> {
    if !capable {
        return None;
    }
    // SAFETY: the caller passed `capable` only after runtime-detecting
    // avx2+fma on this host.
    Some(unsafe { dot_fours_avx2_inner(a, b) })
}

#[target_feature(enable = "avx2,fma")]
unsafe fn dot_fours_avx2_inner(a: &[f32], b: &[f32]) -> f32 {
    // SAFETY: `#[target_feature(enable)]` gates this body; the caller
    // runtime-checked avx2+fma before dispatching here, so the AVX2/FMA
    // opcodes execute on a core that supports them. The loop guards
    // guarantee every `loadu` reads in-bounds (equal lens enforced by
    // the store's dim validation).
    unsafe {
        use std::arch::x86_64::*;
        let chunks = a.len() / 8;
        let mut acc = _mm256_setzero_ps();
        let mut acc2 = _mm256_setzero_ps();
        let mut i = 0usize;
        while i + 16 <= chunks * 8 {
            let x0 = _mm256_loadu_ps(a[i..].as_ptr());
            let y0 = _mm256_loadu_ps(b[i..].as_ptr());
            let x1 = _mm256_loadu_ps(a[i + 8..].as_ptr());
            let y1 = _mm256_loadu_ps(b[i + 8..].as_ptr());
            acc = _mm256_fmadd_ps(x0, y0, acc);
            acc2 = _mm256_fmadd_ps(x1, y1, acc2);
            i += 16;
        }
        acc = _mm256_add_ps(acc, acc2);
        if i + 8 <= chunks * 8 {
            let x = _mm256_loadu_ps(a[i..].as_ptr());
            let y = _mm256_loadu_ps(b[i..].as_ptr());
            acc = _mm256_fmadd_ps(x, y, acc);
            i += 8;
        }
        let hi = _mm256_extractf128_ps::<1>(acc);
        let lo = _mm256_castps256_ps128(acc);
        let mut out = [0f32; 4];
        _mm_storeu_ps(out.as_mut_ptr(), _mm_add_ps(hi, lo));
        let mut sum = out[0] + out[1] + out[2] + out[3];
        for (x, y) in a[i..].iter().zip(b[i..].iter()) {
            sum += x * y;
        }
        sum
    }
}
