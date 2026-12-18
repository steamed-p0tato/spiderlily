//! Normalizer: lowercase, punctuation cleanup, contraction/slang expansion,
//! and conservative 1-edit typo tolerance.
//!
//! The typo pass is deliberately conservative (mirroring PyBot's
//! `normalize.py` principle that a wrong fix is worse than no fix): a token
//! is only corrected when exactly one word in the known trigger vocabulary
//! is one edit away. Ambiguous tokens are left as typed and recorded in
//! [`Normalized::fixes`] never — only applied corrections are recorded.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

/// One normalized line.
#[derive(Debug, Clone, PartialEq)]
pub struct Normalized {
    /// Normalized text: tokens joined by single spaces.
    pub text: String,
    /// Normalized tokens, in order.
    pub tokens: Vec<String>,
    /// Typo corrections applied, as `(typed, corrected)` pairs.
    pub fixes: Vec<(String, String)>,
}

/// Neighbor co-occurrence pairs from the pack's own term groups, symmetric
/// ((a,b) and (b,a) both present). Powers the context-aware ambiguity
/// tiebreak in [`TypoIndex::correct_ctx`].
pub type Cooc = HashSet<(Box<str>, Box<str>)>;

/// SymSpell-style 1-delete index over the trigger vocabulary.
///
/// Maps every 1-character deletion of every vocabulary word to those
/// words. A typo lookup only generates the token's own deletions (~len
/// hash lookups) instead of scanning the whole vocabulary — at full-pack
/// scale (14,986 words) that replaces a ~470µs/token scan with O(1)-ish
/// lookups. Candidates from the index are still verified with an exact
/// 1-edit check, and correction stays conservative: exactly one vocabulary
/// word one edit away, or nothing.
/// [`serde`] support is for the compiled `.lily` pack format only.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TypoIndex {
    /// Vocabulary words by index (deduplicated).
    words: Vec<String>,
    /// Word -> index, for exact-vocabulary checks and deletion lookups.
    word_index: HashMap<String, u32>,
    /// 1-delete variant -> indices of words that delete to it. Values are
    /// `u32` indices (not cloned strings) to keep the index lean: at
    /// full-pack scale the naive `String -> Vec<String>` version cost
    /// ~35 MB RSS and ~100 ms of startup in Phase 3.6 measurements.
    deletes: HashMap<Box<str>, Vec<u32>>,
}

