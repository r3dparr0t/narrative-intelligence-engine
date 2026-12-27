//! Normalization invariants (contract M4/M5, DEC-016).

use nie_domain::{DecodedSource, Fidelity, RawSource};
use nie_normalize::{normalize_text, DerivedView, Normalizer, NormalizerPolicy, ZwnjPolicy};

fn source(text: &str) -> DecodedSource {
    DecodedSource::decode(RawSource::new(text.as_bytes().to_vec())).unwrap()
}

fn view<'a>(source: &'a DecodedSource, policy: NormalizerPolicy) -> DerivedView<'a> {
    Normalizer::new(policy).normalize(source).unwrap()
}

fn default_view(source: &DecodedSource) -> DerivedView<'_> {
    view(source, NormalizerPolicy::default())
}

/// Map a derived substring (first occurrence) back and return the exact source fragments.
fn fragments_of(view: &DerivedView<'_>, source: &DecodedSource, needle: &str) -> Vec<String> {
    let start = view.text().find(needle).expect("needle in derived text") as u64;
    let span = view
        .map()
        .derived_span(start, start + needle.len() as u64)
        .unwrap();
    let mapped = view.map().map_to_decoded(span).unwrap();
    mapped
        .ranges()
        .iter()
        .map(|range| source.text_of_decoded(*range).unwrap().to_string())
        .collect()
}

#[test]
fn zwnj_policy_recorded_in_view_config() {
    let src = source("می\u{200c}رود");
    for policy in [
        ZwnjPolicy::Keep,
        ZwnjPolicy::ReplaceWithSpace,
        ZwnjPolicy::Remove,
    ] {
        let v = view(&src, NormalizerPolicy { zwnj: policy });
        assert_eq!(v.config().zwnj_policy(), policy);
        assert_eq!(
            v.config().normalizer_version(),
            nie_normalize::NORMALIZER_VERSION
        );
    }
    // The default keeps the ZWNJ: deleting it is not an acceptable default (M5).
    assert_eq!(ZwnjPolicy::default(), ZwnjPolicy::Keep);
    assert_eq!(default_view(&src).config().zwnj_policy(), ZwnjPolicy::Keep);
    // Different policies are different configurations (stage fingerprints differ).
    let keep = default_view(&src).config().fingerprint();
    let remove = view(
        &src,
        NormalizerPolicy {
            zwnj: ZwnjPolicy::Remove,
        },
    )
    .config()
    .fingerprint();
    assert_ne!(keep, remove);
}

#[test]
fn zwnj_policies_change_the_view_but_never_the_source() {
    let text = "می\u{200c}رود و نمی\u{200c}آید";
    let src = source(text);
    assert_eq!(default_view(&src).text(), text);
    let spaced = view(
        &src,
        NormalizerPolicy {
            zwnj: ZwnjPolicy::ReplaceWithSpace,
        },
    );
    assert_eq!(spaced.text(), "می رود و نمی آید");
    let removed = view(
        &src,
        NormalizerPolicy {
            zwnj: ZwnjPolicy::Remove,
        },
    );
    assert_eq!(removed.text(), "میرود و نمیآید");
    assert_eq!(src.text(), text);
}

#[test]
fn arabic_yeh_and_kaf_become_persian_forms() {
    // ي ك ى ة أ إ ؤ written with Arabic code points.
    let src = source("\u{064a}\u{0643} \u{0645}\u{0648}\u{0633}\u{0649} \u{0641}\u{0627}\u{0637}\u{0645}\u{0629}");
    assert_eq!(default_view(&src).text(), "یک موسی فاطمه");
    let src = source("\u{0623}\u{062d}\u{0645}\u{062f} \u{0625}\u{0633}\u{0644}\u{0627}\u{0645} \u{0645}\u{0624}\u{0645}\u{0646}");
    assert_eq!(default_view(&src).text(), "احمد اسلام مومن");
    // Persian آ and ئ are meaningful spellings and stay.
    let src = source("آب و مسئله");
    assert_eq!(default_view(&src).text(), "آب و مسئله");
}

