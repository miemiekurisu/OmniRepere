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
/// Below this many distinct features the 64-bit majority vote is dominated
/// by hash noise; "similar" would be a claim the evidence cannot support.
/// Exact-copy detection is unaffected (it uses the content token).
const MIN_FEATURES: usize = 8;
/// Near-duplicate hamming threshold for 64-bit SimHash (~0.85+ JS
/// distance at the canonical threshold of 3).
/// Near-duplicate verdict band for the 64-bit SimHash. 6 bits ≈ 9%
/// bit-distance: measured (Python + Rust cross-check) single-word swaps
/// in 400-token docs burst up to 5 on ~1/8 of draws — 3 misses the tail,
/// 6 keeps unrelated docs out (they land ~30±10).
pub const SIMHASH_HAMMING_MAX: u32 = 6;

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

/// Splitmix64 finalizer — scrubs FNV's structured low bits (multiply
/// chain avalanche is weak for ASCII shingles sharing a word closure);
/// the bit-majority needs unbiased per-bit feature streams before being
/// trustworthy for unrelated-document separation at hamming ≤ 3.
const fn mix64(mut x: u64) -> u64 {
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

/// A feature hash handed to simhash's majority vote.
#[inline]
fn feature_hash(bytes: &[u8]) -> u64 {
    mix64(fnv1a(bytes))
}

/// Normalizes text into a feature stream: lowercase, whitespace/punct→
/// separator, CJK runs become char n-grams, other scripts become word
/// 5-grams. Bounded output; the stride kicks in above MAX_FEATURES.
pub fn shingles(body: &str) -> Vec<u64> {
    let mut features: Vec<u64> = Vec::new();
    // NOTE: deliberately keeps plain `to_lowercase` (no ps_text::fold) so
    // existing simhash fingerprints stay byte-stable across the fold
    // rollout; changing it would re-shape every stored content fingerprint.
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
    let mut word = String::new();
    // Sliding window of the trailing WORD_SHINGLE words; one new feature
    // per completed word (overlapping windows, doc §32 semantics).
    let mut window: std::collections::VecDeque<String> =
        std::collections::VecDeque::with_capacity(WORD_SHINGLE);
    // CJK adjacency: shingle char-wise across contiguous CJK+space runs
    let mut pending_cjk: Vec<char> = Vec::new();
    for ch in lower {
        if ch == ' ' {
            flush_word(&mut word, &mut window, &mut features);
            if !pending_cjk.is_empty() {
                shingle_cjk(&mut pending_cjk, &mut features);
            }
            continue;
        }
        if is_cjk(ch) {
            flush_word(&mut word, &mut window, &mut features);
            pending_cjk.push(ch);
        } else {
            if !pending_cjk.is_empty() {
                shingle_cjk(&mut pending_cjk, &mut features);
            }
            word.push(ch);
        }
    }
    flush_word(&mut word, &mut window, &mut features);
    if !pending_cjk.is_empty() {
        shingle_cjk(&mut pending_cjk, &mut features);
    }
    features
}

/// Unicode punctuation is a separator, not a word character. Subtitles are
/// dense with ellipses (`…`, U+2026) and CJK/fullwidth punctuation; leaving
/// them in the word stream turns every line into repeated `…` shingles, and
/// that shared filler dominates the SimHash bit vote (unrelated subtitle
/// files then land at distance 0).
fn is_punct(c: char) -> bool {
    c.is_ascii_punctuation()
        || matches!(
            c,
            '\u{00B7}'
                | '\u{2010}'..='\u{2027}'
                | '\u{2030}'..='\u{205E}'
                | '\u{3001}'..='\u{3003}'
                | '\u{3008}'..='\u{3011}'
                | '\u{3014}'..='\u{301F}'
                | '\u{30FB}'
                | '\u{FE10}'..='\u{FE19}'
                | '\u{FE30}'..='\u{FE4F}'
                | '\u{FE50}'..='\u{FE6F}'
                | '\u{FF01}'..='\u{FF0F}'
                | '\u{FF1A}'..='\u{FF20}'
                | '\u{FF3B}'..='\u{FF40}'
                | '\u{FF5B}'..='\u{FF65}'
        )
}

/// Sliding-word 5-gram: commit a finished word into the ring; each full
/// ring emits one overlapping-shingle feature of "$w1 $w2 $w3 $w4 $w5".
fn flush_word(
    word: &mut String,
    window: &mut std::collections::VecDeque<String>,
    features: &mut Vec<u64>,
) {
    if word.is_empty() {
        return;
    }
    // A token with no letter/digit/CJK carries no lexical evidence. Emoji,
    // math symbols and residual marks would otherwise become shingle words.
    if !word.chars().any(|c| c.is_alphanumeric() || is_cjk(c)) {
        word.clear();
        return;
    }
    if window.len() == WORD_SHINGLE {
        window.pop_front();
    }
    window.push_back(std::mem::take(word));
    if window.len() == WORD_SHINGLE {
        let mut joined = String::with_capacity(WORD_SHINGLE * 8);
        for (i, part) in window.iter().enumerate() {
            if i > 0 {
                joined.push(' ');
            }
            joined.push_str(part);
        }
        features.push(feature_hash(joined.as_bytes()));
    }
}

fn shingle_cjk(run: &mut Vec<char>, features: &mut Vec<u64>) {
    if CJK_SHINGLE <= run.len() {
        for start in 0..=(run.len() - CJK_SHINGLE) {
            let slice: String = run[start..start + CJK_SHINGLE].iter().collect();
            features.push(feature_hash(slice.as_bytes()));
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
    let features = bounded_features(body);
    if features.len() < MIN_FEATURES {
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

/// Normalizes, deduplicates and bounds the feature stream. Duplicate shingles
/// are the same evidence; counting them again lets a repeated filler token
/// outvote the actual content. Sorting first also makes the stride sample
/// deterministic over the feature set rather than over document position.
fn bounded_features(body: &str) -> Vec<u64> {
    let mut features = shingles(body);
    features.sort_unstable();
    features.dedup();
    if features.len() > MAX_FEATURES {
        let stride = features.len().div_ceil(MAX_FEATURES);
        features = features
            .into_iter()
            .step_by(stride)
            .take(MAX_FEATURES)
            .collect();
    }
    features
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
    fn dbg_shingle_scratch() {
        let a = shingles("alpha beta gamma delta epsilon");
        let b = shingles("ALPHA BETA GAMMA DELTA EPSILON");
        eprintln!("DBG s1 {a:?}");
        eprintln!("DBG s2 {b:?}");
        assert_eq!(a, b);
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
        let edited = base.replace("omega", "omegaa");
        // single tiny change on a small body
        assert_eq!(base.len(), edited.len() - 1);
        let dh = simhash(base).hamming(simhash(&edited));
        assert!(
            dh.is_some_and(|d| d <= SIMHASH_HAMMING_MAX),
            "tiny {dh:?} edit"
        );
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

    /// Batch 2F corpus gate: synthetic doc families prove the simhash
    /// contract statistically (deterministic pseudo-random word pool, no
    /// fixtures) — close-edit variants land at hamming ≤ 3 (recall) while
    /// disjoint families stay above the threshold (precision floor).
    #[test]
    fn simhash_corpus_precision_recall_gate() {
        const WORD_POOL: &str = concat!(
            "time center research measure flow unit life power system ",
            "value window memory stream record number source event piece ",
            "level order result group range index brief kind image truth ",
            "layer agent craft sound floor"
        );
        let pool: Vec<&str> = WORD_POOL.split_whitespace().collect();

        // Deterministic PRNG per family id so reruns keep corpus stable.
        let splitmix = |mut state: u64| -> u64 {
            state = state
                .wrapping_add(0x9e3779b97f4a7c15)
                .wrapping_mul(0xbf58476d1ce4e5b9);
            let mut z = state;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
            z ^ (z >> 31)
        };

        const FAMILIES: usize = 12;
        const VARIANTS: usize = 5;
        const UNRELATED: usize = 60;

        // Chained random walk (a naive (a + k·t) % pool walk is a
        // fixed-period word cycle — a corpus bug, not an algo insight).
        let walk_body = |seed: u64, tokens: usize| -> String {
            let mut state = seed;
            let mut body = String::with_capacity(4096);
            for _ in 0..tokens {
                state = splitmix(state);
                body.push_str(pool[(state as usize) % pool.len()]);
                body.push(' ');
            }
            body
        };
        let family_body = |seed: u64| -> String { walk_body(seed, 400) };

        // Variant classes stay inside the near-duplicate envelope the
        // threshold was designed for (2B/2F design): whitespace noise,
        // single-word swap, ≤5% tail append, doubled spaces. Heavy
        // reorder/clause-drop sits with MinHash/LSH (post-phase scope).
        let variant_body = |seed: u64, base: &str, v: usize| -> String {
            let words: Vec<&str> = base.split_whitespace().collect();
            match v {
                0 => format!("{base}\t"),
                1 => {
                    let mut copy = words.clone();
                    let at = (splitmix(seed.wrapping_add(11)) as usize) % copy.len().max(1);
                    copy[at] = pool[0];
                    copy.join(" ")
                }
                2 => words.join("  "),
                3 => {
                    let extra: usize = words.len() / 20 + 1;
                    let mut tail = String::with_capacity(base.len() / 20 + 16);
                    for i in 0..extra {
                        tail.push_str(
                            pool[(splitmix(seed.wrapping_add(101) + i as u64) as usize)
                                % pool.len()],
                        );
                        tail.push(' ');
                    }
                    format!("{base}{tail}")
                }
                VARIANTS => String::new(),
                _ => format!("{base} v{v}"),
            }
        };

        let mut hits_variant = 0u32;
        let mut total_variant = 0u32;
        let mut unrelated_min = u32::MAX; // dyn invariant maintained upstream
        let mut unrelated_pairs = 0u32;
        let anchor_a = simhash(&family_body(0xabc1_0000));
        for fam in 0..FAMILIES {
            let seed = 0xabc1_0000 + (fam as u64).wrapping_mul(0x517c_c1b7);
            let base = family_body(seed);
            let base_hash = simhash(&base);
            for v in 0..=VARIANTS {
                let variant = variant_body(seed.wrapping_add(v as u64), &base, v);
                let var_hash = simhash(&variant);
                if let Some(dist) = base_hash.hamming(var_hash) {
                    total_variant += 1;
                    if dist <= SIMHASH_HAMMING_MAX {
                        hits_variant += 1;
                    }
                } else {
                    assert_eq!(v, VARIANTS, "only the empty-body probe may carry no digest");
                }
            }
            assert!(base_hash.0.is_some(), "family {fam} must fingerprint");
        }
        let recall = f64::from(hits_variant) / f64::from(total_variant);
        assert!(
            recall >= 0.9,
            "variant recall {recall} below the 2F gate (close-edit family stats)"
        );

        // Disjoint families must not pair up at our threshold; sized at
        // doc-realistic lengths (notes/novel pages, not toy stubs) so the
        // bit-population noise matches production behaviour.
        let long_body = |seed: u64| -> String { walk_body(seed, 2000) };

        for i in 0..UNRELATED {
            let a = simhash(&long_body(0x7777_0000 + (i as u64)));
            let b = simhash(&long_body(0x9999_0000 + (i as u64)));

            if let Some(dist) = a.hamming(b) {
                unrelated_pairs += 1;
                unrelated_min = unrelated_min.min(dist);
            }
        }
        let _ = family_body(0x8_0000_0000);
        assert!(unrelated_pairs > 0, "corpus must produce comparable pairs");
        assert!(
            unrelated_min > SIMHASH_HAMMING_MAX,
            "unrelated pair hamming {unrelated_min} must exceed threshold"
        );
        let _ = anchor_a;
    }

    #[test]
    fn is_cjk_accepts_every_supported_block_and_rejects_neighbours() {
        // Every block boundary: first and last scalar are in, outside is out.
        let cases = [
            ('\u{3400}', true),
            ('\u{4DBF}', true),
            ('\u{4DC0}', false),
            ('\u{33FF}', false),
            ('\u{4E00}', true),
            ('\u{9FFF}', true),
            ('\u{A000}', false),
            ('\u{9FFE}', true),
            ('\u{F8FF}', false),
            ('\u{F900}', true),
            ('\u{FAFF}', true),
            ('\u{FB00}', false),
            ('\u{303F}', false),
            ('\u{3040}', true),
            ('\u{30FF}', true),
            ('\u{3100}', false),
            ('a', false),
            ('中', true),
            ('\u{0}', false),
        ];
        for (scalar, expected) in cases {
            assert_eq!(is_cjk(scalar), expected, "U+{:04X}", u32::from(scalar));
        }
    }

    #[test]
    fn ellipsis_is_a_separator_not_a_word() {
        assert_eq!(simhash("……").0, None);
        assert_eq!(simhash("皇上……").0, None, "two CJK chars cannot shingle");
        assert_eq!(simhash("…… 皇上 ……").0, None);
        assert_eq!(simhash("皇上……皇上……皇上……皇上……").0, None);
    }

    #[test]
    fn ellipsis_dense_unrelated_subtitles_stay_far() {
        let palace = "皇上… 皇上… 你不能这样… 来人啊… 把他带下去… \
                      今天宫里很热闹… 大家都来看灯… 晚上还有戏班… 我们一起去… \
                      这道菜太咸了… 换一道… 朕要出宫… 谁也不许拦着…";
        let garage = "发动机… 温度太高了… 先检查冷却液… 再把风扇拆下来… \
                      螺栓要按对角顺序拧紧… 最后接上诊断仪… 读一下故障码… \
                      如果还是报警… 检查水温传感器… 再路试一圈… 回来复检…";
        let dh = simhash(palace).hamming(simhash(garage));
        assert!(
            dh.is_some_and(|d| d > SIMHASH_HAMMING_MAX),
            "ellipsis-dense subtitles must not collapse: {dh:?}"
        );
    }

    #[test]
    fn bounded_features_dedup_and_minimum() {
        // A repeated CJK 4-gram is one feature, not 64 weighted votes.
        let repeated = "春夏秋冬…".repeat(64);
        assert_eq!(bounded_features(&repeated).len(), 1);
        assert_eq!(simhash(&repeated).0, None);

        // 11 distinct words -> 7 word 5-grams; 12 -> 8 (MIN_FEATURES edge).
        let seven = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda";
        let eight = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu";
        assert_eq!(bounded_features(seven).len(), 7);
        assert_eq!(bounded_features(eight).len(), 8);
        assert_eq!(simhash(seven).0, None);
        assert!(simhash(eight).0.is_some());
    }

    #[test]
    fn punctuation_ranges_cover_cjk_and_fullwidth_marks() {
        for c in [
            '…', '，', '。', '、', '！', '？', '；', '：', '“', '”', '（', '）', '《', '》', '·',
            '・', '！',
        ] {
            assert!(is_punct(c), "U+{:04X} must be punctuation", u32::from(c));
        }
        assert!(!is_punct('中'));
        assert!(!is_punct('a'));
        assert!(!is_punct('1'));
    }
}
