//! Batch 2B text fingerprinting (authority doc §69): normalization, word/CJK
//! shingles, and a deterministic 64-bit SimHash stored in the identity
//! plane. SimHash is computed from the body the extraction pass ALREADY
//! produces (zero extra file reads) and queried by a chunked hamming scan
//! over the identity plane — no LSH side index, no unbounded memory.

/// Word-shingle width for whitespace-delimited scripts.
const WORD_SHINGLE: usize = 5;
/// Char-shingle width for CJK scripts (character n-gram granularity).
const CJK_SHINGLE: usize = 4;
/// Hard feature budget per document; above it a deterministic stride
/// samples so the digest stays a stable function of the whole body.
const MAX_FEATURES: usize = 24_000;
/// Near-duplicate hamming threshold for 64-bit SimHash (~0.85+ JS
/// distance at the canonical threshold of 3).
pub const SIMHASH_HAMMING_MAX: u32 = 3;

/// True when the scalar belongs to a CJK ideograph or kana block.
#[must_use]
pub fn is_cjk(c: char) -> bool {
    matches!(c,
        '\u{3400}'..='\u{4DBF}'
        | '\u{4E00}'..='\u{9FFF}'
        | '\u{F900}'..='\u{FAFF}'
        | '\u{3040}'..='\u{30FF}' )
}

/// FNV-1a 64 over raw bytes — the project's deterministic string hasher
/// (same family as path_object_id, stable across processes/versions).
fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Normalizes text into a feature stream: lowercase, whitespace/punct→
/// separator, CJK runs become char n-grams, other scripts become word
/// 5-grams. Bounded output; the stride kicks in above MAX_FEATURES.
pub fn shingles(body: &str) -> Vec<u64> {
    let mut features: Vec<u64> = Vec::new();
    let lower: Vec<char> = body
        .chars()
        .flat_map(|c| c.to_lowercase())
        .map(|c| {
            if c.is_whitespace() || is_punct(c) {
                ' '
            } else {
                c
            }
        })
        .collect();
    // token pass: split on spaces, CJK runs are shingled per-char
    let mut word: Vec<String> = Vec::with_capacity(WORD_SHINGLE);
    // CJK adjacency: shingle char-wise across contiguous CJK+space runs
    let mut pending_cjk: Vec<char> = Vec::new();
    for ch in lower {
        if ch == ' ' {
            flush_word(&mut word, &mut features);
            if !pending_cjk.is_empty() {
                shingle_cjk(&mut pending_cjk, &mut features);
            }
            continue;
        }
        if is_cjk(ch) {
            flush_word(&mut word, &mut features);
            pending_cjk.push(ch);
        } else {
            if !pending_cjk.is_empty() {
                shingle_cjk(&mut pending_cjk, &mut features);
            }
            word.push(ch.to_string());
            if word.len() == WORD_SHINGLE {
                flush_word(&mut word, &mut features);
            }
        }
    }
    flush_word(&mut word, &mut features);
    if !pending_cjk.is_empty() {
        shingle_cjk(&mut pending_cjk, &mut features);
    }
    features
}

fn is_punct(c: char) -> bool {
    c.is_ascii_punctuation()
        || matches!(
            c,
            '，' | '。' | '、' | '！' | '？' | '；' | '：' | '\u{201C}' | '\u{201D}'
        )
}

fn flush_word(word: &mut Vec<String>, features: &mut Vec<u64>) {
    if word.len() == WORD_SHINGLE {
        features.push(fnv1a(word.concat().as_bytes()));
    }
    word.clear();
}

fn shingle_cjk(run: &mut Vec<char>, features: &mut Vec<u64>) {
    if CJK_SHINGLE <= run.len() {
        for start in 0..=(run.len() - CJK_SHINGLE) {
            let slice: String = run[start..start + CJK_SHINGLE].iter().collect();
            features.push(fnv1a(slice.as_bytes()));
        }
    }
    run.clear();
}