impl TypoIndex {
    pub fn new<'a>(vocab: impl IntoIterator<Item = &'a str>) -> Self {
        let mut words: Vec<String> = Vec::new();
        let mut word_index: HashMap<String, u32> = HashMap::new();
        for word in vocab {
            if !word_index.contains_key(word) {
                word_index.insert(word.to_string(), words.len() as u32);
                words.push(word.to_string());
            }
        }
        let mut deletes: HashMap<Box<str>, Vec<u32>> = HashMap::new();
        for (idx, word) in words.iter().enumerate() {
            for variant in delete_variants(word) {
                deletes.entry(variant.into_boxed_str()).or_default().push(idx as u32);
            }
        }
        TypoIndex { words, word_index, deletes }
    }

    pub fn vocab_len(&self) -> usize {
        self.words.len()
    }

    /// Conservative correction: `Some(word)` only when the token is at least
    /// 3 chars, carries at least one letter (pure digits are never touched:
    /// order ids and amounts must survive), is not already in the vocabulary,
    /// and exactly one vocabulary word is one edit away.
    pub fn correct(&self, token: &str) -> Option<String> {
        self.correct_ctx(token, None, None, &HashSet::new(), &HashSet::new())
    }

    /// [`correct`](Self::correct) with neighbor context and a support gate:
    /// when several words are one edit away and no insertion tiebreak
    /// decides, a candidate that co-occurs (inside the pack's own term
    /// groups) with the previous or next token wins — but only if exactly one
    /// candidate does. `support` lists the vocabulary words the pack itself
    /// vouches for (multi-word context or >=2 rules); when it is non-empty,
    /// lone keywords (mined misspellings like "nneed") are never correction
    /// targets — that inversion turned correct words into misspellings and
    /// safe abstains into wrong answers (issue #12).
    pub fn correct_ctx(
        &self,
        token: &str,
        prev: Option<&str>,
        next: Option<&str>,
        cooc: &HashSet<(Box<str>, Box<str>)>,
        support: &HashSet<Box<str>>,
    ) -> Option<String> {
        if token.len() < 3
            || !token.chars().any(|c| c.is_ascii_alphabetic())
            || self.word_index.contains_key(token)
        {
            return None;
        }
        let mut candidates: HashSet<u32> = HashSet::new();
        // Vocabulary words one deletion away from the token (insertion typo).
        if let Some(idxs) = self.deletes.get(token) {
            candidates.extend(idxs.iter().copied());
        }
        // Shared 1-delete variants (substitution/transposition typos) and
        // the token's deletions that are themselves vocabulary words
        // (deletion typos).
        for variant in delete_variants(token) {
            if let Some(&idx) = self.word_index.get(variant.as_str()) {
                candidates.insert(idx);
            }
            if let Some(idxs) = self.deletes.get(variant.as_str()) {
                candidates.extend(idxs.iter().copied());
            }
        }
        let mut matched: Vec<&str> = candidates
            .into_iter()
            .map(|i| self.words[i as usize].as_str())
            .filter(|w| is_one_edit(token, w))
            .collect();
        matched.sort_unstable();
        matched.dedup();
        // Support gate (issue #12): a word the pack itself vouches for — it
        // lives in a multi-word group/phrase, or >=2 rules declare it — is a
        // trustworthy correction target. A LONE keyword (a mined misspelling
        // like "nneed") is not: correcting "need" into it inverts the truth
        // and turns a safe abstain into a wrong answer. Empty support = a
        // pack with no such structure at all: gate off, legacy behavior.
        if !support.is_empty() {
            matched.retain(|w| support.contains(*w));
            if matched.is_empty() {
                return None;
            }
        }
        // Ambiguity tiebreak: dropped letters are the dominant typo class in
        // real traffic ("opn"->"open", "kee"->"keen"). When several words are
        // one edit away and exactly ONE is a pure one-letter insertion over
        // the token, take it; otherwise stay conservative and refuse.
        if matched.len() > 1 {
            let insertions: Vec<&str> = matched
                .iter()
                .copied()
                .filter(|w| {
                    w.chars().count() == token.chars().count() + 1
                        && delete_variants(w).iter().any(|d| d == token)
                })
                .collect();
            if insertions.len() == 1 {
                matched = insertions;
            }
        }
        // Context tiebreak: a true ambiguity ("kee" between "keen" and
        // "keep") is decided by the neighbors — the candidate that the pack
        // itself pairs with the previous or next token wins, if only one does.
        if matched.len() > 1 && (prev.is_some() || next.is_some()) {
            let ctx: Vec<&str> = matched
                .iter()
                .copied()
                .filter(|w| {
                    [prev, next].iter().flatten().any(|n| {
                        cooc.contains(&(
                            w.to_string().into_boxed_str(),
                            n.to_string().into_boxed_str(),
                        ))
                    })
                })
                .collect();
            if ctx.len() == 1 {
                matched = ctx;
            }
        }
        if matched.len() == 1 {
            let w = matched[0];
            // Substitution refusal: a correction is for letter-count
            // accidents (dropped/added letters) and adjacent transpositions.
            // A wrong-letter guess is the weakest evidence class — it is
            // where correct-word inversions live ("same" -> "name"
            // disqualified the right rule on gtm order-43 via an avoid-list
            // hit) — so it fires ONLY with contextual backing: a neighbor
            // token that the pack itself pairs with the candidate. A pack
            // with no co-structure (empty cooc) keeps legacy behavior, same
            // as an empty support set.
            if is_substitution(token, w)
                && !cooc.is_empty()
                && ![prev, next]
                    .iter()
                    .flatten()
                    .any(|n| cooc.contains(&(w.to_string().into_boxed_str(), n.to_string().into_boxed_str())))
            {
                return None;
            }
            // 3-char tokens only correct on a dropped-letter insertion
            // ("opn" -> "open"); a substitution or transposition at this
            // length is too collision-prone ("cat" must never become "bat").
            if token.chars().count() == 3
                && !(w.chars().count() == 4 && delete_variants(w).iter().any(|d| d == token))
            {
                return None;
            }
            Some(w.to_string())
        } else {
            None
        }
    }

    /// Split a concatenated token (a dropped space or hyphen inside a name:
    /// "oddsapi", "valodata") into two vocabulary words. Conservative: the
    /// token must be at least 6 chars and not itself a vocabulary word, every
    /// split must yield halves of at least 3 chars, both halves must be
    /// vocabulary words, and exactly one such split may exist.
    pub fn split(&self, token: &str) -> Option<(String, String)> {
        let chars: Vec<char> = token.chars().collect();
        if chars.len() < 6 || self.word_index.contains_key(token) {
            return None;
        }
        let mut found: Option<(String, String)> = None;
        for cut in 3..=chars.len() - 3 {
            let a: String = chars[..cut].iter().collect();
            let b: String = chars[cut..].iter().collect();
            if self.word_index.contains_key(&a) && self.word_index.contains_key(&b) {
                if found.is_some() {
                    return None;
                }
                found = Some((a, b));
            }
        }
        found
    }
}

