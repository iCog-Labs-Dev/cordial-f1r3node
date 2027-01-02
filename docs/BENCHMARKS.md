# Benchmarking

Criterion measures component elapsed time. The separate multi-node harness measures
client-observed deploy completion under a specified offered load. Neither replaces
correctness, safety, or conformance testing. Prometheus/Grafana monitoring remains
outside this change.

## GitHub Actions measurements

Pull requests targeting `dev` or `main` run all four routine statistical
benchmark suites against GitHub's tested merge commit. The run is repeated
when a pull request is updated, and its artifacts contain the candidate
measurements and provenance. This automatic run does not compare a baseline;
use the manual two-commit workflow below for a same-runner comparison. Runs
measure component latency, not live multi-node finality.

Go to **Actions → Benchmarks → Run workflow** and select **main** under
**Use workflow from**. [GitHub requires write access and a workflow on the
default branch](https://docs.github.com/en/actions/how-tos/manage-workflow-runs/manually-run-a-workflow).
Keep the dispatch definition on the default branch (`dev`) and promote it
and the driver to `main` before running. The workflow rejects other branches.
Regular Rust CI still runs `scripts/benchmark.py --smoke` on pull requests
to `dev` and `main` and on pushes to `main`. Pushes do not start statistical runs.

1. Choose **consensus** for all `cordial-miners-core` targets, **por** for
   `cordial-por/reputation` and `cordial-f1r3node-adapter/por_checkpoint`,
   **weights** for `cordial-f1r3node-adapter/weight_epoch`, or **both** for all
   four suites. These use routine fixture sizes.
2. Leave both SHA fields empty for a single measurement of the dispatched
   `main` commit. To measure a specific commit, enter its full 40-character
   SHA in **candidate**. To compare, also set **baseline** to the earlier
   commit's full SHA. A baseline alone compares against the dispatched commit.
   Use trusted commits in the repository history that contain the selected
   targets and support the benchmark wrapper's `--output` option.
3. Click **Run workflow**. One Ubuntu 24.04 job measures the baseline first,
   then the candidate, with Rust `nightly-2026-02-09` and the same pinned
   `f1r3node-rust` revision. Each suite gets a fresh Cargo target directory.
4. Use the **Download benchmark reports and raw results** link in the run
   summary, or download `criterion-<group>-<run ID>-<attempt>` under
   **Artifacts** within 90 days. Extract the archive before opening HTML.
   Links inside the extracted Markdown and HTML reports are relative to the
   archive root; the run summary links to the artifact download rather than
   treating those archive-relative paths as hosted files.
   The upload runs after failures and retains generated diagnostics when
   available. If setup fails before `results/` exists, upload warns and the run
   summary reports that no artifact is available without replacing the failure.

`run.json` lists the revisions, workload selection, runner image and workflow
run. Each `candidate/<suite>/` and optional `baseline/<suite>/` contains
`metadata.json`, per-target logs and Criterion output. Open
`criterion/report/index.html` for the suite or inspect individual cases under
`criterion/**/new/`. The core memory probe writes its results to the log only.
If a benchmark fails, the workflow still attempts to upload partial results.
The `harness-config/<package>/<target>.jsonl` files retain configuration
records by actual Cargo benchmark target. Each suite directory also contains
`workload-config.json`, whose `target_coverage` lists the dynamically planned
targets from Cargo metadata. Every planned target must have a successful run
record and emit workload or standalone configuration metadata. Missing,
malformed, or empty target plans make the suite incomplete; legacy outputs
without a target plan are not accepted as complete runs.

The `workloads` section is keyed by Criterion `full_id`, with a SHA-256
fingerprint over Criterion identity/throughput, fixture mode, configured
measurement CLI options, saved sampling metadata, and the harness record.
Per-workload records are matched by `(group_id, function_id, value_str)`; the
parameter-only `tau_ordering/xsort` IDs use a null function ID plus their
value. Every emitted Criterion workload must have exactly one matching record,
and orphaned workload records make the suite incomplete. Records include
fixture parameters, batching/iteration mode, and effective group measurement
settings. They cover all ten core Criterion targets, PoR reputation, adapter
PoR checkpoint, and weight-epoch. Runner, hardware, and toolchain metadata
remain separate from the workload fingerprint.

The non-Criterion `tau_ordering_memory` target is stored separately in the
manifest's `standalone` section. It records the effective wave and fork inputs,
graph shape, and one-shot wall-clock/allocator/RSS method; it is not a Criterion
comparison workload. Group-level records are never used as workload fallbacks.
Criterion 0.5.1 does not save group-local warm-up or measurement durations in
its result files, so those settings are captured directly from the harness.

Every run publishes `summary.md` as an artifact and writes the workload table
to the GitHub Actions step summary. A candidate-only run reports median values
and configuration fingerprints; a two-commit run also writes `comparison.md`
at the archive root with the same comparison records as `comparison.html`.
Pairwise tables show a readable workload label and its complete Criterion ID,
baseline and candidate medians, absolute and percentage changes, fingerprints,
status, and links to artifacts under the correct baseline or candidate run.

The comparison run also produces `comparison.html`, with baseline and candidate
fingerprints and explicit reasons for non-comparability. Changed or missing
fingerprints/workloads and failed or incomplete suites show no calculated
difference or percentage. Matching measurements are classified as improvements
(lower/faster latency), regressions (higher/slower latency), or no change in both
the Markdown and HTML comparison tables.

Comparisons match full Criterion IDs within each suite and show differences
only when both workload fingerprints are present and identical and both
measurements are finite, non-negative values. A change from 100 ns to 110 ns is
+10 ns (+10%, regression/slower); a decrease is an improvement/faster. A zero
baseline still has an absolute difference and direction, but its percentage is
unavailable. Changed fingerprints are labeled `configuration
changed`; missing workloads, fingerprints, or valid measurements are marked
non-comparable and receive no difference or percentage. Unavailable or
out-of-range percentages are omitted rather than rendered as non-finite values.
If either suite failed or is incomplete, that suite remains excluded from
comparison. Per-suite HTML reports display the full fingerprint and link to the
workload configuration manifest so readers can verify what was measured.

Comparison measurements remain nanoseconds internally. In the pairwise
Markdown and HTML tables, baseline, candidate, and absolute difference use one
appropriate unit per row (`ns`, `µs`, `ms`, or `s`), printed beside every value.
Percentage change is displayed separately as a percentage. Values retain up to
12 significant digits so small but real changes are not hidden by fixed decimal
rounding. Status is explicit: **Improved (faster)**, **Regressed (slower)**,
**Unchanged**, or **Non-comparable** with the reason. A zero-baseline row can
still be improved or regressed by its absolute difference while its percentage
is marked unavailable.

The comparison report includes commit, run time, benchmark configuration,
Rust toolchain and Cargo versions, runner, platform, and CPU details when
recorded. Missing fields are shown as unavailable rather than inferred.
Per-row artifact links are resolved from each run's existing files and remain
role-scoped: Criterion HTML, raw estimates/samples and identity, run metadata,
workload configuration, and target logs link to the baseline or candidate
directory that produced them. The overview links remain available when a
particular workload artifact is missing. Runner noise and execution order can
affect results. Latency differences are informational and never fail the job.
Build, fixture, coverage, and measurement errors still fail it.

Pairwise reports group the original workload records into **Consensus**,
**PoR reputation**, **PoR checkpoint integration**, and **PoR-to-Consensus
end-to-end latency**. The last group contains only
`weight_epoch/end_to_end/ratings_to_ordering` and
`weight_epoch/end_to_end/ratings_to_new_finalization`; other weight-epoch
measurements remain separate in an explicitly labeled appendix. The standalone
`tau_ordering_memory` probe is excluded from Criterion aggregation. Grouping
does not average or sum distinct workloads: each row retains its complete
Criterion ID, median measurement, configuration fingerprints, and comparison
status. Measurements are displayed in the selected per-workload unit while
remaining nanoseconds internally.

The **PoR checkpoint integration** and **weight_epoch** adapter benchmark
categories have been validated using fixtures, but actual benchmark execution
remains unverified. This is due to a pre-existing API mismatch in the sibling
`f1r3node-rust` dependency. It is unrelated to the current benchmark-report
changes; the report and fixture validation behavior should not be interpreted
as live adapter measurements.

## Requirements and modes

Run from the repository root in Ubuntu/WSL. Use the repository's Rust toolchain,
the sibling `../f1r3node-rust` checkout required by workspace path dependencies, and
`protoc` for adapter builds. Python tools use Python 3.10+ and the standard library.
The live harness also requires Docker CLI access to the containers being measured.

The wrapper records the actual dependency path, commit, and dirty state. Missing
tools/checkouts are recorded as failed provenance commands instead of crashing
before metadata can be written. Cargo still requires the checkout configured by
the workspace's path dependencies. General dependency setup and compiler
requirements are maintained separately from this benchmark update.

Routine measurement fixtures are the default. `--large` sets `CORDIAL_BENCH_LARGE=1`.
`--smoke` sets `CORDIAL_BENCH_SMOKE=1` and passes Criterion's `--test`: it checks
every workload family on smaller fixtures, without warmup or statistical sampling.
It retains fixture assertions and real signature verification. Validation uses
8/16-block histories; other shared fixtures use their smallest default size.
Traversal uses 100 blocks/four validators, proposals four validators, translation
0/10 deploys, application replay 10 events, and optional RSpace execution one deploy.
Routine signed-validation measurements use 16/32-block histories for four
validators and 20/40-block histories for ten validators (rounded up to complete
rounds). The 100, 1,000 and 4,000-block histories are explicitly selected with
`--large` because strict validation scales steeply with history depth. Smoke
mode uses 8/16 blocks.
Other benchmark families retain their documented routine sizes.

The legacy `-- --test` command enables the same reduced mode. Direct
`cargo bench ... -- --test` also reduces fixtures. Smoke and `--large` cannot be
combined in the wrapper. Smoke IDs may differ from measurement IDs; smoke runs
do not create performance baselines. An exact filter ending in `/100$`, for
example, will not match the 8/16-block smoke validation fixtures.
Real RSpace execution is independently opt-in with `--rspace`, which sets
`CORDIAL_BENCH_RSPACE=1`. Enabling large fixtures alone never bootstraps RSpace.
Without the wrapper, set those environment variables explicitly.

## Compile, smoke-check, and measure

Run these checks against the exact source and dependency revisions intended for
the PR. A successful ordinary smoke run excludes the opt-in RSpace execution
path and does not establish a statistical performance baseline.

```bash
# Formatting and compilation
cargo fmt -p cordial-miners-core -p cordial-por -p cordial-app-runtime -p cordial-f1r3node-adapter -p cordial-f1r3space-adapter -- --check
cargo bench --workspace --no-run

# Run fixture preflight assertions without Criterion statistical measurements
python3 scripts/benchmark.py --smoke

# First check the formerly slow target alone
python3 scripts/benchmark.py --smoke --package cordial-miners-core --bench block_validation

# Offline benchmark-runner regression checks; never launch Cargo or benchmarks
python3 -m unittest discover -s scripts/tests -p 'test_benchmark.py'

# Offline load-harness behavior tests; no nodes or Docker are contacted
python3 -m unittest discover -s scripts/tests -p 'test_multi_node_load.py'

# Existing crate correctness suites
cargo test -p cordial-miners-core -p cordial-por -p cordial-app-runtime
cargo test -p cordial-f1r3node-adapter --tests

# Relevant lint checks (compile targets but do not execute them)
cargo clippy --workspace --all-targets --no-deps -- -D warnings

# Measure all four component packages, retaining console logs and provenance
python3 scripts/benchmark.py

# Select a package/target
python3 scripts/benchmark.py --package cordial-miners-core --bench block_validation

# Explicit expensive graph/storage workloads
python3 scripts/benchmark.py --large --package cordial-f1r3node-adapter --bench lmdb_persistence

# Real interpreter/genesis preflight, then measurement
python3 scripts/benchmark.py --smoke --rspace --package cordial-f1r3node-adapter --bench execution
python3 scripts/benchmark.py --rspace --package cordial-f1r3node-adapter --bench execution
```

The first smoke run can still spend significant time compiling optimized binaries.
With those binaries cached, smoke mode should avoid the previous large-graph
validation stall; its elapsed time has not yet been measured. The runner prints
each target before launching it, flushes logs continuously, and records a running
target in metadata before setup starts. Ctrl+C stops Cargo and its benchmark
children and records an interrupted result. On Ubuntu/WSL, run the wrapper in
the foreground so it receives the terminal interrupt.

Genesis setup may take tens of seconds, and the real interpreter benchmark uses
temporary LMDB storage. It signs funded development-key deploys, replays from the
same genesis pre-state, checks successful processing and reproducible post-state,
and measures the production RSpace adapter. It is not a sustained-chain benchmark.

## Coverage and measurement boundaries

| Target | Cases and default inputs | Measured work |
| --- | --- | --- |
| core `block_validation` | Four-validator histories of 16/32 blocks and ten-validator histories rounded to 20/40 blocks (8/16 smoke; 100/1,000/4,000 large); signed default/strict, signature-disabled comparison, raw hash/verify primitives, isolated accept/reject checks, insertion variants, rejection scenarios and buffered retry | Production validation including Secp256k1 when enabled; raw crypto primitives; `Blocklace::insert` and `validated_insert` into fresh history; buffered retry after setup |
| core `ratification` | 1/3/10 waves; 4/10/50 validators; Uniform/Skewed/LongTail/Boundary weights; cold/warm ancestor index; approval, ratification, super-ratification, supermajority and outcome scenarios | Public approval, weighted/unweighted ratification, certificate and supermajority calls; weighted snapshot and memo construction included; index rebuild on cold runs |
| core `leader_lookup` | Existing 1/3-wave uniform/skewed lookup plus 1/3/10 waves, 4/10/50 validators, LongTail/Boundary weights, unweighted baseline, per-wave/certificate, backward-scan and rejection scenarios; warm/cold index | Latest and per-wave weighted/unweighted leader lookup, certificates and backward scan; expected identities checked before timing |
| core `tau_ordering` | 1/3/10 waves; 4/10/50 validators; cold/warm cache; new block, new finalized wave, retained-reference checkpoint, changed weights; pending/finalized future-only epochs; actual reclamation and subsequent finalized wave on 2/3 waves; sort 50/500 blocks; plus Uniform/Skewed/LongTail matrix, repeated suffix queries and first suffix call after DAG extension | Ordering after a change; weighted snapshot/memo construction; mutations, DAG rebuilds, suffix prefix/anchor and cache warming are setup |
| core `height_bootstrap` | 100/1,000 blocks, strict or retained window | Actual Blocklace ingestion; canonical content preserved; no benchmark-local mirror or sort |
| core `dag_traversal` | 100/1,000 deep; 4/10/50 validators across exactly 11 layers | Inclusive ancestry, reachability and closure |
| core `proposer_selection` | 4/20/100 validators, five layers | Predecessor selection and BlockContent assembly; payload clone included, hashing/signing excluded |
| core `consensus_scenarios` | 3/9/30 layers plus a 4/10/50-validator matrix: sparse references, missing leader, equivocation, insufficient support, Boundary under/over threshold and dominant/negligible equivocator stake; uncached/warm/cold ordering and pending-parent arrival | Weighted ordering on non-ideal graphs; snapshot/memo construction included; delayed arrival and cache construction are setup |
| core `pruning_gc` | 3/10 waves; three growth/checkpoint cycles for retained-reference and reclaimable graphs | Checkpoint operations and periodic growth; retained payload and Linux process RSS/HWM logged outside timing |
| core `deploy_pool` | 100/1,000 deploys | Batch admission, ancestry-filtered selection, expiry pruning; bookkeeping signatures are synthetic IDs |
| adapter `ordered_output` | 100/1,000 identities; append 10; snapshots of 24/72 blocks with equal content across four creators | Publication, access/encoding/construction, and production snapshot decoding/indexes/ordering/translation |
| adapter `block_translation` | 0/10/100/500 deploys; separately 10 deploys with 1/4 signed-proof authorization carriers | Model conversion/internal serialization and hashing; no signature verification, wire byte encoding, transport or execution |
| adapter `startup_recovery` | 100/500-block imports; persisted future epochs with 30/90 retained blocks, sealed and later heads | Production mirror imports; LMDB window lookup; epoch file reopen/read/checksum validation, replay and installation |
| adapter `lmdb_persistence` | 100/500 blocks at 256 bytes; separately signed 100-block recovery; three checkpoint cycles | Real per-block transactions, warm lookups, production sorting/recovery/startup, durable growth/cursor commits |
| adapter `execution` | Opt-in 1/10 deploys | Real Rholang execution and post-state replay, including translation, signature checks and storage |
| adapter `por_checkpoint` | Four validators, 36 signed blocks, first 16-block finalized checkpoint, 1/2 equivocators | Signed rating authentication, finalized penalty authorization, penalty replay and v3 checkpoint reputation audit |
| adapter `weight_epoch` |4/10 validators (4/10/22 large); no-change, update, skewed update, 1/2 excluded equivocators; 2/6 further waves (2/6/12 large); 1, half or all ratings per rater (4/10 validators, 22 large); immediate activation with the live ordering cache (unsigned history: activation currently rejects signed blocks) | Penalty admission, reputation transition, weight snapshot, epoch record, durable writes, installation, finality and tau around activation, and ratings-to-ordering and ratings-to-new-finalization end to end; block delivery and rating transport are simulated |
| PoR `reputation` | 10/100 participants, sparse and dense ratings, uniform and skewed scores | Batch and matrix construction, normalization, Liquid Rank, replay, penalties, state updates and weight export |
| app `event_processing` | 100/1,000 finalized events, four apps, every fifth rejected | Routing, duplicate checks, receipts, cursor and replay; local app counts bytes rather than implementing business logic |

Large mode extends sizes in the shared fixtures; the exact numeric benchmark IDs
and configuration are retained in logs. Existing traversal, proposal and translation
cases are already bounded and do not change with large mode. RSpace large mode
also measures 32 deploys per block.

Inputs, keys, signatures and expected outcomes are constructed/verified before
timing. Validation constructs fixtures inside Criterion's selected-case callback,
before the iteration loop, so filtered-out validation cases perform no setup or
preflight validation. Mutable graphs and containers use `iter_batched_ref` so fixture destruction
is outside timing. The replaced *old* output prefix is destroyed during publication,
which is part of the production update operation. Owned results returned to
Criterion are dropped after the timed routine where the selected iteration API
supports that; read-loop operation costs can include returned-value disposal.
Sustained growth includes block cloning, payload ownership, checkpoint-prefix
materialization and per-block writes because those are part of the workload.

Shared graph/crypto fixtures live in `cordial-miners-core/src/bench_support.rs`
behind the optional `bench-support` feature. Benchmark consumers enable this
feature through development dependencies; normal builds leave it disabled.
The execution benchmark keeps its genesis setup inside `execution.rs` and calls
public host genesis/storage/runtime APIs, with temporary LMDB storage retained
until the benchmark exits. No separate fixture crate or setup folder is needed.

Graph fixtures explicitly use a non-cryptographic verifier; signed validation and
signed recovery are separately named. HashMap iteration remains randomized by Rust;
fixed fixture inputs do not eliminate all process-to-process variability.

Checkpoint growth cases distinguish two reference patterns. Fully populated
four-validator rounds keep older ancestors referenced by checkpoint peers; these
cases assert zero removals and retain 12 blocks per wave. Reclaimable cases have
one rotating leader at each wave boundary and four validators in each following
round. After each checkpoint, all earlier waves can be reclaimed, leaving the
latest nine-block wave. Preflight checks assert exact removed/retained counts and
the final checkpoint. The LMDB variants retain all disk records while pruning
only the in-memory graph; throughput uses the actual persisted block count.
Memory reporting still includes saved ordering prefixes and allocator retention,
so nine retained blocks does not imply bounded total process memory.

The pruning case names now include the reference pattern. Establish new baselines
for these cases; their growth fixtures differ from the original suite.

The ordering target also measures `checkpoint_retained_references` separately
from `pruning_reclaims_history`. The latter warms the ordering cache, reclaims
exactly `9 * (waves - 1)` blocks during setup, and checks that cached and uncached
ordering preserve the full finalized prefix. Only the first ordering call after
reclamation is timed. `new_finalized_leader_after_pruning` then appends another
wave during untimed setup and checks the resulting order against an unpruned
reference DAG, including preservation of the saved prefix.

The direct pruning fixture selects the rotating leader for its checkpoint wave
and proves weighted finality before calling the low-level pruning API.
`weight_change` measures raw cache invalidation. The separate
`future_weight_epoch_pending` and `future_weight_epoch_finalized` cases call
production `weighted_tau_after_epoch_boundary`, preserving the old sealed prefix
when the next wave is pending and extending it when a new leader is final.
Boundary checks and epoch ordering are timed; graph construction and weight-table
preparation are excluded. These fixtures have full participation under both weight
tables; they do not cover a finality outcome that changes solely because of weights.

### Proof of Reputation latency

Run both targets from the repository root in Ubuntu/WSL. Remove `--smoke` from
each command to collect Criterion measurements.

```bash
python3 scripts/benchmark.py --smoke --package cordial-por --bench reputation
python3 scripts/benchmark.py --smoke --package cordial-f1r3node-adapter --bench por_checkpoint
```

The `por` cases use 10 participants in smoke mode, 10 and 100 by default, and
also 1,000 with `--large`. In IDs such as `n100_k4_skewed`, `n` counts participants
and `k` counts distinct raters per recipient. Each recipient gets four maximum
scores (uniform) or one maximum and three minimum scores (skewed). The dense
skewed case uses every other participant as a rater, capped at 100 participants
to bound memory. Inputs arrive grouped by rater offset across recipients.
These changed inputs and IDs require fresh baselines.

All computation cases use the default PoR configuration, equal starting weights
and 70-byte placeholder signatures. Setup checks canonical ordering, normalized
scores, expected row sums and the blended, clamped reputation of every recipient.
The first seven cases below report throughput in input ratings. State and weight
cases report participants. Criterion's ordinary iteration loop includes dropping
the returned result. The batched loops for batch construction and state updates
exclude input cloning and final result disposal.

| Case | Timed work and fixture |
| --- | --- |
| `rating_batch` | Validate, sort and reject duplicates in an owned vector of unsorted ratings. |
| `rating_matrix` | Clone a prepared canonical batch, check rounds, sort and check for duplicate cells. |
| `normalization` | Normalize scores per recipient from a prepared matrix. |
| `liquid_rank` | Look up prior weights and compute contributions from a prepared normalized matrix. |
| `transition_replay` | Replay from borrowed ratings through batching, matrix construction, normalization, rank, blend and clamp. No penalties or state mutation. |
| `carry_forward_replay` | Replay skewed four-rater inputs with the last 10% of participants absent on both sides. Their prior weights must remain unchanged. |
| `inactivity_replay` | Replay those same inputs with one missed round per absent participant, including event commitment, validation and 1% decay. The host supplies the events. |
| `penalties/slash/{base,full}` | Select the penalty tier and calculate the surviving balance for 30/100 and 31/100 equivocating weight. Evidence verification and ejection are excluded. |
| `penalties/inactivity_decay` | Calculate a single balance after one missed round. |
| `apply_reputation_vector` | Apply the precomputed inactivity result to a fresh copy of round-zero state with one permanent ejection. Includes vector validation, ejection preservation and replacement of the old entries. |
| `reputation_weights` | Build the active map from the updated state, omitting the ejected key. |
| `authorized_validator_weights` | Project the updated state onto all participants, retaining the ejected validator with zero weight. |

The adapter's `por_checkpoint/authenticate_ratings/<rating count>` uses the
signed ratings from the four-validator checkpoint exchange with one offender.
Each iteration calls `validate_checkpoint_signed_rating` on every record,
including policy checks, canonical v2 payload encoding, Blake2b-256 hashing
and Secp256k1 verification. Preflight accepts the original ratings and rejects
a changed checkpoint hash. Finalization, signing, exchange, batch construction,
penalty authorization and reputation computation are outside this timer.

### Consensus workloads (#317)

The #317 workloads extend the core suite without changing existing benchmark IDs
or fixtures. Fixtures, keys, signatures, witness sets, expected decisions and
rejection errors are constructed and asserted before timing; heavy fixtures use
`OnceCell` so filtered-out cases do no setup. Public weighted APIs construct
`WeightSnapshot::from_bonds` and a fresh memo on each call, and that work is
included in the timed region. Weight distributions do not affect block-validation
cost beyond bond-key lookup; validation cost is controlled by `ValidationConfig`
and DAG shape.

Ten-validator signed-validation histories are rounded up to complete rounds via
`history_len`. Routine Criterion IDs therefore use `/20` and `/40` instead of
`/16` and `/32`; four-validator IDs remain byte-identical. Large ten-validator
histories use `/20`, `/40`, `/100`, `/1,000` and `/4,000`.

New #317 groups use reduced routine-mode Criterion settings (10 samples, 250 ms
measurement and 250 ms warm-up) so the full core suite fits the `benchmarks.yml`
budget. `--large` keeps 20 samples and 2 s measurement (10 samples for heavy
v50/10-wave cases), and smoke mode remains fixture-only. Routine mode keeps the
Uniform and Skewed weight distributions; LongTail and Boundary run only in
`--large` and smoke mode except where a distribution changes a decision:
`ratification/supermajority` keeps Boundary, `ratification/scenarios` keeps its
explicit boundary cases, and `consensus_scenarios/matrix` keeps its explicit
Boundary under/over and dominant/negligible-stake scenarios.

