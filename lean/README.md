# Lean verification of Cordial Miners and PoR

Lean proves properties of the consensus model and replays concrete Rust
executions against it. The proofs cover formal block IDs. The trace adapter
relies on Rust for digest and signature validation, and passing replay covers
only the executions captured.

- Start with the [finality and ordering guide](../docs/lean/04-kr4-finalized-leader-safety.md)
  for the assumptions behind the safety theorems.
- See the [trace schema](../docs/lean/05a-trace-schema-and-instrumentation.md)
  for event fields, fixtures and identity translation.
- Use the [proof-to-test mapping](../docs/lean/05b-proof-to-test-mapping.md#ordering-and-output)
  to follow `computeTau` through the complete-order check to `tauRef`,
  prefix preservation and fork exclusion.
- Use the [CI and triage guide](../docs/lean/05c-conformance-ci-and-triage-log.md)
  to diagnose a failing trace or update fixtures.

## Contributing

Start a focused branch from current `dev` and target `dev` for normal integration.
The [weekly promotion workflow](../.github/workflows/weekly-promotion.yml)
handles promotion from `dev` to `main` separately.

1. Read the relevant model in [LeanVerification](LeanVerification/) alongside
   the [Rust implementation](../crates/cordial-miners-core/src/). Import new
   proof modules from [LeanVerification.lean](LeanVerification.lean).
2. Complete the proofs without placeholders. Add regression cases for both
   accepted and rejected inputs when changing executable behavior.
3. Update the relevant guides and proof-to-test links. Identify assumptions,
   evidence from Rust executions and any missing scenarios.
4. Keep commits focused. Include theorem names, test results and an explanation
   of any fixture changes in the PR. Check the Lean workflow on the PR.

## Local checks

Install [elan](https://github.com/leanprover/elan) for the Lean version in
[lean-toolchain](lean-toolchain). Lake fetches Mathlib on the first build.
Rust replay also needs `nightly-2026-02-09` and the sibling checkout described
in [05c](../docs/lean/05c-conformance-ci-and-triage-log.md#reproducible-pipeline).
Run these [recipes](../Justfile) from the repository root.

```bash
just lean-build
just lean-check-sorry
just trace-conformance
git diff --exit-code -- lean/traces
```

The separate `sorry` check catches warnings that can leave `lake build` green.
For a faster rerun against existing fixtures, use `just trace-conformance-lean`.
The full gate also runs Rust tests, regenerates fixtures and checks that Lean
rejects a weakened Rust quorum threshold.

## CI triggers

The [Lean workflow](../.github/workflows/lean.yml) filters both events by path.
It runs for opened, synchronized or reopened PRs targeting `lean-q1`, `dev`
or `master`. Push runs are limited to `lean-q1` and `lean-q1-kr5-trace-replay`.
A push to a feature branch alone therefore gives no Lean CI result. Paths
include `lean/**`, `docs/lean/*.md`, the core and PoR crates, and selected
build, workflow and script files. See the workflow for the exact list.

## PoR slashing conformance

CI also runs the separate `just slashing-conformance` checks. These replay
production Rust fixtures through `SlashingRef` and test schema and result
mutations. They cover structural penalty transitions. Evidence authentication
and the rating/blend/clamp pipeline remain outside this check. See the
[versioned schema and trust boundary](../docs/lean/11-slashing-conformance.md).

## PoR reputation conformance

Run `just reputation-conformance` to recompute the candidate from raw ratings,
apply slashing and compare authorized weights. The [stage guide](../docs/lean/12-reputation-conformance.md)
covers arithmetic bounds, trusted inputs, fixture regeneration and a worked example.