#[test]
fn persian_and_arabic_indic_digits_become_ascii() {
    let src = source("۱۲۳ ١٢٣ 123 ۴۵۶۷۸۹۰");
    assert_eq!(default_view(&src).text(), "123 123 123 4567890");
}

#[test]
fn diacritics_and_tatweel_are_removed() {
    // کِتــابٌ with kasra, tatweel and tanwin.
    let src = source("\u{06a9}\u{0650}\u{062a}\u{0640}\u{0640}\u{0627}\u{0628}\u{064c}");
    assert_eq!(default_view(&src).text(), "کتاب");
}

#[test]
fn whitespace_runs_collapse_to_one_space() {
    let src = source("یک  \t\n  دو\u{00a0}سه");
    assert_eq!(default_view(&src).text(), "یک دو سه");
}

#[test]
fn normalized_span_maps_back_to_exact_source_fragments() {
    // Mixed variants: Arabic Yeh/Kaf, Persian digits, diacritic, ZWNJ.
    let text = "علي\u{200c}رضا كِتاب ۱۲۳ را خواند";
    let src = source(text);
    let v = default_view(&src);
    assert_eq!(v.text(), "علی\u{200c}رضا کتاب 123 را خواند");
    // The whole derived text maps back to the whole source, byte for byte.
    assert_eq!(fragments_of(&v, &src, v.text()), vec![text.to_string()]);
    // A substituted word maps to its exact original spelling.
    assert_eq!(
        fragments_of(&v, &src, "علی\u{200c}رضا"),
        vec!["علي\u{200c}رضا"]
    );
    // The diacritic is inside the fragment, not silently dropped from evidence.
    assert_eq!(fragments_of(&v, &src, "کتاب"), vec!["كِتاب"]);
    assert_eq!(fragments_of(&v, &src, "123"), vec!["۱۲۳"]);
    // Untouched text stays Exact; substituted text is Collapsed, never Synthetic.
    let start = v.text().find("خواند").unwrap() as u64;
    let span = v
        .map()
        .derived_span(start, start + "خواند".len() as u64)
        .unwrap();
    assert_eq!(
        v.map().map_to_decoded(span).unwrap().fidelity(),
        Fidelity::Exact
    );
    let start = v.text().find("123").unwrap() as u64;
    let span = v.map().derived_span(start, start + 3).unwrap();
    assert_eq!(
        v.map().map_to_decoded(span).unwrap().fidelity(),
        Fidelity::Collapsed
    );
}

#[test]
fn normalization_is_idempotent() {
    let text = "علي كِتــاب ۱۲۳ و ٤٥٦ را می\u{200c}خواند  \n فاطمة";
    for policy in [
        ZwnjPolicy::Keep,
        ZwnjPolicy::ReplaceWithSpace,
        ZwnjPolicy::Remove,
    ] {
        let p = NormalizerPolicy { zwnj: policy };
        let once = normalize_text(text, &p);
        let twice = normalize_text(&once, &p);
        assert_eq!(once, twice, "policy {policy:?}");
    }
}

#[test]
fn empty_and_ascii_only_input_pass_through() {
    let src = source("");
    let v = default_view(&src);
    assert_eq!(v.text(), "");
    assert_eq!(v.map().derived_len(), 0);
    let src = source("Hello, NIE 123!");
    let v = default_view(&src);
    assert_eq!(v.text(), "Hello, NIE 123!");
    assert_eq!(fragments_of(&v, &src, "NIE"), vec!["NIE"]);
}

#[test]
fn source_text_is_never_changed() {
    let text = "يک كتابِ ۱۲۳";
    let src = source(text);
    let before = src.raw().bytes().to_vec();
    let _ = default_view(&src);
    assert_eq!(src.text(), text);
    assert_eq!(src.raw().bytes(), before.as_slice());
}

#[test]
fn query_text_normalizes_the_same_way_as_documents() {
    // The same spelling typed with Arabic Yeh/Kaf and Persian digits must
    // produce the same search key as the document side.
    let p = NormalizerPolicy::default();
    assert_eq!(normalize_text("يك ۱۲۳", &p), normalize_text("یک 123", &p));
}