/// 64-bit SimHash over the normalized feature set (canonical: per-bit
/// majority over per-feature FNV bits; uniform weight per feature).
///
/// The stride-sampled tail keeps MAX_FEATURES the only memory bound while
/// every sampled window comes from the whole body (deterministic floor
/// stride — no RNG, so restarts digest identically).
#[must_use]
pub fn simhash(body: &str) -> SimHash {
    let mut features = shingles(body);
    if features.len() > MAX_FEATURES {
        let stride = features.len().div_ceil(MAX_FEATURES);
        features = features
            .into_iter()
            .step_by(stride)
            .take(MAX_FEATURES)
            .collect();
    }
    if features.is_empty() {
        return SimHash(None);
    }
    let mut totals = [0i64; 64];
    for &feature in &features {
        for bit in 0..64 {
            if (feature >> bit) & 1 == 1 {
                totals[bit as usize] += 1;
            } else {
                totals[bit as usize] -= 1;
            }
        }
    }
    let mut digest = 0u64;
    for (slot, &total) in totals.iter().enumerate() {
        if total > 0 {
            digest |= 1u64 << slot;
        }
    }
    SimHash(Some(digest))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SimHash(pub Option<u64>);

impl SimHash {
    /// Hamming distance between set digests; None digests are "no claim".
    #[must_use]
    pub fn hamming(self, other: SimHash) -> Option<u32> {
        let (Some(a), Some(b)) = (self.0, other.0) else {
            return None;
        };
        Some((a ^ b).count_ones())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_body_has_no_digest() {
        assert_eq!(simhash("").0, None);
        assert_eq!(simhash(".,;:!?").0, None, "punctuation-only body");
        assert_eq!(simhash("  \t\n ").0, None, "whitespace-only body");
    }

    #[test]
    fn identical_text_hashes_identically() {
        let body = "the quick brown fox jumps over the lazy dog again and again";
        assert_eq!(simhash(body).0, simhash(body).0);
    }

    #[test]
    fn tiny_edit_stays_close() {
        let base = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu \
                    nu xi omicron pi rho sigma tau upsilon phi chi psi omega";
        let mut edited = base.replace("omega", "omegaa");
        // single tiny change on a small body
        assert_eq!(base.len(), edited.len() - 1);
        let dh = simhash(base).hamming(simhash(&edited));
        assert!(
            dh.is_some_and(|d| d <= SIMHASH_HAMMING_MAX),
            "tiny {dh:?} edit"
        );
        edited = String::new();
        let _ = edited;
    }

    #[test]
    fn different_topics_land_far() {
        let a = "quantum physics energy particles electron spin measurement \
                 laboratory experiment photon momentum wavefunction collapse \
                 bohr heisenberg schrodinger eigenvalue operator matrix";
        let b = "marinate chicken thighs soy garlic ginger sesame spring onion \
                 charcoal grill twelve minutes then rest five minutes before \
                 slicing thin serve with rice pickled cucumber kimchi side";
        let dh = simhash(a).hamming(simhash(b));
        assert!(dh.is_some_and(|d| d > 10), "far topics {dh:?}");
    }

    #[test]
    fn cjk_char_shingles_contribute() {
        // CJK body — char 4-grams; reorder-permuted text shifts shingles
        let text = "系统集成概述账号体系权限管理数据同步后台服务实现细节";
        let h = simhash(text);
        assert!(h.0.is_some());
        assert_eq!(simhash(text).0, h.0);
        // same-char but partial overlap stays close-ish; unrelated CJK far
        let other = "mongodb数据库副本分片运维监控告警日志聚合查询引擎实现";
        let dh = h.hamming(simhash(other));
        assert!(dh.is_some_and(|d| d > 6), "unrelated CJK {dh:?}");
    }

    #[test]
    fn uppercase_whitespace_normalize() {
        // enough tokens for per-bit majorities to be decisive
        let mut base = String::new();
        for token in [
            "alpha", "beta", "gamma", "delta", "epsilon", "zeta", "eta", "theta", "iota", "kappa",
            "lambda", "mu", "nu", "xi", "omicron", "pi", "rho", "sigma", "tau", "upsilon", "phi",
            "chi", "psi", "omega", "north", "south", "east", "west", "open", "close",
        ] {
            base.push_str(token);
            base.push(' ');
        }
        let pretty = base
            .split(' ')
            .filter(|t| !t.is_empty())
            .map(|t| t[..1].to_uppercase() + &t[1..])
            .collect::<Vec<_>>()
            .join("   \t");
        let a = simhash(&pretty);
        let b = simhash(base.trim_end());
        assert_eq!(a.hamming(b), Some(0), "whitespace/case normalize");
    }

    #[test]
    fn stride_sampling_is_deterministic() {
        let mut body = String::new();
        for i in 0..30_000 {
            body.push_str(&format!("w{i} "));
        }
        assert_eq!(simhash(&body).0, simhash(&body).0);
        assert!(simhash(&body).0.is_some(), "stride-digest present");
        // exceed-stride body: stable across repeated calls
        let second = format!("{body} tail-token-for-stride-boundary");
        assert_eq!(simhash(&second).0, simhash(&second).0);
    }

    #[test]
    fn hamming_of_unset_is_none() {
        assert_eq!(SimHash(None).hamming(SimHash(Some(1))), None);
        assert_eq!(SimHash(Some(1)).hamming(SimHash(None)), None);
    }
}
