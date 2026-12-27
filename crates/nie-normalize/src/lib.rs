//! Persian/Arabic search-key normalization as a **Derived View** (contract §1, §4;
//! DEC-016).
//!
//! Normalization is for matching and indexing only. It never overwrites source text:
//! the output is a new text plus an [`OffsetMap`] back to the decoded source, so any
//! span found in the view maps to the exact original fragments (contract M2/M6).
//! Nothing here is `Synthetic` — every derived character comes from source characters,
//! so a normalized span can always become evidence through the map (M3/E4).
//!
//! Policy version 1, fixed except for the ZWNJ choice:
//!
//! * Arabic Yeh/Kaf variants become the Persian forms (ي→ی, ى→ی, ك→ک), ة→ه, أ/إ→ا,
//!   ؤ→و. Persian آ and ئ are meaningful spellings and stay.
//! * Persian (۰-۹) and Arabic-Indic (٠-٩) digits become ASCII digits, one canonical
//!   searchable form for all three scripts.
//! * Tatweel, Arabic diacritics (harakat, tanwin, shadda, sukun, superscript alef)
//!   and zero-width space are removed; the removed code points stay inside the
//!   neighbouring segment's source range, so evidence fragments include them.
//! * A run of whitespace becomes one space.
//! * ZWNJ (نیم‌فاصله) follows the recorded [`ZwnjPolicy`]; the default keeps it,
//!   because deleting it destroys a meaningful token boundary (contract M5).
//!
//! ```
//! use nie_domain::{DecodedSource, RawSource};
//! use nie_normalize::{Normalizer, NormalizerPolicy};
//!
//! let source = DecodedSource::decode(RawSource::new("يك كتاب ۱۲۳".as_bytes().to_vec())).unwrap();
//! let view = Normalizer::new(NormalizerPolicy::default()).normalize(&source).unwrap();
//! assert_eq!(view.text(), "یک کتاب 123");
//! assert_eq!(source.text(), "يك كتاب ۱۲۳"); // the source is never changed
//! ```

use nie_domain::{DecodedSource, Fidelity, OffsetMap, OffsetMapError, SegmentSpec};

/// Version of the normalization policy (contract M4). Any change to the mapping
/// table or the rules above bumps this; a policy change produces a new derived
/// view, never a mutation of an old one.
pub const NORMALIZER_VERSION: &str = "1";

const ZWNJ: char = '\u{200c}';
const ZWSP: char = '\u{200b}';

/// What normalization does with ZWNJ (نیم‌فاصله, U+200C). Explicit and recorded
/// in every view's configuration (contract M5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ZwnjPolicy {
    /// Keep the ZWNJ. The token boundary it marks survives into the view, and a
    /// later tokenizer/analyzer decides how to treat it. The default: "delete all
    /// ZWNJ" is not an acceptable default (M5).
    #[default]
    Keep,
    /// Replace each ZWNJ with a space (merged with neighbouring whitespace), so
    /// می‌رود is indexed as two tokens. Loses the difference between a ZWNJ and a
    /// real space in the view; the source span still shows which it was.
    ReplaceWithSpace,
    /// Remove each ZWNJ, so می‌رود is indexed as one joined token میرود. The
    /// removed code point stays inside the neighbouring segment's source range.
    Remove,
}

impl ZwnjPolicy {
    /// Stable name used in configuration fingerprints.
    pub fn as_str(&self) -> &'static str {
        match self {
            ZwnjPolicy::Keep => "keep",
            ZwnjPolicy::ReplaceWithSpace => "replace-with-space",
            ZwnjPolicy::Remove => "remove",
        }
    }
}

/// The configurable part of the normalizer. Everything else is fixed by
/// [`NORMALIZER_VERSION`]; changing a fixed rule is a version bump, not an option.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct NormalizerPolicy {
    /// ZWNJ handling (contract M5).
    pub zwnj: ZwnjPolicy,
}

/// The configuration a derived view was built with, recorded on the view itself
/// (contract M4/M5). Two views are interchangeable only when their configurations
/// match.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ViewConfig {
    normalizer_version: &'static str,
    zwnj_policy: ZwnjPolicy,
}