| Target / group | Workload and dimensions | Timed region | Setup and preflight | Scenario coverage |
| --- | --- | --- | --- | --- |
| `block_validation/primitives` | `block_hash` and Secp256k1 `verify` on a fixed 256-byte payload; independent of DAG size | One hash or signature verification | Key, payload, hash and signature construction; verification assertion | None |
| `block_validation/checks_isolated` | Four-validator histories 16/32 and ten-validator histories 20/40 (8/16 smoke; 100/1,000/4,000 large); 4/10 validators (4 smoke); accept cases `floor`, `hash_only`, `signature_only`, `sender_only`, `closure_only`, `chain_axiom_only`, `cordial_only` plus `_reject` cases for every check except `floor` (routine/smoke reject cases use 4 validators and the smallest smoke or routine histories; `--large` covers all sizes and validators) | One `validate_block` call on exactly the candidate asserted in preflight: the good candidate for accept cases, the mutated candidate for reject cases | Shared signed base DAG and candidate; accept cases assert validity on the timed candidate and reject cases assert the exact expected `InvalidBlock` variant on the timed mutated candidate; `floor` exercises only the mandatory identity-collision and missing-predecessor scans | Per-check acceptance and rejection paths |
| `block_validation/insertion` | Four-validator histories 16/32 and ten-validator histories 20/40 (8/16 smoke; 100/1,000/4,000 large); 4/10 validators (4 smoke); raw `FixtureVerifier`, raw `Secp256k1Scheme`, validated graph-only (signature disabled) and existing validated signed insertion | One insertion into a freshly rebuilt history | History rebuild with `FixtureVerifier`, candidate preparation and preflight insertion assertion | None |
| `block_validation/scenarios` | Four-validator histories 16/32 and ten-validator histories 20/40 (8/16 smoke; 100/1,000/4,000 large); 4/10 validators (4 smoke); missing parent, equivocation, hidden equivocation, unknown sender, invalid signature, invalid content hash | One `validate_block` call on a rejection fixture | Signed candidate/fork and DAG construction; exact production error assertions | Missing parent, equivocation (including hidden fork) and malformed-block rejection |
| `block_validation/missing_parent_buffer` | Four-validator histories 16/32 and ten-validator histories 20/40 (8/16 smoke; 16/32/100/1,000 large); 4/10 validators (4 smoke); `retry_resolves`, `retry_still_missing`, `retry_rejects_equivocation` | One `PendingBlockBuffer::retry_buffered_blocks` call | Rebuild history, insert any arrived parent, buffer the candidate with known missing predecessors; preflight outcome assertion | Missing parent and equivocation after parent arrival |
| `ratification/approval` | Waves 1/3/10; validators 4/10/50; observed, unobserved and equivocated `approves`, `approving_blocks`, and `weighted_approving_creators` (Uniform/Skewed routine; all distributions smoke/large); warm/cold ancestor index | One public approval query | DAG, witness set, bonds and expected booleans; index warming; cold rebuilds the `Blocklace` per iteration | Equivocated target; weighted creator sets |
| `ratification/ratification` | Waves 1/3/10; validators 4/10/50; Uniform/Skewed routine and LongTail/Boundary smoke/large; round-2 positive and round-1 negative ratifiers for `ratifies`, `weighted_ratifies` and `weighted_ratifies_certificate`; warm/cold index | One public ratification or certificate call; weighted calls include snapshot and memo construction | DAG, leader, ratifier, bonds and certificate/finality cross-checks; index warming | Positive and negative ratifier outcomes |
| `ratification/super_ratification` | Waves 1/3/10; validators 4/10/50; Uniform/Skewed routine and LongTail/Boundary smoke/large; wave-0 witness set for `super_ratifies`, `weighted_super_ratifies` and `weighted_super_ratifies_certificate`; warm/cold index | One public super-ratification or certificate call; weighted calls include snapshot and memo construction | DAG, witness set, bonds and production-finality cross-checks; index warming | Full participation, insufficient support and equivocation |
| `ratification/supermajority` | Validators 4/10/50; Uniform/Skewed/Boundary routine (LongTail smoke/large); creator subsets of 1, one third, two thirds and all validators | One `is_weighted_supermajority` call, including `WeightSnapshot` construction | Creator set and bond table; strict-rule assertion | None |
| `ratification/scenarios` | Validators 4/10/50; `full_participation`, `insufficient_support`, `equivocating_leader`, `boundary_without_last`, `boundary_with_last` | One `weighted_super_ratifies` call on a prepared DAG | Scenario DAG, witness set and bonds; certificate and finality assertions | Insufficient support, equivocation and exact two-thirds boundary |
| `leader_lookup/distributions` | Waves 1/3/10; validators 4/10/50; LongTail and Boundary weights (smoke/large only; routine Uniform/Skewed is covered by the existing groups); warm/cold ancestor index | One `latest_weighted_final_leader` call; weighted snapshot construction included | DAG, bond map, rotating leader and structural expected identity | None |
| `leader_lookup/unweighted` | Waves 1/3/10; validators 4/10/50; Uniform weights; warm/cold ancestor index | One `latest_final_leader(n, f)` call | DAG, structural expected identity and weighted/unweighted equality check | None |
| `leader_lookup/by_wave` | Waves 1/3/10; validators 4/10/50; first and last wave; warm/cold index (index-free `leader_block_for_wave` warm only) | One `leader_block_for_wave`, `weighted_final_leader_for_wave`, `is_weighted_final_leader` or `weighted_final_leader_certificate` call | DAG, bonds and structural leader/certificate assertions | None |
| `leader_lookup/scan_depth` | Validators 4/10/50; tail waves 1/3/10; lagging DAG with only wave 0 final versus a fully supported DAG of the same wave count; warm/cold index | One `latest_weighted_final_leader` call | Both DAGs, expected wave-0/newest identities and weighted/unweighted equality | Insufficient-support tail causing backward scan |
| `leader_lookup/scenarios` | Validators 4/10/50; one-wave `missing_leader`, `equivocating_leader`, `insufficient_support`; warm/cold index for latest lookup and warm-only index-free `leader_block_for_wave` | One lookup call on a rejection fixture | DAG, bond map and structural `Some`/`None` assertions | Missing leader, equivocation and insufficient support |
| `tau_ordering/matrix` | Waves 1/3/10; validators 4/10/50; Uniform/Skewed routine and smoke, LongTail large only; unweighted `tau`, `weighted_tau`, warm/cold `weighted_tau_with_cache`, `weighted_tau_suffix_with_cache` as `_suffix_repeat` (repeated query on a warm extended-DAG cache), `_incremental` (first call after extending a previously warmed DAG; 4 validators in routine/smoke, all sizes in large) and `_cold` (empty cache on the extended DAG) | One public ordering call; weighted calls include snapshot and memo construction | DAG, bonds, expected ordering, suffix prefix/anchor, previous/extension blocks and warmed cache; per-iteration previous-DAG rebuild, cache warming and extension are untimed; cached/uncached equality, extension invalidation, uniqueness and topological checks | None |
| `consensus_scenarios/matrix` | Validators 4/10/50; three-round sparse, missing-leader, equivocation and insufficient-support graphs across Uniform/Skewed routine and smoke and LongTail large only, plus Boundary under/over two-thirds and dominant/negligible-stake equivocation; uncached/warm/cold ordering | One `weighted_tau` or `weighted_tau_with_cache` call; weighted snapshot and memo construction included | Scenario DAG, bonds, expected finality/emptiness, cached/uncached equality and topological checks; warming and cold cache creation untimed | Missing leader, insufficient support, equivocation and weight-sensitive boundary/stake variants |
| `consensus_scenarios/pending_parent` | Validators 4/10/50; missing parent withheld, candidate buffered with `PendingBlockBuffer`, parent arrives and support blocks are inserted during setup | First `weighted_tau_with_cache` call after parent arrival, with a fresh `OrderingCache` | Buffered retry, parent/support insertion and cache creation; preflight checks pre-arrival ordering is a prefix of post-arrival ordering and cached equals uncached | Missing parent |