fn delete_variants(word: &str) -> Vec<String> {
    let chars: Vec<char> = word.chars().collect();
    let mut out = Vec::with_capacity(chars.len());
    for i in 0..chars.len() {
        let mut variant: String = chars[..i].iter().collect();
        variant.extend(&chars[i + 1..]);
        out.push(variant);
    }
    out
}

/// Normalize `input` against the known trigger vocabulary `vocab`
/// (already-normalized trigger words; used only for typo tolerance).
/// Builds a throwaway [`TypoIndex`] — hot paths should use
/// [`normalize_with_index`] with a prebuilt index.
pub fn normalize(input: &str, vocab: &HashSet<String>) -> Normalized {
    let index = TypoIndex::new(vocab.iter().map(String::as_str));
    normalize_with_index(input, &index)
}

/// Normalize `input` using a prebuilt [`TypoIndex`].
pub fn normalize_with_index(input: &str, index: &TypoIndex) -> Normalized {
    let basic = normalize_basic(input);
    let mut tokens = Vec::with_capacity(basic.len());
    let mut fixes = Vec::new();
    for token in basic {
        match index.correct(&token) {
            Some(corrected) => {
                fixes.push((token, corrected.clone()));
                tokens.push(corrected);
            }
            None => match index.split(&token) {
                Some((a, b)) => {
                    fixes.push((token, format!("{a} {b}")));
                    tokens.push(a);
                    tokens.push(b);
                }
                None => tokens.push(token),
            },
        }
    }
    let text = tokens.join(" ");
    Normalized { text, tokens, fixes }
}

/// [`normalize_with_index`] with a neighbor co-occurrence map for the
/// context-aware ambiguity tiebreak (see [`TypoIndex::correct_ctx`]) and a
/// support set gating which vocabulary words may be correction targets.
pub fn normalize_with_context(
    input: &str,
    index: &TypoIndex,
    cooc: &HashSet<(Box<str>, Box<str>)>,
    support: &HashSet<Box<str>>,
) -> Normalized {
    let basic = normalize_basic(input);
    let mut tokens: Vec<String> = Vec::with_capacity(basic.len());
    let mut fixes: Vec<(String, String)> = Vec::new();
    for (i, token) in basic.iter().enumerate() {
        let prev = if i > 0 { Some(basic[i - 1].as_str()) } else { None };
        let next = basic.get(i + 1).map(|s| s.as_str());
        match index.correct_ctx(token, prev, next, cooc, support) {
            Some(corrected) => {
                fixes.push((token.clone(), corrected.clone()));
                tokens.push(corrected);
            }
            None => match index.split(token) {
                Some((a, b)) => {
                    fixes.push((token.clone(), format!("{a} {b}")));
                    tokens.push(a);
                    tokens.push(b);
                }
                None => tokens.push(token.clone()),
            },
        }
    }
    let text = tokens.join(" ");
    Normalized { text, tokens, fixes }
}

/// Normalization without typo tolerance: lowercase, unaccent, punctuation
/// cleanup/tokenization, contraction + slang expansion. Used for trigger
/// compilation (so triggers and inputs always meet in the same space) as
/// well as as the first stage of [`normalize`].
pub fn normalize_basic(input: &str) -> Vec<String> {
    let lowered = strip_accents(&input.to_lowercase());
    let raw_tokens = tokenize(&lowered);
    let mut out = Vec::with_capacity(raw_tokens.len());
    for token in raw_tokens {
        out.extend(expand_token(&token));
    }
    out
}

