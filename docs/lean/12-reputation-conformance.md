# From ratings to authorized consensus weights (#336)

Run `just reputation-conformance` from the repository root. The
[Lean workflow](../../.github/workflows/lean.yml) runs the same script with
`nightly-2026-02-09` and the toolchain in `lean/lean-toolchain`. It checks the
[Rust export](../../crates/cordial-por/tests/reputation_fixtures.rs) against
[the committed bytes](../../lean/reputation/fixtures.v1.json), runs Lean and
[mutates expectations](../../scripts/tests/test_reputation_replay.py).
The [slashing suite](11-slashing-conformance.md) remains a separate regression
check with a supplied candidate.

## Inputs and trust

Each v1 fixture supplies a target round, configuration, canonical previous
snapshot, raw rating records, penalty events and an authorized validator list.
Numeric IDs preserve the byte ordering of the Rust test keys. Numbers are
unsigned 64-bit integers except for signature bytes. Lean checks prior entry
order and exclusion invariants. It checks rating rounds, self-ratings, score
bounds, signature presence and duplicate pairs. The caller supplies the
admitted interactions, correct scores and authenticated ratings. Signature
verification, interaction references, finalized source selection and the
mapping of identities to keys remain trusted.

The Rust exporter uses the slashing suite's signed depth-zero forks and test
authorization policy. Lean reuses its structural evidence projection and
assumes authentication and penalty authorization, including inactivity.
The previous snapshot represents the permanent exclusion registry. The
authorized set comes from the host. Evidence bytes, commitments, persistence
and consensus use of these weights are outside this replay.

## What is checked

[ReputationReplay](../../lean/LeanVerification/ReputationReplay.lean)
parses an `Input` without expectations. It evaluates the complete trace up to
and including the first error. Only then does it compare every executed stage
with the `expected` object. Missing or extra stages fail. A rejection is the
stage's stable error string.

After configuration validation, the `events` stage checks the target and
application rounds, event count, evidence lengths, unique offenders across
both lists and one missed round per inactivity event. Rust calls
`penalty_events_commitment` here. Lean checks the projected fields before
batching, so duplicate events take precedence over Liquid Rank overflow.
Offender membership, prior exclusions, rating participation and penalty
arithmetic stay at the slashing stage, where overflow is reported as
`arithmetic_overflow`.

[ReputationRef](../../lean/LeanVerification/ReputationRef.lean) uses natural
numbers with explicit width checks or proved bounds. These are proofs about
the Lean model. Agreement with Rust is tested on the exported inputs.

| Rust stage in `crates/cordial-por/src` | Lean contract |
| --- | --- |
| `ratings.rs`, `matrix.rs` | `canonical_spec`, `canonical_unique` and `matrix_spec` give strict recipient/rater order, a permutation of the rows and the target round. `evaluate_permutation` proves equal traces for successfully batched permutations. |
| `normalization.rs` | For each recipient, floor `(score - min + scale) * scale / (max - min + scale)`. Check the largest numerator against u128. `normalizedScore_bound` bounds the result by scale and `equal_scores` gives full scale. |
| `liquid_rank.rs` | Multiply by the rater's previous active reputation. Check every addition before dividing the group sum once by scale. `weightedSum_bound` and `contribution_bound` cover u128 accumulation and u64 output. |
| `transition.rs` | Floor `(alpha * contribution + (scale - alpha) * old) / scale`. `blend_fits` proves both widths for valid inputs. Reject fails on either missing side. Neutral uses the initial value for either gap. Carry-forward initializes new IDs and preserves unrated old IDs. |
| `clamp.rs`, `audit.rs` | With `d = floor(sqrt(scale² + value²))`, floor `(value * scale + floor(d/2)) / d`. Check the square sum and rounded numerator against u128. `clamp_bound` covers recomputed entries. `carry_forward` bypasses clamping even above scale. `candidate_excluded` restores zero active and the previous retained amount. |
| `transition.rs`, `weights.rs` | Pass the computed candidate and rating participants to `SlashingRef.transition`. Its `transition_exclusion_iff` covers exclusion provenance. `authorized_spec` and `authorized_ejected` cover membership, positive bounded total and zero weight for ejected keys. Repeated IDs count once. Empty or unknown sets fail. |

## Worked fixture

In `sparse_slash`, round 1 starts from active balances
`[100, 201, 300, 399]` in ID order. Scale is 1000, alpha 600, initial
reputation 200 and the policy is carry-forward. Ratings below use
`(rater, recipient, score)`. Each has signature bytes `[7]`.

| Stage | Exact result |
| --- | --- |
| Raw ratings | `[(3,5,77), (2,3,900), (1,3,100), (1,5,77)]` |
| Batch and matrix | `[(1,3,100), (2,3,900), (1,5,77), (3,5,77)]` |
| Normalized scores in matrix order | `[555, 1000, 1000, 1000]` |
| Weighted sums for IDs 3 and 5 | `[256500, 400000]` |
| Liquid Rank | `[(3,256), (5,400)]` |
| Blended active balances for IDs 1 through 5 | `[100, 201, 273, 399, 320]` |
| Clamped balances and candidate | `[100, 201, 264, 399, 305]`, all active with zero retained |
| After slashing ID 1 | `[0, 201, 264, 399, 305]`, ID 1 excluded with 75 retained |
| Authorized input and sorted output | `[5,3,1,3]` gives `[(1,0), (3,264), (5,305)]` |

Changing only the first expected contribution from 256 to 257 exits with
status 1 and prints

```text
reputation conformance FAILED: sparse_slash/rank: got [[3,256],[5,400]], expected [[3,257],[5,400]]
```

To review an intentional Rust change, regenerate explicitly and inspect the
diff before running both replay suites.

```bash
POR_REGENERATE_REPUTATION=1 cargo +nightly-2026-02-09 test --locked -p cordial-por --test reputation_fixtures
git diff -- lean/reputation/fixtures.v1.json
cargo test -p cordial-por
just lean-build
just lean-check-sorry
just slashing-conformance
just reputation-conformance
```