#### Timing boundaries

Heavy fixtures use `OnceCell` so filtered-out cases perform no setup. Unless
stated otherwise below, key derivation, fixture construction, signing, graph
construction, bond maps, expected decisions and preflight assertions are
untimed setup.

- `block_validation`: `validate_*` and `checks_isolated` time only one
  `validate_block` call on a prepared DAG and a genuinely signed candidate.
  `checks_isolated` enables exactly one `ValidationConfig` toggle; `floor`
  disables all toggles and measures only the mandatory identity-collision and
  missing-predecessor scans. Each accept case times validation of the same good
  candidate asserted valid in preflight, and each non-`floor` check also has a
  `_reject` case whose preflight asserts the exact `InvalidBlock` variant on
  the same mutated candidate passed to the timed closure. `validate_block`
  collects errors without short-circuiting in order: content hash, signature
  (skipped only for an empty signature), sender, closure (missing predecessors
  are always computed; the error is emitted only when `check_closure` is
  enabled), mandatory identity-collision, chain axiom (only when enabled and no
  predecessors are missing; stops after the first conflicting block), and
  cordiality (only when enabled and no predecessors are missing; can emit
  `NotCordial` followed by `HiddenEquivocation`). Reject cases are limited to
  4 validators and routine-mode sizes in routine mode, the smallest smoke
  history in smoke mode, and all sizes and validators only in `--large`.
  `primitives` times only `crypto::block_hash` or
  `crypto::verify` on a fixed 256-byte payload, independent of DAG size.
  `insertion` times one insertion into a freshly rebuilt history (history
  reconstruction is setup): `FixtureVerifier` exercises `Blocklace::insert`
  without cryptography (closure check and commit only), `Secp256k1Scheme` adds
  signature verification, and `Blocklace::insert` does not run hash, sender,
  chain-axiom or cordial checks; `validated_insert` runs the configured checks
  before insertion. `scenarios` times one `validate_block` on a prepared
  rejection fixture. `missing_parent_buffer` times only
  `retry_buffered_blocks`; rebuilding the fresh history, inserting any arrived
  parent and buffering the candidate are setup.
