# 05c — Conformance CI and triage log

## Reproducible pipeline

Replay checks the complete formal order before comparing Rust hashes.
[`ReplayDag.checkedTau_safe`](../../lean/LeanVerification/Replay.lean#L421)
derives topological order and fork freedom via `tauRef`. A green run covers
the captured executions. See [05b](05b-proof-to-test-mapping.md#ordering-and-output)
for the shared inputs, no-leader case, and separate growth assumptions.

Cargo resolves path dependencies across the workspace even when testing
only `cordial-miners-core`. Place [F1R3FLY-io/f1r3node-rust](https://github.com/F1R3FLY-io/f1r3node-rust/tree/525f8e8b5419bac7b36a354c2325ef61ed73201f)
at `../f1r3node-rust`. CI pins that checkout to
`525f8e8b5419bac7b36a354c2325ef61ed73201f`. Run the following from the
repository root with elan, rustup, `nightly-2026-02-09` and just installed.

```bash
just --summary
cargo metadata --format-version 1 --no-deps > /dev/null
just lean-build
just lean-check-sorry
just trace-conformance
git diff --exit-code -- lean/traces
```

The [Justfile](../../Justfile) runs three stages for `just trace-conformance`.

1. `just trace-conformance-rust` builds and tests the default core, tests
   with `--features trace` and runs `generate_all_fixtures`. Cargo uses
   `nightly-2026-02-09` and two build jobs. Generation runs on one test
   thread because the scenarios share `CORDIAL_TRACE_FILE`.
2. `just trace-conformance-lean` builds `replay_runner` and `conformance_tests`,
   runs both and calls `just lean-check-sorry`.
3. `just quorum-threshold-mutation` runs the weakened-threshold experiment.

The fixture diff and `just slashing-conformance` are separate checks in CI.

## Trace generation and determinism

`generate_all_fixtures` truncates each destination, executes the actual Rust
consensus functions, and writes five scenario traces (`normal`,
`equivocation`, `low_stake`, `delayed_equivocation`, and
`visible_equivocation`) plus their weight/leader sidecars. It immediately
performs the same executions a second time and compares all ten files
byte-for-byte. Set-valued fields are sorted before serialization; ids and
prefix hashes are deterministic; no wall clock value is part of the semantic
trace.

Both canonical and mutation generators enable `CORDIAL_TRACE_STRICT=1`.
Serialization/open/write/flush failures abort capture immediately; event-count
checks are not relied on to detect a partially written trace. Production
best-effort behavior is unchanged when strict mode is not enabled.

CI then runs `git diff --exit-code -- lean/traces`. A consensus or schema
change must therefore either preserve the canonical execution exactly or be
accompanied by a deliberately reviewed fixture/model update.

## What conformance means

A fixture is conformant only if:

1. every non-empty line parses as one known, fully typed event;
2. the external sidecar is canonical and its recomputed hash equals every
   weighted trace reference;
3. insertions construct a proof-valid predecessor-closed formal Blocklace;
4. the CMRef independently validates every reported equivocation, approval,
   certificate, finality decision, tau order, and emitted output item; and
5. scenario-specific non-vacuity requirements are met.

The positive runner prints counts such as:

```text
[normal] CONFORMANT ✓
  events: 48
  finality checks: 1
  equivocation checks: 0
  tau checks: 1
  output checks: 1
```

The expected outcomes are `CONFORMANT` for all five fixtures. Low-stake is a
positive conformance fixture whose expected weighted decision is
`not_finalized`; accepting a trace does not mean every candidate was finalized.

`equivocation.json` keeps the original detection and safe-finality coverage.
`delayed_equivocation.json` has τ runs at waves 1 and 2: branch A is ordered in
the first run, branch B arrives afterward, and the second run preserves the
first output as a prefix while excluding B. `visible_equivocation.json` inserts
both fork branches before its τ run, excludes both, and emits ten other
ordered blocks. Replay checks the delayed branch timing, prefix growth, and
the visible fixture's output count.

## Negative and mutation gates

`lake exe conformance_tests` covers all 15 event variants. It rejects
the following inputs.

- Malformed JSON, unknown events, omitted required nullable fields, wrong
  types and unknown fields
- Invalid predecessor closure or false equivocation reports
- Incorrect finality decisions, insufficient weighted quorum, invalid
  certificate IDs or evidence, duplicate approvers or evidence blocks
- A τ event without a finalized leader, the wrong leader or an incorrect
  order (including duplicate hashes and child-before-parent order)
- An incorrect output-prefix hash or weight-table hash

The [Lean regression tests](../../lean/conformance_tests.lean) also replay a
synthetic two-epoch chain and check both output prefixes. They inject
duplicate and child-first formal IDs directly into `checkTauResult`, test
empty `tauRef` output and check that the guard preserves a plan error. Delayed
equivocation negatives reject both fork branches in output, a rewritten earlier
block, and a missing output event.

The Rust mutation gate is separate. The private rustc configuration
`cordial_trace_threshold_mutation` compiles the Rust quorum predicate as
`2 * support > total`, executes the real approval/certificate/finality path
with four of seven equally weighted validators, and writes the trace to an
ephemeral directory. It is supplied only by the mutation script, not exposed
as a Cargo feature, so `--all-features` cannot enable it. Unmodified Lean must
reject it. A successful mutation
gate looks like:

```text
[mutation/weakened-threshold] actual Rust execution wrote /tmp/.../weakened_threshold.json
[weakened_threshold] MISMATCH ✗
  event 20 (build_threshold_certificate): insufficient quorum: support=400, total=700, required 3*support > 2*total
[mutation/weakened-threshold] rejected by independent Lean quorum ✓
```

The mutation is opt-in, test-only, and never changes committed fixtures. The
shell command fails if Rust does not produce the bad certificate, if Lean
accepts it, or if rejection occurs for an unrelated reason.

## CI behavior

The [Lean workflow](../../.github/workflows/lean.yml) applies path filters
to pushes on `lean-q1` and `lean-q1-kr5-trace-replay` and to PRs opened,
synchronized or reopened against `lean-q1`, `dev` or `master`. Matching
paths include `lean/**`, `docs/lean/*.md`, the core and PoR crates, selected
manifests and toolchain files, `Justfile`, the listed scripts and the workflow
itself. These filters determine CI runs independently of the
[contribution workflow](../../lean/README.md#contributing).

CI checks the sibling layout with `cargo metadata`, uses nightly Rust for
the default and trace builds/tests, regenerates fixtures and checks their
Git diff. It builds the Lean library and both replay executables, runs
positive and negative checks, installs `nightly-2026-02-09` for slashing
conformance, runs `scripts/slashing_conformance.sh` and the threshold
mutation script, then fails on `declaration uses 'sorry'` in the build log.
Review the source anchors in 05b manually when declarations move.

## First-mismatch triage

Parsing errors identify the one-based line. Semantic errors identify the
one-based event and canonical event kind. Replay stops at that first mismatch.

| Diagnostic | Initial classification and inspection point |
|---|---|
| `line N` JSON/schema error | trace/instrumentation bug: compare Rust `trace.rs` with Lean `Trace.lean` |
| missing/duplicate predecessor or wrong round | Rust insertion/instrumentation order versus `ReplayDag` |
| weight-table hash mismatch | configuration/adapter bug: sorted table and FNV encoding |
| approval/equivocation rejection | Rust KR2 behavior versus `CMRef` and formal `Equivocation`/`Approves` |
| certificate mismatch | evidence membership/deduplication, `WCert`, stake table, or certificate id |
| finality mismatch | approval → ratification → super-ratification evidence and leader/wave configuration |
| `tau output failed duplicate/predecessor validation` | inspect the flattened formal order for a repeated ID or an emitted parent following its child |
| tau mismatch | latest finalized leader, prior-leader recursion, approval filter, or hash tie-break |
| output mismatch | tau result, output index, or FNV prefix encoding |

Classify a discrepancy as one of: Rust implementation bug, Lean model/proof
bug, trace/schema adapter bug, or an explicitly documented semantic boundary.
Never fix it by accepting both results, skipping a line, weakening a threshold,
or deriving the expected answer from the trace's result field.

## Safe fixture update procedure

1. Explain the intended protocol/schema change and identify its formal model.
2. Update Rust instrumentation and Lean typed schema together.
3. Update or prove the relevant executable-to-Prop bridge before replay logic.
4. Run the generator twice (the test does this automatically).
5. Inspect semantic and weight-sidecar diffs, not only JSON validity.
6. Run positive, negative, mutation, and no-`sorry` gates.
7. Record any genuine discrepancy below before accepting fixture changes.

## Running triage log

| Date | Observation | Classification | Resolution |
|---|---|---|---|
| 2026-09-07 | `computeTau` was called a refinement despite no theorem relating it to opaque `tau`; the formal signature omits canonical tie-break keys and the replay horizon. | Lean-spec follow-up | Removed unsupported refinement/proof-sketch claims. The replay compares executable ordering with Rust for this PR; completing the KR4 ordering specification and proving executable correspondence is a documented post-PR task. No replacement axiom was added. |
| 2026-09-07 | Conformance CI checked out only this repository although Cargo resolves sibling `f1r3node` workspace path dependencies. | CI setup bug | Added a pinned sibling checkout and corrected all Lean/cache/working-directory paths. Hosted execution still requires a real CI run. |
| 2026-09-07 | Runtime trace emission silently discarded file-open/write errors. | trace instrumentation bug | Added fallible `try_emit`, opt-in strict emission, mandatory strict fixture capture, and subprocess tests for open and write failures. |
| 2026-09-07 | Mapping grouped declarations, referenced wildcard tests and nonexistent negative labels, and misidentified an output emission boundary. | documentation/test coverage bug | Added one row per named KR theorem/lemma, exact checked links, explicit proof-only coverage, correct negative labels, and actual duplicate-member/evidence negative tests. |
| 2026-09-07 | Set-valued parent/evidence fields could follow randomized `HashSet` traversal. | trace determinism bug | Centralized sorted hash/member encoding and made fixture generation compare two complete executions byte-for-byte. |
| 2026-09-07 | The former string-search parser could collapse `null` and missing numeric fields to defaults. | trace/schema adapter bug | Replaced it with Lean's JSON parser, strict field/type checks, and `Option Nat`; added malformed/unknown/missing/wrong-type/extra-field tests. |
| 2026-09-07 | A proposed mutation check only flipped a parsed finality result, so it did not prove CI caught broken Rust code. | test-oracle bug | Added opt-in compilation of the actual weaker Rust predicate and an ephemeral execution harness; Lean rejects its first bad certificate at support 400/700. |
| 2026-09-07 | Replaying an opaque Rust digest by assigning an arbitrary formal id would drop KR1's `Block.id_eq` premise. | Lean adapter/model bug | Restored `id_eq`, retained executable injective `hashContent`, and construct each replay block with `id := hashContent creator content`; Rust digest association stays separate and checked. |
| 2026-09-07 | The trace intentionally omits payload bytes and signatures. | documented boundary | Lean models payload with an injective opaque tag and verifies all DAG/consensus semantics. Rust remains responsible for cryptographic digest/signature validation; documentation does not claim otherwise. |
| 2026-09-20 | Super-ratification sorted its witness blocks only under `#[cfg(feature = "trace")]`. Default builds walked a randomized `HashSet` order while trace builds walked a sorted one, so the two configurations evaluated ratification in different orders. | trace determinism bug | Issue #189 moved the sort out of the `cfg` block; both configurations now sort. No semantic change — the resulting creator set is order-independent — but the traced and untraced paths no longer differ. |
| 2026-09-20 | 05b line anchors had rotted: several pointed above their own declaration (`cordiality::all_equivocations` resolved to a bare `///` line) independently of any recent edit, and CI was documented as checking them when it does not. | documentation bug | Issue #189 re-resolved every anchor into the files it touched by symbol name rather than line number, and corrected the CI claim above. A mapping-link checker remains unbuilt; until it exists these anchors decay silently on any edit above a linked declaration. |

The September entries above record the findings as originally reported.

- [PR #238](https://github.com/iCog-Labs-Dev/cordial-f1r3node/pull/238)
  introduced trace replay and its CI, parser, capture and mutation checks.
  [PR #249](https://github.com/iCog-Labs-Dev/cordial-f1r3node/pull/249)
  addressed the September 20 sorting and mapping findings. The current
  [workflow](../../.github/workflows/lean.yml) specifies the sibling checkout.
- [PR #247](https://github.com/iCog-Labs-Dev/cordial-f1r3node/pull/247)
  replaced the opaque ordering specification with executable `tauRef`.
  [PR #269](https://github.com/iCog-Labs-Dev/cordial-f1r3node/pull/269)
  proved prefix preservation under valid growth and
  [PR #308](https://github.com/iCog-Labs-Dev/cordial-f1r3node/pull/308)
  established the fork-exclusion results.
- On 2026-12-27, the [correspondence theorems](../../lean/LeanVerification/TauCorrespondence.lean)
  and [checked replay](../../lean/LeanVerification/Replay.lean#L414)
  resolved the remaining September 7 API gap for formal IDs. The
  [mapping](05b-proof-to-test-mapping.md) now links to the current declarations.
  The [Rust identity boundary](05a-trace-schema-and-instrumentation.md#adapter-and-formal-trust-boundaries)
  still applies.

The GitHub workflow contains the mutation gate, but no throwaway remote PR is
created by this repository command. A hosted branch-protection demonstration
is an external release/operations step, not part of local replay execution.