/// Convenience: [`normalize_basic`] joined back into one line.
pub fn normalize_line(input: &str) -> String {
    normalize_basic(input).join(" ")
}

/// Normalize one trigger term (keyword/phrase/avoid/all_of term) to a
/// single-spaced normalized string. Fast path for the overwhelmingly
/// common already-plain case (`[a-z0-9 ']` words needing no slang or
/// contraction expansion): one allocation instead of the full
/// lowercase/tokenize/expand pipeline. Anything else falls back to
/// [`normalize_basic`], so semantics are identical either way.
pub fn normalize_term(term: &str) -> String {
    let plain = term.is_ascii()
        && term.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b' ' || b == b'\'');
    if plain {
        let tokens: Vec<&str> = term.split_whitespace().collect();
        if tokens.iter().all(|t| slang_expansion(t).is_none()) {
            return tokens.join(" ");
        }
    }
    normalize_basic(term).join(" ")
}

fn strip_accents(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' => 'a',
            'è' | 'é' | 'ê' | 'ë' | 'ē' => 'e',
            'ì' | 'í' | 'î' | 'ï' | 'ī' => 'i',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ō' => 'o',
            'ù' | 'ú' | 'û' | 'ü' | 'ū' => 'u',
            'ý' | 'ÿ' => 'y',
            'ñ' => 'n',
            'ç' => 'c',
            'ß' => 's',
            other => other,
        })
        .collect()
}