- `ratification`: every timed function is a direct call to a public consensus
  API on a prepared DAG. Public weighted APIs construct
  `WeightSnapshot::from_bonds` and a fresh memo on every call; that work is
  included. Unweighted `ratifies` pays one `observe()` closure per ratifier,
  and `approving_blocks` pays one `approves()` per block in the DAG. Cold
  rebuilds a fresh `Blocklace` per iteration so the first call builds the
  ancestor index; warm uses a prepared blocklace whose index was built by one
  untimed `approves` call. Rebuilding is setup. `supermajority` includes
  `WeightSnapshot` construction inside each call; `scenarios` time one
  `weighted_super_ratifies` call on a prepared DAG.
- `leader_lookup`: latest and weighted per-wave lookups time only the public
  lookup on a prepared DAG. `leader_block_for_wave` is index-free and measured
  warm only. Weighted per-wave lookups include ancestor-index construction on
  cold runs and reuse the prepared index on warm runs. Cold rebuilds a fresh
  `Blocklace` per iteration with `iter_batched_ref`; rebuilding and destruction
  are setup. Warm uses the prepared DAG whose ancestor index was built by
  preflight approval/finality calls. Weighted lookup APIs construct
  `WeightSnapshot::from_bonds` and a fresh ratification memo on every call;
  both are timed. `scan_depth` compares a full wave 0 followed by
  insufficient-support tail waves (backward scan to wave 0) with a same-sized
  fully supported DAG (early exit at the newest wave); `scenarios` uses
  one-wave fixtures.