impl ViewConfig {
    /// The policy version that produced the view (contract M4).
    pub fn normalizer_version(&self) -> &'static str {
        self.normalizer_version
    }

    /// The ZWNJ policy that produced the view (contract M5).
    pub fn zwnj_policy(&self) -> ZwnjPolicy {
        self.zwnj_policy
    }

    /// Stable fingerprint for stage-reuse checks: a view may be reused only when
    /// the fingerprint of the requested configuration matches (ARCHITECTURE §4).
    pub fn fingerprint(&self) -> String {
        format!(
            "nie-normalize/{} zwnj={}",
            self.normalizer_version,
            self.zwnj_policy.as_str()
        )
    }
}

/// A normalized derived view: the search text, the configuration that produced it,
/// and the offset map back to the decoded source it borrows.
#[derive(Debug)]
pub struct DerivedView<'a> {
    text: String,
    config: ViewConfig,
    map: OffsetMap<'a>,
}

impl<'a> DerivedView<'a> {
    /// The normalized search text. Never evidence by itself (contract §1).
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The recorded configuration (version + ZWNJ policy).
    pub fn config(&self) -> ViewConfig {
        self.config
    }

    /// The offset map back to decoded source (contract M1–M7).
    pub fn map(&self) -> &OffsetMap<'a> {
        &self.map
    }
}

/// The normalizer. Stateless apart from its policy; one instance can normalize
/// any number of sources.
#[derive(Debug, Clone, Copy, Default)]
pub struct Normalizer {
    policy: NormalizerPolicy,
}

impl Normalizer {
    /// A normalizer with the given policy.
    pub fn new(policy: NormalizerPolicy) -> Self {
        Self { policy }
    }

    /// The policy in use.
    pub fn policy(&self) -> NormalizerPolicy {
        self.policy
    }

    /// Normalize a decoded source into a derived view. The source is borrowed,
    /// never changed; the view cannot outlive it (contract M7).
    pub fn normalize<'a>(
        &self,
        source: &'a DecodedSource,
    ) -> Result<DerivedView<'a>, OffsetMapError> {
        let units = build_units(source.text(), &self.policy);
        let mut text = String::new();
        let mut specs = Vec::with_capacity(units.len());
        for unit in units {
            let start = text.len() as u64;
            text.push_str(&unit.out);
            // SegmentSpec.decoded is a Vec by contract; ours always has one range.
            #[allow(clippy::single_range_in_vec_init)]
            specs.push(SegmentSpec {
                derived: start..text.len() as u64,
                decoded: vec![unit.start..unit.end],
                fidelity: unit.fidelity,
            });
        }
        let map = OffsetMap::build(source, &text, specs)?;
        Ok(DerivedView {
            text,
            config: ViewConfig {
                normalizer_version: NORMALIZER_VERSION,
                zwnj_policy: self.policy.zwnj,
            },
            map,
        })
    }
}

/// Normalize loose text (a search query) with the same rules, without an offset
/// map. A query typed with Arabic Yeh/Kaf or Persian digits produces the same
/// search key as the document side.
pub fn normalize_text(text: &str, policy: &NormalizerPolicy) -> String {
    build_units(text, policy)
        .into_iter()
        .map(|unit| unit.out)
        .collect()
}

/// One piece of derived text and the decoded range that produced it.
struct Unit {
    out: String,
    start: u64,
    end: u64,
    fidelity: Fidelity,
}

enum Action {
    /// Byte-identical to the source character.
    Keep,
    /// Replaced by a different character.
    Replace(char),
    /// Removed from the view; its source range is folded into a neighbour.
    Delete,
}

