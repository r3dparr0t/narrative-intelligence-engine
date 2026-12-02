# NIE Domain Implementation Review

**Status:** Findings 1.1, 1.2, 3 and 4 resolved in code (commit "nie-domain: verified Exact, source-bound OffsetMap, ..."); finding 2 resolved by DEC-003; the register was reconciled (finding 5). Items in §6 remain optional.  
**Scope:** `nie-domain` source and offset-mapping code in the current repository snapshot  
**Purpose:** Record code-level findings without silently changing the contract or claiming fixes that have not been made.

## 1. Confirmed correctness gaps

### 1.1 Exact fidelity is not content-verified

`OffsetMap::build` receives `derived_len`, segment specifications, and a `DecodedSource`, but not the actual derived text. For `Fidelity::Exact`, it currently checks only that the total decoded byte length equals the derived segment length.

Consequently, equal-length but different strings (for example, source `abc` and derived `xyz`) can be labelled `Exact`. This contradicts the definition of Exact as byte-identical.

**Required direction:** construction must verify the actual derived slice against the corresponding source text. A builder API may accept the complete derived `&str`, or expose a checked `push_exact` operation. The API must validate bounds and UTF-8 boundaries before slicing; it must not rely on unchecked caller assumptions.

### 1.2 Exact multi-range mappings cannot be narrowed correctly

`SegmentSpec` permits multiple decoded ranges for an `Exact` segment. However, `map_to_decoded` narrows an Exact segment only when it has exactly one decoded range; otherwise it returns all mapped ranges for any touched subspan.

That loses the precision promised by Exact. The contract should require exactly one contiguous decoded range for Exact segments, and construction should reject Exact segments with zero or multiple source ranges. A regression test must cover this case.

These two Exact issues should be fixed together, with fail-first tests.

## 2. Evidence mapping: current behavior versus proposed semantics

`MappedSource::evidence_raw_span` returns the hull from the first mapped range to the last. This is consistent with the current SOURCE_CONTRACT M6 and is explicitly asserted by the existing `derived_evidence_is_stored_as_a_raw_span` test. Therefore, the hull is **not a code/contract mismatch**.

There is nevertheless a semantic trade-off: if the mapped source consists of disjoint ranges, the hull includes intervening bytes that did not contribute to the derived text. The hull is useful as a contiguous context/display range, but it must not be described as the exact contributing evidence.

**Open design decision before Evidence schema is frozen:**

- Keep a single hull span and explicitly treat it as a covering/context span; or
- Let one Evidence record contain an ordered set of exact `RawSpan` fragments, and expose a separate `bounding_hull` for display/search.

If the second option is chosen, revise M6, E1, E2, excerpt semantics, persistence schema, and tests together. Do not change only the Rust return type while leaving the contract's single-span model intact.

## 3. Source association of MappedSource

`MappedSource` stores decoded ranges but does not retain the `DecodedSource` from which those ranges were produced. Its `evidence_raw_span(&self, source)` method accepts any `DecodedSource`. A caller could accidentally pass a different source with compatible lengths, producing a valid-looking but incorrect raw span.

**Required direction:** bind the mapped result to its source, for example with a lifetime-bearing `MappedSource<'a>` that retains `&'a DecodedSource`, or another explicit source identity that is checked before conversion. Prefer an API where callers cannot accidentally supply a different source.

## 4. Invariant-backed expect calls

The current `expect` calls in `MappedSource::evidence_raw_span` and at the end of `map_to_decoded` are protected by private fields and the current construction path: empty mappings are rejected before a `MappedSource` is returned, and a non-empty mapped range implies that a non-synthetic segment was touched.

This is not presently a demonstrated panic path. Still, the invariant should be made explicit in the type/API boundary, or the methods should return a typed error rather than relying on an internal assumption. Avoid a blanket rule that every `expect` is inherently wrong; assess whether the invariant is locally guaranteed and stable.