- `tau_ordering/matrix`: `weighted_tau` and unweighted `tau` time only the
  public ordering call on a prepared DAG. `weighted_tau_with_cache` warm reuses
  an `OrderingCache` populated by an untimed preflight call; cold builds a
  fresh `OrderingCache` per iteration with `iter_batched_ref`, so cache
  construction and destruction are untimed. Cache state here means
  `OrderingCache` cold/warm, not ancestor-index state: the prepared `Blocklace`
  ancestor index is warmed by untimed preflight ordering calls and cold cases
  rebuild only the `OrderingCache`. For `weighted_tau_suffix_with_cache`,
  `_suffix_repeat` reuses a cache populated by one untimed suffix call on the
  already-extended DAG, so it measures repeated queries rather than first-call
  work. `_cold` uses an empty `OrderingCache` on the extended DAG per
  iteration. `_incremental` uses `iter_batched_ref(..., PerIteration)`: setup
  rebuilds the previous DAG, warms `OrderingCache` with
  `weighted_tau_with_cache`, extends that DAG with the next wave, and then the
  timed region is the first `weighted_tau_suffix_with_cache` call after the
  extension. Preflight checks that the first result equals uncached
  `weighted_tau` on the extended DAG and starts with the previous prefix, that
  the cache held entries before extension and the DAG generation changed, and
  that a second call on the same cache returns the same ordering. Routine and
  smoke modes keep `_incremental` to 4 validators; `--large` covers all matrix
  sizes. Public weighted APIs include `WeightSnapshot::from_bonds` construction
  and fresh memo allocation in the timed region.