/// Split into word-ish tokens. Keeps intra-token apostrophes ("don't"),
/// decimal/thousands separators between digits ("1.5", "1,500"), and a
/// trailing "%" on numbers. Everything else is a delimiter.
fn tokenize(s: &str) -> Vec<String> {
    let chars: Vec<char> = s.chars().collect();
    let mut tokens = Vec::new();
    let mut cur = String::new();
    for (i, &c) in chars.iter().enumerate() {
        let next_is_digit = chars.get(i + 1).is_some_and(|n| n.is_alphanumeric());
        let keep = if c.is_alphanumeric() {
            true
        } else if c == '\'' {
            !cur.is_empty() && next_is_digit
        } else if c == '.' || c == ',' {
            cur.chars().last().is_some_and(|p| p.is_ascii_digit()) && next_is_digit
        } else if c == '%' {
            !cur.is_empty()
        } else {
            false
        };
        if keep {
            cur.push(c);
        } else if !cur.is_empty() {
            tokens.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    tokens
}

/// Contraction / slang expansion table: `Some(words)` if the token expands.
fn slang_expansion(token: &str) -> Option<&'static [&'static str]> {
    Some(match token {
        "i'm" | "im" => &["i", "am"],
        "you're" | "youre" => &["you", "are"],
        "we're" => &["we", "are"],
        "it's" | "its" => &["it", "is"],
        "what's" | "whats" => &["what", "is"],
        "don't" | "dont" => &["do", "not"],
        "can't" | "cant" | "cannot" => &["can", "not"],
        "won't" | "wont" => &["will", "not"],
        "didn't" | "didnt" => &["did", "not"],
        "isn't" | "isnt" => &["is", "not"],
        "aren't" | "arent" => &["are", "not"],
        "haven't" | "havent" => &["have", "not"],
        "i've" | "ive" => &["i", "have"],
        "u" => &["you"],
        "ur" => &["your"],
        "pls" | "plz" => &["please"],
        "thx" => &["thanks"],
        "wanna" => &["want", "to"],
        "gonna" => &["going", "to"],
        "gotta" => &["have", "to"],
        "idk" => &["i", "do", "not", "know"],
        "btw" => &["by", "the", "way"],
        "omg" => &["oh", "my", "god"],
        _ => return None,
    })
}

/// Contraction / slang expansion for one token.
fn expand_token(token: &str) -> Vec<String> {
    match slang_expansion(token) {
        Some(words) => words.iter().map(|w| w.to_string()).collect(),
        None => vec![token.to_string()],
    }
}

/// True when `a` becomes `b` by replacing exactly one character (same
/// length, one differing position, NOT an adjacent transposition). These are
/// refused as typo corrections: a wrong-letter guess is where correct-word
/// inversions live ("same" -> "name").
fn is_substitution(a: &str, b: &str) -> bool {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    a.len() == b.len()
        && a.iter().zip(b.iter()).filter(|(x, y)| x != y).count() == 1
}

/// True if `a` becomes `b` with one insertion, deletion, substitution,
/// or adjacent transposition. Allocation-free on ASCII (the common case);
/// falls back to char vectors for non-ASCII.
fn is_one_edit(a: &str, b: &str) -> bool {
    if a.is_ascii() && b.is_ascii() {
        return is_one_edit_bytes(a.as_bytes(), b.as_bytes());
    }
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    if a == b {
        return false;
    }
    match a.len().abs_diff(b.len()) {
        0 => {
            let diffs: Vec<usize> = (0..a.len()).filter(|&i| a[i] != b[i]).collect();
            match diffs.len() {
                1 => true,
                2 => {
                    let (i, j) = (diffs[0], diffs[1]);
                    j == i + 1 && a[i] == b[j] && a[j] == b[i]
                }
                _ => false,
            }
        }
        1 => is_one_edit_seq(&a, &b),
        _ => false,
    }
}

fn is_one_edit_bytes(a: &[u8], b: &[u8]) -> bool {
    if a == b {
        return false;
    }
    match a.len().abs_diff(b.len()) {
        0 => {
            let (mut first, mut second) = (usize::MAX, usize::MAX);
            for i in 0..a.len() {
                if a[i] != b[i] {
                    if first == usize::MAX {
                        first = i;
                    } else if second == usize::MAX {
                        second = i;
                    } else {
                        return false;
                    }
                }
            }
            if second == usize::MAX {
                first != usize::MAX // exactly one substitution
            } else {
                second == first + 1 && a[first] == b[second] && a[second] == b[first]
            }
        }
        1 => is_one_edit_seq(a, b),
        _ => false,
    }
}

/// One insertion/deletion between equal-ish sequences (generic over bytes/chars).
fn is_one_edit_seq<T: PartialEq>(a: &[T], b: &[T]) -> bool {
    let (long, short) = if a.len() > b.len() { (a, b) } else { (b, a) };
    let (mut i, mut j, mut skipped) = (0, 0, false);
    while i < long.len() && j < short.len() {
        if long[i] == short[j] {
            i += 1;
            j += 1;
        } else if !skipped {
            skipped = true;
            i += 1;
        } else {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vocab(words: &[&str]) -> HashSet<String> {
        words.iter().map(|w| w.to_string()).collect()
    }

    #[test]
    fn lowercase_punctuation_and_spacing() {
        let n = normalize("  Hello, WORLD!!  ", &HashSet::new());
        assert_eq!(n.text, "hello world");
        assert_eq!(n.tokens, vec!["hello", "world"]);
    }

    #[test]
    fn contractions_and_slang_expand() {
        let empty = HashSet::new();
        assert_eq!(normalize("I don't wanna go", &empty).text, "i do not want to go");
        assert_eq!(normalize("cant breathe!!", &empty).text, "can not breathe");
        assert_eq!(normalize("whats ur name", &empty).text, "what is your name");
        assert_eq!(normalize("im sam", &empty).text, "i am sam");
    }

    #[test]
    fn numbers_stay_single_tokens() {
        let n = normalize("my budget is 1,500.50$", &HashSet::new());
        assert!(n.tokens.contains(&"1,500.50".to_string()), "tokens: {:?}", n.tokens);
    }

    #[test]
    fn unambiguous_typo_is_corrected_and_recorded() {
        let n = normalize("helo there", &vocab(&["hello", "hey"]));
        assert_eq!(n.tokens[0], "hello");
        assert_eq!(n.fixes, vec![("helo".to_string(), "hello".to_string())]);
    }

    #[test]
    fn ambiguous_typo_is_left_alone() {
        // "plane" is one edit from both "planet" and "planel".
        let n = normalize("plane", &vocab(&["planet", "planel"]));
        assert_eq!(n.text, "plane");
        assert!(n.fixes.is_empty());
    }

    #[test]
    fn short_and_known_tokens_are_never_corrected() {
        let n = normalize("hi cat", &vocab(&["hi", "dog", "bat"]));
        assert_eq!(n.text, "hi cat");
        assert!(n.fixes.is_empty());
    }

    #[test]
    fn transposition_counts_as_one_edit() {
        let n = normalize("hte rice", &vocab(&["the", "rice"]));
        // "hte" is 3 chars, below the correction floor: left alone.
        assert_eq!(n.tokens[0], "hte");
        let n = normalize("hlelo", &vocab(&["hello"]));
        assert_eq!(n.tokens[0], "hello");
    }

    #[test]
    fn typo_index_covers_each_edit_kind() {
        let index = TypoIndex::new(["hello", "planet", "radiator"].iter().copied());
        assert_eq!(index.correct("helo"), Some("hello".to_string())); // deletion
        assert_eq!(index.correct("hxllo"), Some("hello".to_string())); // substitution
        assert_eq!(index.correct("helllo"), Some("hello".to_string())); // insertion
        assert_eq!(index.correct("radiatior"), Some("radiator".to_string())); // transposition
        assert_eq!(index.correct("planet"), None, "known words are never 'corrected'");
        assert_eq!(index.correct("flurbozanzibar"), None, "gibberish stays gibberish");
        assert_eq!(index.correct("hi"), None, "below the length floor");
    }

    #[test]
    fn typo_index_gibberish_batch_is_uncorrected() {
        // The Phase 3.5 probe tokens: none should map onto a real vocab.
        let index = TypoIndex::new(["hello", "planet", "radiator", "cooking", "budget"].iter().copied());
        for tok in ["flurbozanzibar", "quixoticjamboree", "wobblefratz", "snizzlequaf"] {
            assert_eq!(index.correct(tok), None, "{tok}");
        }
    }

    // ---- typo v2: alphanumeric correction + compound splits ----
    // Failure classes from packs/api-registry/rust-eval-report.json (top_failing_cases):
    // "bng2ltlong" (digit blocks the old all-alphabetic gate), "oddsapi"/"valodata"
    // (concatenated names need a split, not an edit), "opn" (3 chars, under the old gate).

    #[test]
    fn corrects_alphanumeric_api_name() {
        let idx = TypoIndex::new(["bng2latlong", "api", "key"]);
        assert_eq!(idx.correct("bng2ltlong").as_deref(), Some("bng2latlong"));
    }

    #[test]
    fn three_char_token_corrects_when_unique() {
        let idx = TypoIndex::new(["open", "fmi", "data"]);
        assert_eq!(idx.correct("opn").as_deref(), Some("open"));
    }

    #[test]
    fn pure_digits_are_never_corrected() {
        // order ids and amounts must survive normalization untouched.
        let idx = TypoIndex::new(["1235"]);
        assert_eq!(idx.correct("1234"), None);
        assert_eq!(idx.correct("12a4"), None); // digits dominate: no letters -> refuse
    }

    #[test]
    fn ambiguity_prefers_the_unique_dropped_letter_fix() {
        // "opn" is one edit from both "open" (insertion) and "ops"
        // (substitution): the dropped-letter reading wins.
        let idx = TypoIndex::new(["open", "ops", "fmi", "data"]);
        assert_eq!(idx.correct("opn").as_deref(), Some("open"));
        let idx2 = TypoIndex::new(["keen", "key", "io"]);
        assert_eq!(idx2.correct("kee").as_deref(), Some("keen"));
        // two same-kind candidates still refuse
        let idx3 = TypoIndex::new(["bat", "bad"]);
        assert_eq!(idx3.correct("cat"), None);
    }

    // ---- context-aware tiebreak: neighbor tokens that co-occur with a
    // candidate inside the pack's own term groups decide true ambiguities.
    // The kee/keen/keep case: only the NEIGHBOR ("io") knows the answer.

    fn pairs(pairs: &[(&str, &str)]) -> HashSet<(Box<str>, Box<str>)> {
        let mut s = HashSet::new();
        for (a, b) in pairs {
            s.insert((a.to_string().into_boxed_str(), b.to_string().into_boxed_str()));
            s.insert((b.to_string().into_boxed_str(), a.to_string().into_boxed_str()));
        }
        s
    }

    #[test]
    fn context_pick_decides_a_true_ambiguity() {
        let idx = TypoIndex::new(["keen", "keep", "io"]);
        // both "keen" and "keep" are one insertion away from "kee": refuse alone
        assert_eq!(idx.correct("kee"), None);
        // "keen" co-occurs with the next token "io" -> keen wins
        let cooc = pairs(&[("keen", "io")]);
        assert_eq!(
            idx.correct_ctx("kee", None, Some("io"), &cooc, &HashSet::new()).as_deref(),
            Some("keen")
        );
        // a pack where "keep" is the one that lives next to "io" flips the pick
        let cooc2 = pairs(&[("keep", "io")]);
        assert_eq!(
            idx.correct_ctx("kee", None, Some("io"), &cooc2, &HashSet::new()).as_deref(),
            Some("keep")
        );
        // previous token works too
        let cooc3 = pairs(&[("keen", "io")]);
        assert_eq!(
            idx.correct_ctx("kee", Some("io"), None, &cooc3, &HashSet::new()).as_deref(),
            Some("keen")
        );
    }

    #[test]
    fn context_refuses_when_it_cannot_decide() {
        let idx = TypoIndex::new(["keen", "keep", "io", "calm"]);
        // no co-occurrence with the neighbor: refusal stands
        let cooc = pairs(&[("keen", "io")]);
        assert_eq!(idx.correct_ctx("kee", None, Some("calm"), &cooc, &HashSet::new()), None);
        // BOTH candidates co-occur with neighbors: still refuse
        let both = pairs(&[("keen", "io"), ("keep", "calm")]);
        assert_eq!(idx.correct_ctx("kee", Some("calm"), Some("io"), &both, &HashSet::new()), None);
        // unique candidates ignore context entirely
        let idx2 = TypoIndex::new(["hello", "world"]);
        assert_eq!(idx2.correct_ctx("helo", None, None, &cooc, &HashSet::new()).as_deref(), Some("hello"));
    }

    #[test]
    fn normalize_with_context_keeps_the_pipeline_shape() {
        let idx = TypoIndex::new(["keen", "keep", "io", "api", "key"]);
        let cooc = pairs(&[("keen", "io")]);
        let n = normalize_with_context("does kee io need an api key", &idx, &cooc, &HashSet::new());
        assert!(n.tokens.contains(&"keen".to_string()), "{:?}", n.tokens);
        assert!(n.fixes.iter().any(|(a, b)| a == "kee" && b == "keen"));
    }

    // ---- issue #12: the support gate. A mined misspelling is a LONE keyword
    // ("nneed", "assikstance"); a trustworthy correction target is either
    // paired with neighbors by the pack itself (cooc) or referenced by >=2
    // rules. Without the gate the corrector INVERTS correct words into the
    // pack's misspellings ("need" -> "nneed") and flips safe abstains into
    // wrong answers. An empty support set disables the gate (a pack with no
    // multi-word structure and no shared keywords keeps legacy behavior).

    fn supported(words: &[&str]) -> HashSet<Box<str>> {
        words.iter().map(|w| w.to_string().into_boxed_str()).collect()
    }

    #[test]
    fn lone_keywords_are_not_correction_targets() {
        let idx = TypoIndex::new(["nneed", "assikstance", "payment", "open", "fmi"]);
        // "open" is supported (it lives in a multi-word group in the real pack)
        let support = supported(&["open", "fmi"]);
        // the inversion is blocked
        assert_eq!(idx.correct_ctx("need", None, None, &HashSet::new(), &support), None);
        assert_eq!(idx.correct_ctx("assistance", None, None, &HashSet::new(), &support), None);
        // supported targets still correct
        assert_eq!(
            idx.correct_ctx("opn", None, Some("fmi"), &HashSet::new(), &support).as_deref(),
            Some("open")
        );
    }

    #[test]
    fn empty_support_disables_the_gate() {
        // a pack with no structure at all keeps the legacy correction behavior
        let idx = TypoIndex::new(["nneed", "payment"]);
        let n = normalize_with_context("i nneed help", &idx, &HashSet::new(), &HashSet::new());
        assert!(n.tokens.contains(&"nneed".to_string()));
        let n2 = normalize_with_context("i need help", &idx, &HashSet::new(), &HashSet::new());
        // legacy: "need" corrects toward the lone keyword (gate off)
        assert!(n2.fixes.iter().any(|(a, b)| a == "need" && b == "nneed"));
    }

    #[test]
    fn support_gate_keeps_the_context_win() {
        // kee -> keen still works: "keen" is supported via its co-occurrence
        let idx = TypoIndex::new(["keen", "keep", "io"]);
        let cooc = pairs(&[("keen", "io")]);
        let support = supported(&["keen", "io"]);
        assert_eq!(
            idx.correct_ctx("kee", None, Some("io"), &cooc, &support).as_deref(),
            Some("keen")
        );
    }

    // ---- substitution refusal: a correction is for LETTER-COUNT accidents
    // (dropped/added letters, adjacent transpositions) — never a wrong-letter
    // guess. Substitutions are exactly where correct-word inversions live:
    // "same" -> "name" (order-43: "name" sat in sup.order's avoid list and
    // disqualified the right rule), "cat" -> "bat".

    #[test]
    fn substitutions_never_correct() {
        let idx = TypoIndex::new(["name", "order"]);
        let support = supported(&["name", "order"]);
        // informed mode (the pack has co-structure): a unique, supported
        // substitution is STILL refused without contextual backing
        let cooc = pairs(&[("order", "purchase")]);
        assert_eq!(idx.correct_ctx("same", None, None, &cooc, &support), None);
        let idx2 = TypoIndex::new(["bat"]);
        assert_eq!(
            idx2.correct_ctx("cat", None, None, &pairs(&[("bat", "ball")]), &supported(&["bat"])),
            None
        );
        // WITH backing it fires: "person" is a neighbor the pack pairs with "name"
        let cooc2 = pairs(&[("name", "person")]);
        assert_eq!(
            idx.correct_ctx("same", Some("person"), None, &cooc2, &support).as_deref(),
            Some("name")
        );
        // legacy mode (no co-structure): substitutions keep correcting —
        // the context-less correct() has no information to be smarter with
        assert_eq!(idx.correct("hxllo"), None); // "hello" not in this vocab
        let idx3 = TypoIndex::new(["hello"]);
        assert_eq!(idx3.correct("hxllo").as_deref(), Some("hello"));
    }

    #[test]
    fn transpositions_still_correct() {
        // an adjacent swap is a letter-order accident, not a wrong-letter guess
        // (3-char tokens stay under the stricter insertion-only law)
        let idx = TypoIndex::new(["there"]);
        assert_eq!(
            idx.correct_ctx("tehre", None, None, &HashSet::new(), &supported(&["there"])).as_deref(),
            Some("there")
        );
    }

    #[test]
    fn splits_a_concatenated_name_into_two_vocabulary_words() {
        let idx = TypoIndex::new(["odds", "api", "key"]);
        assert_eq!(idx.split("oddsapi"), Some(("odds".into(), "api".into())));
        let idx2 = TypoIndex::new(["valo", "data"]);
        assert_eq!(idx2.split("valodata"), Some(("valo".into(), "data".into())));
    }

    #[test]
    fn ambiguous_or_short_splits_are_refused() {
        // two valid splits -> refuse (conservative)
        let idx = TypoIndex::new(["abcd", "efg", "abc", "defg"]);
        assert_eq!(idx.split("abcdefg"), None);
        // a vocabulary word is never split
        let idx2 = TypoIndex::new(["catalog", "cat", "log"]);
        assert_eq!(idx2.split("catalog"), None);
        // halves under 3 chars cannot form a split
        let idx3 = TypoIndex::new(["ap", "iodine", "api", "od"]);
        assert_eq!(idx3.split("apiodine"), None);
    }

    #[test]
    fn normalize_expands_split_and_corrected_tokens() {
        let idx = TypoIndex::new(["odds", "api", "bng2latlong", "open", "data"]);
        let n = normalize_with_index("does oddsapi need an api key", &idx);
        assert!(n.tokens.contains(&"odds".to_string()) && n.tokens.contains(&"api".to_string()));
        let n2 = normalize_with_index("bng2ltlong and opn data", &idx);
        assert!(n2.tokens.contains(&"bng2latlong".to_string()), "{:?}", n2.tokens);
        assert!(n2.tokens.contains(&"open".to_string()), "{:?}", n2.tokens);
        assert!(n2.fixes.iter().any(|(a, b)| a == "opn" && b == "open"));
    }
}