fn classify(c: char) -> Action {
    match c {
        // Arabic letter variants -> Persian canonical forms.
        '\u{064a}' | '\u{0649}' => Action::Replace('ی'), // ي ى
        '\u{0643}' => Action::Replace('ک'),              // ك
        '\u{0629}' => Action::Replace('ه'),              // ة
        '\u{0623}' | '\u{0625}' => Action::Replace('ا'), // أ إ
        '\u{0624}' => Action::Replace('و'),              // ؤ
        // Persian and Arabic-Indic digits -> ASCII.
        '\u{06f0}'..='\u{06f9}' => Action::Replace((b'0' + (c as u32 - 0x06f0) as u8) as char),
        '\u{0660}'..='\u{0669}' => Action::Replace((b'0' + (c as u32 - 0x0660) as u8) as char),
        // Tatweel, Arabic diacritics, superscript alef, zero-width space.
        '\u{0640}' | '\u{064b}'..='\u{0655}' | '\u{0670}' | ZWSP => Action::Delete,
        _ => Action::Keep,
    }
}

fn is_space_like(c: char, policy: &NormalizerPolicy) -> bool {
    c.is_whitespace() || (c == ZWNJ && policy.zwnj == ZwnjPolicy::ReplaceWithSpace)
}

fn build_units(text: &str, policy: &NormalizerPolicy) -> Vec<Unit> {
    let mut units: Vec<Unit> = Vec::new();
    // Source range of deletions seen before the first unit; folded into it.
    let mut pending_delete_start: Option<u64> = None;
    let mut chars = text.char_indices().peekable();

    fn push(units: &mut Vec<Unit>, pending_delete_start: &mut Option<u64>, mut unit: Unit) {
        if let Some(start) = pending_delete_start.take() {
            unit.start = start;
            unit.fidelity = Fidelity::Collapsed;
        }
        // Merge into the previous unit when both are exact and contiguous, so
        // untouched runs become one Exact segment instead of one per character.
        if unit.fidelity == Fidelity::Exact {
            if let Some(last) = units.last_mut() {
                if last.fidelity == Fidelity::Exact && last.end == unit.start {
                    last.out.push_str(&unit.out);
                    last.end = unit.end;
                    return;
                }
            }
        }
        units.push(unit);
    }

    while let Some((index, c)) = chars.next() {
        let start = index as u64;
        let end = start + c.len_utf8() as u64;
        if is_space_like(c, policy) {
            // A whole whitespace run becomes one space.
            let mut run_end = end;
            let mut run_is_single_space = c == ' ';
            while let Some(&(next_index, next)) = chars.peek() {
                if !is_space_like(next, policy) {
                    break;
                }
                run_is_single_space = false;
                run_end = next_index as u64 + next.len_utf8() as u64;
                chars.next();
            }
            push(
                &mut units,
                &mut pending_delete_start,
                Unit {
                    out: " ".to_string(),
                    start,
                    end: run_end,
                    fidelity: if run_is_single_space {
                        Fidelity::Exact
                    } else {
                        Fidelity::Collapsed
                    },
                },
            );
            continue;
        }
        if c == ZWNJ && policy.zwnj == ZwnjPolicy::Remove {
            fold_delete(&mut units, &mut pending_delete_start, start, end);
            continue;
        }
        match classify(c) {
            Action::Keep => push(
                &mut units,
                &mut pending_delete_start,
                Unit {
                    out: c.to_string(),
                    start,
                    end,
                    fidelity: Fidelity::Exact,
                },
            ),
            Action::Replace(replacement) => push(
                &mut units,
                &mut pending_delete_start,
                Unit {
                    out: replacement.to_string(),
                    start,
                    end,
                    fidelity: Fidelity::Collapsed,
                },
            ),
            Action::Delete => fold_delete(&mut units, &mut pending_delete_start, start, end),
        }
    }
    units
}

/// A deleted code point produces no derived text, but its source bytes must not
/// vanish from evidence: they extend the previous unit's range (making it
/// Collapsed), or wait to be folded into the next unit at the start of the text.
fn fold_delete(units: &mut [Unit], pending_delete_start: &mut Option<u64>, start: u64, end: u64) {
    if let Some(last) = units.last_mut() {
        last.end = end;
        last.fidelity = Fidelity::Collapsed;
    } else if pending_delete_start.is_none() {
        *pending_delete_start = Some(start);
    }
}