- `consensus_scenarios/matrix`: times only the public `weighted_tau` call
  (uncached) or `weighted_tau_with_cache` call. Warm reuses an `OrderingCache`
  populated by one untimed cached call; cold builds a fresh cache per iteration
  with `iter_batched_ref`, so construction and destruction are untimed. Cache
  state here means `OrderingCache` cold/warm, not ancestor-index state: the
  shared `Blocklace` ancestor index is warmed by preflight ordering calls and
  cold cases rebuild only the `OrderingCache`. `pending_parent` rebuilds a
  fresh `Blocklace` per timed iteration in setup, so the first timed ordering
  call also builds that DAG's ancestor index; parent arrival, buffered-block
  retry, support insertion and fresh-cache creation are setup, and the timed
  region is the first cached ordering call after the missing parent arrives.
  Weighted public APIs construct `WeightSnapshot::from_bonds` and fresh memos
  inside the timed region.

`Blocklace::insert` runs the injected verifier and closure check, but does not run
hash, sender, chain-axiom or cordial validation. The insertion group therefore
separates pure graph insertion (`FixtureVerifier`) from graph insertion plus
signature verification (`Secp256k1Scheme`) and from `validated_insert`, which runs
the configured validation checks before insertion.

Use these commands to smoke-check or baseline the new workloads:

~~~bash
# Fixture assertions only; no statistical measurements
python3 scripts/benchmark.py --smoke --package cordial-miners-core --bench block_validation
python3 scripts/benchmark.py --smoke --package cordial-miners-core --bench ratification
python3 scripts/benchmark.py --smoke --package cordial-miners-core --bench leader_lookup
python3 scripts/benchmark.py --smoke --package cordial-miners-core --bench tau_ordering
python3 scripts/benchmark.py --smoke --package cordial-miners-core --bench consensus_scenarios

# Save baselines for the new target and groups; new IDs have no prior baselines
python3 scripts/benchmark.py --package cordial-miners-core --bench ratification -- --save-baseline issue-317
python3 scripts/benchmark.py --package cordial-miners-core --bench block_validation -- --save-baseline issue-317 'checks_isolated/(floor|hash_only|signature_only)/16$'
python3 scripts/benchmark.py --large --package cordial-miners-core --bench leader_lookup -- --save-baseline issue-317 'distributions/'
python3 scripts/benchmark.py --package cordial-miners-core --bench tau_ordering -- --save-baseline issue-317 'matrix/'
python3 scripts/benchmark.py --package cordial-miners-core --bench consensus_scenarios -- --save-baseline issue-317 'matrix/'
~~~

New #317 benchmark IDs have no prior baselines; compare them only with runs on
comparable hardware, toolchain and dependency revisions.

### Coverage added by subsequent production changes

The suite compiles against the creator-bound `block_hash` API (native hash format
v3). Shared signed and structural fixtures use this production hash.

The additional paths use these measurement boundaries:

- `por_checkpoint/authenticate_finalized_penalties` authenticates real conflicting
  Secp256k1 blocks and the signed carrier published in actual production finalized
  order. Signing, graph construction, rating exchange and cloning the closed round
  are setup. It calls `with_finalized_equivocations`; no permissive authorization
  policy substitutes for production checks.
- `por_checkpoint/penalty_transition_replay` starts with the authenticated
  checkpoint ratings and penalty set. One of four equivocators exercises the base
  slash; two exercise the correlated full slash. Preflight checks exact offenders,
  ejection and retained capital, and rejects an omitted or invalid proof.
