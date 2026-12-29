# Finalized history across one PoR weight change

[WeightEpoch.lean](../../lean/LeanVerification/WeightEpoch.lean) models one
cutover. The existing single-table prefix theorem concerns two views with the
same weights. Here the protocol first reconstructs the previously published
sequence using the original table. Only after checking it can the protocol
append blocks from a different table.

## Inputs and rejection rules

* `Snapshot` contains sorted, unique `(NodeId × Nat)` rows and a sorted
  list of permanently ejected identities. The rows identify the full table.
  Each weight fits in a Rust `u64` and at least one must be positive.
  An ejected identity must be present with weight zero. A zero alone does
  not establish ejection. Previously ejected identities must stay ejected.
* `Boundary` records the old and new snapshots, the effective wave, the old
  leader and the exact ordered list of sealed block identities. The sorted
  membership must match, including zero-weight entries. The old table is
  the trusted authorization baseline. As in [#268](https://github.com/iCog-Labs-Dev/cordial-f1r3node/issues/268),
  PoR supplies weights for an externally authorized set.
* `View` supplies a proof-valid blocklace, its complete domain, canonical
  tie-break keys, a positive wavelength and the shared leader schedule.
  `validate : View → Boundary → Except Error Unit` checks membership and
  snapshot validity, the presence and wave of the anchor, old-weight
  finality and exact equality with the old τ at that leader. Reordering
  even two elements fails the equality check.
* `replay : View → Boundary → Except Error Output` implements the core rule
  `effective > sealedWave`. Starting at the newest eligible final leader, it
  follows earlier **eligible** final leaders ratified with the new weights.
  Each must strictly descend from the seal. A conflicting branch fails with
  `leaderOutsideBoundary`. At each return, already emitted blocks are
  removed before sorting newly approved blocks. Sort failure is an error.
* `recover : View → Boundary → Boundary → Except Error Output` compares
  expected and stored records structurally, rejects conflicts and requires
  `effective = sealedWave + 1` before replay. This extra check follows
  [PorWeightEpochRecord::verify_replay](../../crates/cordial-f1r3node-adapter/src/por/epoch_record.rs)
  and the [#320 scenarios](../../crates/cordial-f1r3node-adapter/tests/test_weight_epoch_path.rs).
  A delayed boundary can be valid for core ordering and still fail durable
  recovery.

## What Lean proves

| Theorems | Statement and argument | Rust counterpart |
| --- | --- | --- |
| `decision_before`, `decision_activation`, `decision_from` | For any wave, finality equals the old-table computation below activation and the new-table computation from activation inclusive, by reduction of the selector. | `weighted_final_leader_for_wave`, `latest_weighted_final_leader_from` |
| `validated_history` | Successful validation entails compatible tables, a pre-activation final anchor, and an old plan that flattens to the seal. Each failed check returns an error. | `weighted_tau_at_leader`, `weighted_tau_after_epoch_boundary` |
| `extend_ancestry` | A successful recursive step is eligible and strictly descends from the sealed block, by the ancestry guard and observation equivalence. | `Blocklace::precedes`, `weighted_tau_from_epoch_leader` |
| `extend_prefix`, `replay_prefix` | Every successful output starts with the recomputed seal. Induction on the bounded leader recursion starts with the seal and composes prefixes through each fresh sorted append. | `weighted_tau_from_epoch_leader` |
| `no_eligible_leader` | A valid boundary and empty eligible search return the exact sealed sequence and old anchor by the empty branch of replay. | `weighted_tau_after_epoch_boundary` |
| `recover_same`, `recover_conflict`, `recovered_epoch` | Matching adjacent records replay identically. Distinct records fail equality. Success preserves the prefix by the replay theorem. | `PorWeightEpochStore::persist`, `PorWeightEpochRecord::verify_replay` |
| `ejected_zero`, `recovered_ejection` | On and after activation a recovered ejected validator remains a member. Adding it to any voter set contributes zero, by the finite sum insertion rule. | `authorized_validator_weights`, `weighted_ratifies` |

These are conditional safety results. A later DAG can invalidate an earlier
finality check, in which case replay refuses to publish. The caller must
provide the latest published seal, unpruned history, stable identities and
keys, a consistent schedule, and inputs within Rust's arithmetic bounds.
The projection assumes a verified source checkpoint, delay policy, durable
record and PoR ejection state. Rust checks the stored length and commitment
against reconstructed blocks. Lean compares full sequences. The proof does
not cover storage bytes, authentication, liveness, multiple cutovers or the
live host integration.

## Executable evidence

Run `just weight-epoch-conformance` from the repository root. The
[Rust test](../../crates/cordial-por/tests/weight_epoch_replay.rs) creates
small synthetic DAGs with a mock verifier, exports real authorized weights
and captures production `ComputeFinality` events during each core boundary
call. The [Lean runner](../../lean/weight_epoch_replay.lean) checks the exact
number and order of finality events against a fixed wave list for each case.
For example, `after` and `restart` require four calls in order `[1, 0, 3, 2]`.
The first two check the seal and its history. The next two check the new
head and its earlier eligible leader. The `past` and `membership` cases
must reject the boundary before making any finality calls.

Lean rebuilds a valid DAG, checks depths, recomputes the selected table
fingerprint, candidate and decision for each event, and compares the returned
anchor and every ordered block or the exact rejection variant. Fixture node
IDs are one byte and block digests are distinct. Fingerprints are trace
observations only.
The single-snapshot parser retains its positive-weight requirement.

The main fixture changes weights from `[9, 1, 2]` to `[1, 9, 0]` at wave 2.
With wavelength one, the wave 1 leader has 9 of 12 before the cutover and
only 1 of 10 under the wrong table. The wave 2 leader has 9 of 10 after
activation and only 1 of 12 under the old table. Both wrong choices reverse
finality. Wave 3 exercises recursive extension. Restart decodes a Rust PoR
state snapshot and attempts to restore the ejected validator's weight.
Lean checks the recovered projection against the pre-restart record.

Additional cases cover unchanged weights, an ejected scheduled leader whose
self-vote cannot finalize a wave, delayed activation, a three-round
wave, reordered history, past activation, changed membership, an unfinalized
seal and a fork. These finite comparisons complement the proofs. The
adapter's separate `test_por_weight_epoch_record` suite exercises the real
record store, reopen, conflicts and corruption.

The [mutation tests](../../scripts/tests/check_weight_epoch_replay.py)
drop each event individually and add one extra event to every case.
They also reorder or replace events without changing the count and check
for a wrong table, candidate, decision, order, anchor, restart output or error.
A passing run reports the following results.

```text
13 Rust/Lean epoch cases conform
50 altered epoch observations rejected
```