## 5. Existing tests and coverage status

The repository does contain integration tests in:

- `crates/nie-domain/tests/spans_and_decoding.rs`
- `crates/nie-domain/tests/offset_map.rs`
- `crates/nie-domain/tests/dependency_edges.rs`

Thus, the claim that no tests were supplied is not accurate for this repository snapshot. However, the test register is a mixture of implemented tests and future commitments. In particular, the new Exact content-verification and multi-range rejection tests do not yet exist.

The current review environment did not have the Rust toolchain available, so test execution and compilation were not verified during this review.

## 6. Lower-priority API and dependency observations

- A convenience method for the whole decoded span/source may simplify parser code. It is an API convenience, not a correctness blocker.
- The Synthetic empty-range validation error could be more specific when the caller supplies no range at all. This is diagnostic quality, not a source-integrity failure.
- `Cargo.lock` is present and the `blake3`, `uuid`, and `proptest` versions are exact-pinned. `thiserror` uses a major-version constraint. A dependency audit policy (for example, `cargo-deny`) can be considered separately; it is not a prerequisite for the two confirmed Exact fixes.
- Do not add a blanket prohibition on `expect`; enforce the actual invariant guarantees.

## 7. Recommended order

1. Add fail-first tests for Exact content mismatch and Exact multi-range rejection.
2. Change OffsetMap construction so Exact is verified against real text and maps to one contiguous source range.
3. Decide whether Evidence stores a single covering hull or multiple exact Raw fragments; update M6/E1/E2 and the data model consistently.
4. Bind MappedSource to the DecodedSource that produced it.
5. Reconcile the test register with tests that exist versus tests planned for later milestones.
6. Only then proceed with Milestone 0 Step B.

No Story model, Story discovery code, or database schema changes are made by this review.

## 8. Resolution (added after the fixes)

| Finding | Resolution | Evidence |
|---|---|---|
| 1.1 Exact not content-verified | `OffsetMap::build` takes the complete derived text and compares each Exact segment byte for byte; segment ranges must be valid slices of it (DEC-004) | `exact_mapping_rejects_content_mismatch_and_multiple_ranges`, `derived_ranges_must_be_valid_slices_of_the_derived_text` |
| 1.2 Exact multi-range | Exact requires exactly one contiguous decoded range; narrowing is now always precise (DEC-004) | same test; `exact_narrowing_never_cuts_a_character` |
| 2 Hull versus exact evidence | Evidence stores ordered exact fragments; the hull is display-only (DEC-003). `MappedSource::to_evidence_fragments` replaces `evidence_raw_span` | `fragments_are_exact_and_the_hull_is_display_only`, `evidence_fragments_reject_invalid_shapes` |
| 3 `MappedSource` not bound to a source | `OffsetMap<'a>` and `MappedSource<'a>` borrow the `DecodedSource`; the source is no longer an argument. Derived spans carry the id of the minting map (M7). Reviewer's example fails to compile or is rejected | `derived_span_from_another_map_is_rejected`; `compile_fail` doctest on `OffsetMap` |
| 4 Invariant-backed `expect` | All `expect` calls removed from library code; empty mappings return `NoSourceMapping` | `grep expect( crates/nie-domain/src` is empty |
| 5 Test register | §11 now has a Status column (✅ implemented, ⏳ planned) generated from the actual test names | SOURCE_CONTRACT §11 |
| 6 Convenience / diagnostics | `whole_raw_span`, `whole_decoded_span` added; synthetic errors split into missing position versus non-empty position | source.rs, offset_map.rs |

Fail-first record: before the fix, a multi-range Exact segment and a foreign `DecodedSource` were both accepted (two probe tests failed on the old code). The equal-length-different-text case could not even be expressed on the old API because the derived text was never passed in, which is the defect itself.

Test count: 28 before, 37 after (`cargo test`), `cargo clippy --all-targets -- -D warnings` clean.