- `por_checkpoint/checkpoint_reputation_audit` checks the v3 source/commitments and
  replays the transition with those penalties. Ratings have already been
  cryptographically authenticated by the real exchange closure during setup.
  Preflight rejects a changed finalized source. This case excludes durable state
  application and transport.
- `startup_recovery/persisted_epoch` writes a prepared record before measurement.
  `reopen_and_restore_record` times production store reopening (including its
  directory synchronization), file reading and checksum/structure validation.
  `restore_replay_install_sealed_head` and `restore_replay_install_later_head`
  additionally verify the retained history and install the epoch into fresh
  ingress, checking weights and exact prefix preservation. Rebuilding the retained
  graph is setup. The fixed external commitment represents the hash supplied by
  audited reputation state; this case does not benchmark recovery of that separate
  state or the entire node startup. Filesystem caches are not flushed.
- `snapshot/equal_content_creators` builds four blocks per layer with identical
  payload/predecessor bytes and different creators. Preflight checks all hashes,
  block-number/height/child indexes and latest messages remain distinct. Timing
  includes the complete production `build_snapshot` operation; hashing and graph
  insertion are setup.
- `block_translation/por_authorizations` measures both conversion directions with
  actual encoded signed proofs in the versioned carrier. Preflight checks exact
  payload, identity and carrier round trips. It times serialization and hashing,
  not proof authentication. Byte throughput refers to authorization carrier bytes;
  each block also contains ten deploys.

Smoke mode uses one offender, a 30-block epoch history, a 24-block snapshot and
one authorization carrier. Defaults add two offenders, 90-block epoch histories,
72-block snapshots and four carriers. Large mode adds three offenders, 300-block
epoch histories, 240-block snapshots and sixteen carriers. None requires RSpace
or a running cluster.

~~~bash
# Fixture assertions only; no statistical measurements
python3 scripts/benchmark.py --smoke --package cordial-f1r3node-adapter --bench por_checkpoint
python3 scripts/benchmark.py --smoke --package cordial-f1r3node-adapter --bench startup_recovery -- 'persisted_epoch/'
python3 scripts/benchmark.py --smoke --package cordial-f1r3node-adapter --bench ordered_output -- 'snapshot/'
python3 scripts/benchmark.py --smoke --package cordial-f1r3node-adapter --bench block_translation -- 'por_authorizations/'

# Example statistical baseline for the new authentication case
python3 scripts/benchmark.py --package cordial-f1r3node-adapter --bench por_checkpoint -- --save-baseline por-checkpoint-v1 'authenticate_finalized_penalties/1$'
~~~

The runner discovers the added `por_checkpoint` target from Cargo metadata, so
the package-wide smoke command and adapter benchmark CI include it automatically.

### Weight-epoch tables and charts

A measuring run through the wrapper writes `weight_epoch_tables.md` from
Criterion's median estimates, in milliseconds. These tables do not include
confidence intervals; use `report.html` or the linked Criterion estimates for
the median confidence intervals. The optional charts show medians only. Old
Criterion cases are excluded from each run's output, so the shared target tree
does not need to be cleared before measuring.

```bash
python3 scripts/benchmark.py --package cordial-f1r3node-adapter --bench weight_epoch --output weight-results
```

To draw the HTML bar charts (`weight-results/index.html`) from that run:

```bash
PYTHONPATH=scripts python3 -c "from pathlib import Path; import weight_epoch_table as w; w.write_index(Path('weight-results'))"
```

Do not commit result directories. The manual GitHub workflow uploads its
`results/` directory as an artifact, kept for 90 days, when run from `main`.
A summary of one run is in [weight-epoch-por-results.md](weight-epoch-por-results.md).

## Recovery trust boundary

Full LMDB recovery uses the real strict production recovery path, including its
existing sorting implementation. Missing historical predecessors are accepted only
through production APIs explicitly named `insert_with_trusted_boundary` or
`ingest_with_trusted_boundary`. These preserve original block content and record
boundary metadata. The persisted-window case writes the retained blocks and cursor,
then imports blocks in predecessor-first manifest order through the production
mirror API.

A trusted window is a bounded inspection/import view, not a fully closed consensus
DAG or cryptographic proof of a checkpoint. The benchmark does not relax strict
database recovery or invent support for restoring protocol checkpoint metadata.
The `trusted_partial_window` cases explicitly assert missing history, an open
partial view, and the absence of a restored protocol checkpoint. Production
`recover_into_engine` uses strict insertion but is best effort: it skips orphaned
blocks and can still return the stored cursor. Preflight verifies that this path
does not admit the partial window; the cursor is not treated as proof of complete
recovery. Full protocol checkpoint restoration is outside this component-benchmark
change.

Large deep-history recovery may expose recursion/stack limits in production sorting;
the suite intentionally does not substitute a different algorithm to hide them.

## Baselines and provenance

```bash
python3 scripts/benchmark.py --package cordial-miners-core --bench block_validation -- --save-baseline signed-v1
# After the next implementation change, on comparable hardware/toolchain:
python3 scripts/benchmark.py --package cordial-miners-core --bench block_validation -- --baseline signed-v1
```

Keep the Criterion target directory between those runs. Some workloads were renamed
or changed, so previous fixtures are not comparable: establish fresh baselines.
After the creator-bound hash migration, establish fresh baselines for signed
validation and graph/storage fixtures: identities and deterministic ordering
tie-breaks have changed. The direct-pruning fixture now uses the actual final
leader, so its old results also describe a different fixture.
New benchmark IDs, including the #317 groups and `ratification` target, have no
prior baseline. A baseline name alone does not identify the compiler/hardware;
use the saved metadata as well.

By default, the wrapper uses `--baseline-lenient base`: it compares against an
existing `base` when present, but does not replace it. The wrapper copies only
the requested named baseline into that run's `criterion/` directory. A missing
strict `--baseline` causes Criterion to fail; `--baseline-lenient` continues
without a matching baseline. To deliberately create or replace a named
baseline, use `--save-baseline <name>`. The report records the requested baseline
and how many baseline directories were found. Only successfully completed runs
are merged back into the shared Criterion tree. Loaded comparison baselines are
never copied back over shared baselines, and failed or interrupted results
remain in their run directory.

Each wrapper invocation creates `target/benchmark-runs/<UTC-time>-<id>/` with:

- `metadata.json`: commit, dirty-tree state/diff fingerprint, hashes of untracked
  sources, sibling dependency commit/state, Rust/Cargo versions, machine/CPU/memory,
  selected workloads/environment, GitHub runner metadata, exact commands and exit codes.
- Per-target console logs and elapsed time/status, including interrupted targets.
- `report.html`: a readable summary of this run's Criterion workloads, typical
  median latency estimates and their median confidence intervals, with links to
  detailed reports, estimates, logs, workload configuration fingerprints and
  workflow run artifacts when available. A missing configuration manifest is
  clearly marked as unverifiable for cross-run comparisons.
- For measurement runs, `criterion/` contains this invocation's Criterion HTML,
  estimates and samples, plus only the requested saved baseline copied from the
  shared target directory. The report reads this run-scoped tree, so cached
  results from earlier runs cannot appear as current measurements. Smoke runs
  include the HTML summary but no Criterion measurements. Incomplete runs retain
  useful metadata and completed case files, mark estimates as partial, omit the
  comparison chart, and do not update shared Criterion results.

The wrapper supports `CARGO_TARGET_DIR`; it records this setting, directs each
Criterion invocation to the run-scoped report directory, and merges fresh output
into the shared `target/criterion/` tree only after a successful run, for future
Criterion baseline commands; that shared tree may retain older cases. Loaded
comparison baselines are never copied back over shared baselines, and failed or
interrupted results remain in their run directory. Criterion 0.5.1 uses
`CRITERION_HOME` as its output-directory override; custom Criterion
output-directory options are not supported. An externally set `CRITERION_HOME`
must be unset when using this wrapper.
Use a quiet, comparable environment and a pinned toolchain for comparisons.
The HTML report and comparison workflow use Criterion's median estimate; the
weight-epoch tables also use medians, but show milliseconds rather than
nanoseconds. Compare like-for-like workload IDs, fixtures, hardware, and toolchain.
Incomplete runs are not valid full-run comparisons. No automatic performance
threshold is introduced. CI records results; performance gates should follow
measured noise and an agreed regression policy.

## PR validation evidence

Run the following after the compile/lint/correctness checks above. Store the
reported run directories in the PR description.

~~~bash
# Check fixtures, including actual ordering reclamation.
python3 scripts/benchmark.py --smoke

# Separately enable the real interpreter; ordinary smoke skips this target.
python3 scripts/benchmark.py --smoke --rspace --package cordial-f1r3node-adapter --bench execution

# Small statistical measurements with provenance; filters avoid the full suite.
python3 scripts/benchmark.py --package cordial-miners-core --bench block_validation -- --save-baseline review-v1 'validate_default_signed/16$'
python3 scripts/benchmark.py --package cordial-miners-core --bench tau_ordering -- --save-baseline review-v1 'pruning_reclaims_history/2$'
python3 scripts/benchmark.py --package cordial-f1r3node-adapter --bench startup_recovery -- --save-baseline review-v1 'trusted_window_from_store/100$'
~~~

Compare later changes with `--baseline review-v1` on the same environment.
Create a new baseline for the renamed partial-window and reclamation workloads.
Do not reuse the old 100/1,000-block validation results for 16/32-block cases.

A short live multi-node run must also finish with `complete: true`,
`successful_execution_finalized == offered_deploys`, zero finalization backlog,
nonempty latency distributions, and resource samples for every configured
container. Keep `summary.json` and the raw records. Offline mocked tests verify
harness behavior but do not validate the live HTTP schema, funding, genesis,
network propagation, or node execution. If the configured cluster is unavailable,
record this as outstanding validation rather than declaring end-to-end coverage
verified.

## Multi-node load benchmark

Start the existing development cluster and wait for node readiness. Ensure block
production/heartbeat is active and the development deployer is funded. Read the
current finalized height and pass it to the generator; old valid-after heights
may cause deployments to expire. This workload spends development-chain phlo.

```bash
just demo-cordial-four-node-cluster-up
just demo-cordial-four-node-cluster-wait

# Inspect container names and the finalized block number.
docker compose --env-file docker/.env -f docker/four-node-cluster.yml ps
curl -fsS http://127.0.0.1:51403/api/last-finalized-block

# Replace 123 with the block number reported above.
cargo run -p cordial-f1r3node-adapter --bin benchmark_deploys -- \
  --count 100 --valid-after-block-number 123 > /tmp/cordial-load.jsonl

# Replace container names with the actual names/IDs shown by compose ps.
python3 scripts/multi_node_load.py \
  --requests /tmp/cordial-load.jsonl --count 100 --rate 2 \
  --node http://127.0.0.1:51403 --container cordial.validator1 \
  --node http://127.0.0.1:52403 --container cordial.validator2 \
  --node http://127.0.0.1:53403 --container cordial.validator3 \
  --node http://127.0.0.1:54403 --container cordial.validator4 \
  --settle-seconds 120 --poll-interval 1 --concurrency 16
```

The generator writes fresh signed requests without submitting them. Its default
development key matches the host's funded test fixture; use a prepared JSONL corpus
signed by a funded account if your cluster genesis differs. Never use that key as
a production credential. Each corpus must contain distinct deploy signatures and
must be newly submitted. The harness refuses inputs already included on the first
node, but operators must also avoid reusing pending deployments.

The harness distributes submissions round-robin at `--rate` requests/second.
HTTP concurrency is bounded. Actual submission scheduling lag and latency from the
planned arrival time are reported separately, so an overloaded client cannot
silently make the offered rate appear sustainable. Finality requires the exact
signature to be reported in the same finalized block by **every** configured node.
The node response must explicitly contain `isFinalized: true` and an execution
outcome. Acceptance or block inclusion alone never counts as finalization.

Outputs under `target/load-runs/<UTC-time>-<id>/`:

- `summary.json`: provenance/configuration, acceptance/finalization counts,
  successful versus errored execution, median/p95/p99 observed latency,
  per-node latency, observed throughput during the offered window and including
  drain, end backlog, per-container CPU/memory summaries, and resource-collection errors.
- `deploys.jsonl`: per-deploy scheduling, acceptance, per-node finalization,
  timeout/error and execution outcome.
- `backlog.jsonl`: accepted-but-not-finalized workload samples.
- `resources.jsonl`: Docker CPU percentage and memory usage per node/container.

Latency is a client-observed upper bound including network and polling delays,
not an exact internal consensus timestamp. Polling resolution and HTTP query load
affect observations. Percentiles describe completed deployments only; always read
timeout/failure counts alongside them. A submission error can include an ambiguous
HTTP timeout after node acceptance; it is never counted as a confirmed completion. Docker memory is Docker-reported usage,
not process RSS; CPU may exceed 100% on multiple cores. Pruning RSS is process-wide
and includes allocator retention, fixtures, indexes and saved finalized prefixes.
LMDB growth checkpoints persist cursors but do not delete historical disk records.

Temporary LMDB write/growth fixtures explicitly close each repository before
removing its directory. Heed 0.20 retains environments in a process-wide registry;
dropping an ordinary handle alone does not release those resources. Criterion
per-iteration batching keeps the close/wait and directory cleanup outside timing.
The signed recovery throughput is the actual number of recovered blocks, rather
than the preceding case's workload count.

For resource-lifecycle changes, run the focused regression check and then the full
LMDB measurement target. A smoke run alone does not exercise repeated environment
creation during warmup and sampling:

~~~bash
cargo test -p cordial-f1r3node-adapter --test test_repository explicit_close_releases_environment_and_preserves_persisted_data
python3 scripts/benchmark.py --package cordial-f1r3node-adapter --bench lmdb_persistence
~~~


Exit status: 0 means all deploys executed successfully and finalized consistently
on all nodes with resource collection intact; 2 means incomplete/failed workload;
1 means configuration, readiness, input or other fatal error. Raw records are
retained for incomplete runs. Prometheus/Grafana installation and automatic cluster
startup/shutdown are deliberately outside the harness.
