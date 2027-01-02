//! PoR ratings -> penalties -> weight snapshot -> epoch -> weighted finality and tau.
//!
//! Inputs: `v<validators>_<scenario>`, plus history of four waves of signed blocks
//! and one complete signed rating round (at most n*(n-1) ratings; printed per case).
//! `weight_epoch/rating_volume` keeps the validators fixed and passes 1, half or
//! all of each rater's ratings to the transition. Thinned batches are simulated:
//! production collects complete rounds.
//! Scenarios: `no_change`, `update` (one validator silent), `exclude_<k>`
//! Setups: all five scenarios for 4 and 10 validators (also 22 with --large).
//! (k authorized equivocators), optionally `_skewed` starting reputation.
//!
//! Timing boundaries: everything named in an ID is inside the timer; fixture
//! construction, state directories, block ingestion and checks are outside it
//! (`iter_batched`). Group `weight_epoch/stage` times stages one at a time,
//! `weight_epoch/ordering` times queries around activation, and
//! `weight_epoch/end_to_end` times penalty admission through first ordering.
//! Stage times are not expected to add up to the end-to-end time: the runtime
//! commit also republishes, restages and verifies.
//!
//! Production components: rating signing and exchange, penalty authorization,
//! reputation transition, weight projection, epoch record, durable files (on the
//! local temporary directory), epoch installation, finality and ordering.
//! Simulated: block delivery (in process, no network or f1r3node host), rating
//! transport (local directory, during setup only), no execution.
//! `weight_epoch/activation` covers immediate activation, the path that clears the
//! live ordering cache; a future epoch replays without that cache. Its history
//! blocks are `unsigned` (a simulated boundary): activation currently rejects
//! signed history with two or more validators.
//! `ordering_reference` calls core functions directly rather than live ingress.
#[path = "support/weight_epoch_fixture.rs"]
mod fixture;

use cordial_f1r3node_adapter::por::{
    DurablePorState, PorRuntime, PorWeightEpochRecord, PorWeightEpochStore,
};
use cordial_miners_core::{
    Block, NodeId, bench_support,
    consensus::{
        OrderingCache, depth, latest_weighted_final_leader, wave_of_round, weighted_tau,
        weighted_tau_with_cache,
    },
};
use cordial_por::{
    ReputationVector, authorized_validator_weights, replay_reputation_transition_with_penalties,
};
use criterion::{BatchSize, BenchmarkId, Criterion, criterion_group, criterion_main};
use fixture::*;
use std::{
    hint::black_box,
    time::{Duration, Instant},
};

fn specs() -> Vec<Spec> {
    let mut specs = Vec::new();
    for n in bench_support::sizes(&[4, 10], &[4, 10, 22]) {
        specs.push(Spec::new(n, Scenario::NoChange));
        specs.push(Spec::new(n, Scenario::Update));
        specs.push(Spec::new(n, Scenario::Update).skewed());
        specs.push(Spec::new(n, Scenario::Exclusion(1)));
        specs.push(Spec::new(n, Scenario::Exclusion(2)));
    }
    specs
}

#[derive(Clone, Copy)]
enum WorkloadBatching {
    Iter,
    IterBatched(BatchSize),
    IterCustom,
}

impl WorkloadBatching {
    fn label(self) -> String {
        match self {
            Self::Iter => "Iter".to_owned(),
            Self::IterCustom => "IterCustom".to_owned(),
            Self::IterBatched(batch_size) => format!("{batch_size:?}"),
        }
    }

    fn batch_size(self) -> BatchSize {
        match self {
            Self::IterBatched(batch_size) => batch_size,
            Self::Iter | Self::IterCustom => {
                panic!("batch size requested for non-batched benchmark")
            }
        }
    }
}

fn record_case_configuration(
    group_id: &str,
    function_id: &str,
    value_str: &str,
    fixture_parameters: serde_json::Value,
    settings: bench_support::WorkloadMeasurementSettings,
) {
    bench_support::record_workload_configuration(
        group_id,
        function_id,
        Some(value_str),
        fixture_parameters,
        settings,
    );
}

fn workload_measurement_settings(
    sample_size: usize,
    warm_up_time: Duration,
    measurement_time: Duration,
    batching: WorkloadBatching,
) -> bench_support::WorkloadMeasurementSettings {
    bench_support::WorkloadMeasurementSettings {
        sample_size: Some(sample_size),
        warm_up_time: Some(warm_up_time),
        measurement_time: Some(measurement_time),
        batching_mode: Some(batching.label()),
    }
}

/// The record a commit produces, rebuilt so later stages have exact inputs.
fn prepared(f: &Fixture) -> (PorWeightEpochRecord, Vec<NodeId>) {
    let (_dir, runtime) = f.committed();
    let record = runtime.active_future_epoch().expect("epoch").clone();
    let validators: Vec<_> = f.seeds.iter().map(|&s| f.node(s)).collect();
    let expected =
        authorized_validator_weights(runtime.state().state().expect("state"), &validators)
            .expect("weights");
    assert_eq!(
        runtime.ingress().bonds(),
        &expected,
        "expected weights not active"
    );
    assert_eq!(record.new_weights(), expected, "epoch record disagrees");
    assert_eq!(
        record.old_weights(),
        f.old_weights(),
        "old weights not retained"
    );
    assert_eq!(record.por_round(), 1, "unexpected PoR round");
    for &seed in &f.offenders {
        assert_eq!(expected[&f.node(seed)], 0, "offender kept weight");
    }
    (record, validators)
}

fn stages(c: &mut Criterion) {
    let workload_specs = specs();
    let group_id = "weight_epoch/stage";
    let sample_size = 10;
    let warm_up_time = Duration::from_millis(300);
    let measurement_time = Duration::from_secs(1);
    let mut group = c.benchmark_group(group_id);
    cordial_miners_core::configure_benchmark_group!(
        &mut group,
        group_id,
        manifest_configuration(&workload_specs),
        Some(sample_size),
        Some(warm_up_time),
        Some(measurement_time),
    );
    for spec in workload_specs {
        let f = Fixture::new(spec);
        let batch = f.completed.batch();
        let id = spec.label();
        let case_configuration = serde_json::json!({
            "fixture": manifest_configuration(&[spec]),
            "ratings": batch.ratings.len(),
            "penalties": f.offenders.len(),
            "history_blocks": f.blocks.len(),
        });
        let record_config = |function_id, batching| {
            record_case_configuration(
                group_id,
                function_id,
                &id,
                case_configuration.clone(),
                workload_measurement_settings(
                    sample_size,
                    warm_up_time,
                    measurement_time,
                    batching,
                ),
            );
        };
        let (record, validators) = prepared(&f);
        let (_dir, committed) = f.committed();
        let state = committed.state().state().expect("state").clone();
        let projected = record.new_weights();
        let hash = record.reputation_checkpoint_hash();
        let previous = previous_vector(&f.initial);
        eprintln!(
            "{id}: ratings={} penalties={} history_blocks={} weights_changed={}",
            batch.ratings.len(),
            f.offenders.len(),
            f.blocks.len(),
            projected != f.old_weights()
        );

        group.bench_function(BenchmarkId::new("reputation_update", &id), |b| {
            let batching = WorkloadBatching::Iter;
            record_config("reputation_update", batching);
            b.iter(|| {
                replay_reputation_transition_with_penalties(
                    black_box(&previous),
                    black_box(&batch.ratings),
                    batch.round,
                    &config(),
                    f.completed.penalties(),
                )
                .expect("transition")
            })
        });

        if !f.offenders.is_empty() {
            let ingress = f.published_ingress();
            let membership = f.old_weights();
            group.bench_function(BenchmarkId::new("penalty_admission", &id), |b| {
                let batching = WorkloadBatching::IterBatched(BatchSize::SmallInput);
                record_config("penalty_admission", batching);
                b.iter_batched(
                    || f.unpenalized.clone(),
                    |completed| {
                        completed
                            .with_finalized_equivocations(
                                ingress.blocklace(),
                                &f.before,
                                &membership,
                                SHARD,
                            )
                            .expect("penalty")
                    },
                    batching.batch_size(),
                )
            });
        }

        group.bench_function(BenchmarkId::new("weight_snapshot", &id), |b| {
            let batching = WorkloadBatching::Iter;
            record_config("weight_snapshot", batching);
            b.iter(|| {
                authorized_validator_weights(black_box(&state), black_box(&validators))
                    .expect("weights")
            })
        });

        let ingress = f.published_ingress();
        group.bench_function(BenchmarkId::new("epoch_prepare", &id), |b| {
            let batching = WorkloadBatching::Iter;
            record_config("epoch_prepare", batching);
            b.iter(|| {
                PorWeightEpochRecord::prepare(
                    &ingress,
                    f.completed.checkpoint(),
                    hash,
                    &projected,
                    f.policy,
                )
                .expect("record")
            })
        });

        group.bench_function(BenchmarkId::new("epoch_persist", &id), |b| {
            let batching = WorkloadBatching::IterBatched(BatchSize::PerIteration);
            record_config("epoch_persist", batching);
            b.iter_batched(
                || {
                    let dir = tempfile::tempdir().expect("dir");
                    let store = PorWeightEpochStore::open(dir.path()).expect("store");
                    (store, dir)
                },
                |(store, dir)| {
                    store.persist(&record).expect("persist");
                    (store, dir)
                },
                batching.batch_size(),
            )
        });

        group.bench_function(BenchmarkId::new("reputation_commit", &id), |b| {
            let batching = WorkloadBatching::IterBatched(BatchSize::PerIteration);
            record_config("reputation_commit", batching);
            b.iter_batched(
                || {
                    let dir = tempfile::tempdir().expect("dir");
                    let state =
                        DurablePorState::open(dir.path(), f.initial.clone()).expect("state");
                    (state, dir)
                },
                |(mut state, dir)| {
                    state
                        .apply_completed_checkpoint_round(&f.completed, &config(), SHARD)
                        .expect("apply");
                    (state, dir)
                },
                batching.batch_size(),
            )
        });

        group.bench_function(BenchmarkId::new("epoch_install", &id), |b| {
            let batching = WorkloadBatching::IterBatched(BatchSize::PerIteration);
            record_config("epoch_install", batching);
            b.iter_batched(
                || (f.published_ingress(), record.clone()),
                |(mut ingress, record)| {
                    ingress.install_future_epoch(record, hash).expect("install");
                    ingress
                },
                batching.batch_size(),
            )
        });
    }
    group.finish();
}

fn ordering(c: &mut Criterion) {
    let waves: Vec<u64> = bench_support::sizes(&[2, 6], &[2, 6, 12])
        .into_iter()
        .map(|w| w as u64)
        .collect();
    let workload_specs = specs();
    let group_id = "weight_epoch/ordering";
    let sample_size = 10;
    let warm_up_time = Duration::from_millis(300);
    let measurement_time = Duration::from_secs(1);
    let mut group = c.benchmark_group(group_id);
    cordial_miners_core::configure_benchmark_group!(
        &mut group,
        group_id,
        serde_json::json!({
            "fixture": manifest_configuration(&workload_specs),
            "additional_waves": waves,
        }),
        Some(sample_size),
        Some(warm_up_time),
        Some(measurement_time),
    );
    for spec in workload_specs {
        let f = Fixture::new(spec);
        let (record, _) = prepared(&f);
        for &extra in &waves {
            let id = format!("{}_w{extra}", spec.label());
            let extension = f.extension(&f.honest(), extra);
            let case_configuration = serde_json::json!({
                "fixture": manifest_configuration(&[spec]),
                "additional_waves": extra,
                "extension_blocks": extension.len(),
            });
            let record_config = |function_id: String, batching| {
                record_case_configuration(
                    group_id,
                    &function_id,
                    &id,
                    case_configuration.clone(),
                    workload_measurement_settings(
                        sample_size,
                        warm_up_time,
                        measurement_time,
                        batching,
                    ),
                );
            };
            // `commit` selects whether the weight change has happened.
            let runtime = |commit: bool| {
                let (dir, mut runtime) = if commit { f.committed() } else { f.runtime() };
                for block in &extension {
                    runtime
                        .ingress_mut()
                        .ingest_trusted_block(block.clone())
                        .expect("block");
                }
                if commit {
                    let epoch = runtime.active_future_epoch().expect("epoch not active");
                    assert_eq!(epoch.effective_wave(), record.effective_wave());
                    assert_eq!(runtime.ingress().bonds(), &record.new_weights());
                } else {
                    assert!(runtime.active_future_epoch().is_none());
                    assert_eq!(runtime.ingress().bonds(), &f.old_weights());
                }
                (dir, runtime)
            };
            for (phase, commit) in [("old_weights", false), ("new_weights", true)] {
                // First query after the blocks arrive (and after activation).
                group.bench_function(BenchmarkId::new(format!("{phase}_first"), &id), |b| {
                    let batching = WorkloadBatching::IterBatched(BatchSize::PerIteration);
                    record_config(format!("{phase}_first"), batching);
                    b.iter_batched(
                        || runtime(commit),
                        |(dir, runtime): (_, PorRuntime<Accept>)| {
                            let mut runtime = runtime;
                            let output = runtime.publish_finalized_output().expect("output");
                            (dir, runtime, output)
                        },
                        batching.batch_size(),
                    )
                });
                let (_dir, mut warm) = runtime(commit);
                warm.publish_finalized_output().expect("prime");
                group.bench_function(BenchmarkId::new(format!("{phase}_repeat"), &id), |b| {
                    record_config(format!("{phase}_repeat"), WorkloadBatching::Iter);
                    b.iter(|| warm.publish_finalized_output().expect("output"))
                });
            }

            // Cache invalidation in isolation: same DAG, core calls only.
            let (_dir, committed) = runtime(true);
            let lace = committed.ingress().blocklace();
            let old = f.old_weights();
            let new = committed.ingress().bonds().clone();
            let leaders: Vec<_> = f.seeds.iter().map(|&s| f.node(s)).collect();
            let leader = |wave: u64| Some(leaders[wave as usize % leaders.len()].clone());
            let reference = weighted_tau(lace, WAVELENGTH, &new, leader).expect("tau");
            let mut check = OrderingCache::default();
            for bonds in [&old, &new] {
                weighted_tau_with_cache(lace, WAVELENGTH, bonds, 1, leader, &mut check)
                    .expect("tau");
            }
            assert_eq!(
                weighted_tau_with_cache(lace, WAVELENGTH, &new, 1, leader, &mut check)
                    .expect("tau"),
                reference,
                "cached tau differs"
            );
            for (name, bonds) in [("finality_old", &old), ("finality_new", &new)] {
                let function_id = format!("ordering_reference/{name}");
                let benchmark_id = BenchmarkId::new(&function_id, &id);
                group.bench_function(benchmark_id, move |b| {
                    record_config(function_id.clone(), WorkloadBatching::Iter);
                    b.iter(|| latest_weighted_final_leader(lace, WAVELENGTH, bonds, leader))
                });
            }
            let function_id = "ordering_reference/cache_after_weight_change";
            let name = BenchmarkId::new(function_id, &id);
            group.bench_function(name, |b| {
                let batching = WorkloadBatching::IterBatched(BatchSize::PerIteration);
                record_config(function_id.to_owned(), batching);
                b.iter_batched(
                    || {
                        let mut cache = OrderingCache::default();
                        weighted_tau_with_cache(lace, WAVELENGTH, &old, 1, leader, &mut cache)
                            .expect("prime");
                        cache
                    },
                    |mut cache| {
                        weighted_tau_with_cache(lace, WAVELENGTH, &new, 1, leader, &mut cache)
                            .expect("tau");
                        cache
                    },
                    batching.batch_size(),
                )
            });
            let mut cache = OrderingCache::default();
            weighted_tau_with_cache(lace, WAVELENGTH, &new, 1, leader, &mut cache).expect("prime");
            let function_id = "ordering_reference/cache_hit";
            let name = BenchmarkId::new(function_id, &id);
            group.bench_function(name, |b| {
                record_config(function_id.to_owned(), WorkloadBatching::Iter);
                b.iter(|| {
                    weighted_tau_with_cache(lace, WAVELENGTH, &new, 1, leader, &mut cache)
                        .expect("tau")
                })
            });
        }
    }
    group.finish();
}

/// Rating volume on its own: same validators, fewer ratings per rater.
fn rating_volume(c: &mut Criterion) {
    let validator_counts = bench_support::sizes(&[4, 10], &[4, 10, 22]);
    let rating_volumes: Vec<_> = validator_counts
        .iter()
        .map(|&n| {
            let mut volumes = vec![1, n / 2, n - 1];
            volumes.dedup();
            (n, volumes)
        })
        .collect();
    let group_id = "weight_epoch/rating_volume";
    let sample_size = 10;
    let warm_up_time = Duration::from_millis(300);
    let measurement_time = Duration::from_secs(1);
    let mut group = c.benchmark_group(group_id);
    cordial_miners_core::configure_benchmark_group!(
        &mut group,
        group_id,
        serde_json::json!({
            "validator_counts": validator_counts,
            "ratings_per_rater": rating_volumes,
            "wavelength": WAVELENGTH,
        }),
        Some(sample_size),
        Some(warm_up_time),
        Some(measurement_time),
    );
    for (n, volumes) in rating_volumes {
        let f = Fixture::new(Spec::new(n, Scenario::Update));
        let batch = f.completed.batch();
        let previous = previous_vector(&f.initial);
        let validators: Vec<_> = f.seeds.iter().map(|&s| f.node(s)).collect();
        for per_rater in volumes {
            let ratings = thinned(&batch.ratings, per_rater);
            let id = format!("v{n}_r{}", ratings.len());
            let case_configuration = serde_json::json!({
                "fixture": manifest_configuration(&[Spec::new(n, Scenario::Update)]),
                "ratings_per_rater": per_rater,
                "ratings_in_transition": ratings.len(),
                "wavelength": WAVELENGTH,
            });
            group.bench_function(BenchmarkId::new("ratings_to_weights", &id), |b| {
                record_case_configuration(
                    group_id,
                    "ratings_to_weights",
                    &id,
                    case_configuration.clone(),
                    workload_measurement_settings(
                        sample_size,
                        warm_up_time,
                        measurement_time,
                        WorkloadBatching::Iter,
                    ),
                );
                b.iter(|| {
                    let next = replay_reputation_transition_with_penalties(
                        black_box(&previous),
                        black_box(&ratings),
                        batch.round,
                        &config(),
                        None,
                    )
                    .expect("transition");
                    let mut state = f.initial.clone();
                    state
                        .apply_reputation_vector(ReputationVector {
                            round: next.round,
                            values: next.entries,
                        })
                        .expect("apply");
                    authorized_validator_weights(&state, &validators).expect("weights")
                })
            });
        }
    }
    group.finish();
}

/// Immediate activation through the live ingress and its ordering cache.
fn activation(c: &mut Criterion) {
    let workload_specs: Vec<_> = specs().into_iter().map(Spec::unsigned).collect();
    let group_id = "weight_epoch/activation";
    let sample_size = 10;
    let warm_up_time = Duration::from_millis(300);
    let measurement_time = Duration::from_secs(1);
    let extension_waves = 2;
    let mut group = c.benchmark_group(group_id);
    cordial_miners_core::configure_benchmark_group!(
        &mut group,
        group_id,
        serde_json::json!({
            "fixture": manifest_configuration(&workload_specs),
            "extension_waves": extension_waves,
        }),
        Some(sample_size),
        Some(warm_up_time),
        Some(measurement_time),
    );
    for spec in workload_specs {
        let f = Fixture::new(spec);
        let value_str = format!("{}_unsigned", spec.label());
        let participants = f.honest();
        let extension = f.extension(&participants, extension_waves);
        let case_configuration = serde_json::json!({
            "fixture": manifest_configuration(&[spec]),
            "extension_waves": extension_waves,
            "extension_participants": participants.len(),
            "extension_blocks": extension.len(),
        });
        let record_config = |function_id, batching| {
            record_case_configuration(
                group_id,
                function_id,
                &value_str,
                case_configuration.clone(),
                workload_measurement_settings(
                    sample_size,
                    warm_up_time,
                    measurement_time,
                    batching,
                ),
            );
        };
        let id = value_str.clone();
        let activated = || {
            let (dir, mut state, mut ingress) = f.awaiting_activation();
            state.activate_weights(&mut ingress).expect("activate");
            let projected = authorized_validator_weights(
                state.state().expect("state"),
                &f.seeds.iter().map(|&s| f.node(s)).collect::<Vec<_>>(),
            )
            .expect("weights");
            assert_eq!(ingress.bonds(), &projected, "expected weights not active");
            (dir, state, ingress)
        };

        // Safety checks, cache reset and the durable activation record.
        group.bench_function(BenchmarkId::new("activate", &id), |b| {
            let batching = WorkloadBatching::IterBatched(BatchSize::PerIteration);
            record_config("activate", batching);
            b.iter_batched(
                || f.awaiting_activation(),
                |(dir, mut state, mut ingress)| {
                    state.activate_weights(&mut ingress).expect("activate");
                    (dir, state, ingress)
                },
                batching.batch_size(),
            )
        });

        // Same new blocks, with the cache kept (old weights) or invalidated.
        for (name, activate) in [
            ("new_blocks_cache_kept", false),
            ("new_blocks_invalidated", true),
        ] {
            group.bench_function(BenchmarkId::new(name, &id), |b| {
                let batching = WorkloadBatching::IterBatched(BatchSize::PerIteration);
                record_config(name, batching);
                b.iter_batched(
                    || {
                        let (dir, state, mut ingress) = if activate {
                            activated()
                        } else {
                            f.awaiting_activation()
                        };
                        for block in &extension {
                            ingress.ingest_trusted_block(block.clone()).expect("block");
                        }
                        (dir, state, ingress)
                    },
                    |(dir, state, mut ingress)| {
                        let output = ingress
                            .latest_finalized_ordered_output(WAVELENGTH)
                            .expect("output");
                        (dir, state, ingress, output)
                    },
                    batching.batch_size(),
                )
            });
        }

        let (_dir, _state, mut ingress) = activated();
        ingress
            .latest_finalized_ordered_output(WAVELENGTH)
            .expect("rebuild");
        group.bench_function(BenchmarkId::new("repeat_query", &id), |b| {
            record_config("repeat_query", WorkloadBatching::Iter);
            b.iter(|| {
                ingress
                    .latest_finalized_ordered_output(WAVELENGTH)
                    .expect("output")
            })
        });
    }
    group.finish();
}

/// Penalty admission, then the durable commit and epoch installation.
fn admit_and_commit(f: &Fixture, runtime: &mut PorRuntime<Accept>) {
    let completed = if f.offenders.is_empty() {
        f.unpenalized.clone()
    } else {
        f.unpenalized
            .clone()
            .with_finalized_equivocations(
                runtime.ingress().blocklace(),
                &f.before,
                &f.old_weights(),
                SHARD,
            )
            .expect("penalty")
    };
    runtime
        .commit_completed_checkpoint_round_with_epoch(&completed, f.policy)
        .expect("commit");
}

/// The shortest run of post-epoch blocks after which the output advances.
fn blocks_to_new_finalization(f: &Fixture) -> Vec<Block> {
    let mut extension = f.extension(&f.honest(), 4);
    let (_dir, mut runtime) = f.committed();
    for (index, block) in extension.iter().enumerate() {
        runtime
            .ingress_mut()
            .ingest_trusted_block(block.clone())
            .expect("block");
        let output = runtime.publish_finalized_output().expect("output");
        if output.blocks.len() > f.before.blocks.len() {
            extension.truncate(index + 1);
            return extension;
        }
    }
    panic!("{}: no new finalization after the epoch", f.spec.label());
}

/// Penalty admission, durable commit, epoch installation and first ordering.
/// `ratings_to_ordering` republishes the already finalized prefix.
/// `ratings_to_new_finalization` also ingests new blocks, up to the first
/// finalization under the new weights.
fn end_to_end(c: &mut Criterion) {
    let workload_specs = specs();
    let group_id = "weight_epoch/end_to_end";
    let sample_size = 10;
    let warm_up_time = Duration::from_millis(300);
    let measurement_time = Duration::from_secs(2);
    let mut group = c.benchmark_group(group_id);
    cordial_miners_core::configure_benchmark_group!(
        &mut group,
        group_id,
        manifest_configuration(&workload_specs),
        Some(sample_size),
        Some(warm_up_time),
        Some(measurement_time),
    );
    for spec in workload_specs {
        let f = Fixture::new(spec);
        let extension = blocks_to_new_finalization(&f);
        let value_str = spec.label();
        let case_configuration = serde_json::json!({
            "fixture": manifest_configuration(&[spec]),
            "post_epoch_blocks": extension.len(),
        });
        let record_config = |function_id, batching| {
            record_case_configuration(
                group_id,
                function_id,
                &value_str,
                case_configuration.clone(),
                workload_measurement_settings(
                    sample_size,
                    warm_up_time,
                    measurement_time,
                    batching,
                ),
            );
        };
        let (_record, _) = prepared(&f);
        let membership = f.old_weights();
        group.bench_function(BenchmarkId::new("ratings_to_ordering", &value_str), |b| {
            let batching = WorkloadBatching::IterBatched(BatchSize::PerIteration);
            record_config("ratings_to_ordering", batching);
            b.iter_batched(
                || (f.runtime(), f.unpenalized.clone()),
                |((dir, mut runtime), completed)| {
                    let completed = if f.offenders.is_empty() {
                        completed
                    } else {
                        completed
                            .with_finalized_equivocations(
                                runtime.ingress().blocklace(),
                                &f.before,
                                &membership,
                                SHARD,
                            )
                            .expect("penalty")
                    };
                    runtime
                        .commit_completed_checkpoint_round_with_epoch(&completed, f.policy)
                        .expect("commit");
                    let output = runtime.publish_finalized_output().expect("output");
                    (dir, runtime, output)
                },
                batching.batch_size(),
            )
        });

        let id = BenchmarkId::new("ratings_to_new_finalization", &value_str);
        group.bench_function(id, |b| {
            record_config("ratings_to_new_finalization", WorkloadBatching::IterCustom);
            b.iter_custom(|iterations| {
                let mut total = Duration::ZERO;
                for _ in 0..iterations {
                    let (_dir, mut runtime) = f.runtime();
                    let blocks = extension.clone();

                    let start = Instant::now();
                    admit_and_commit(&f, &mut runtime);
                    for block in blocks {
                        runtime
                            .ingress_mut()
                            .ingest_trusted_block(block)
                            .expect("block");
                    }
                    let output = runtime.publish_finalized_output().expect("output");
                    total += start.elapsed();

                    // Untimed: the output advanced, under the new weights.
                    assert!(output.blocks.len() > f.before.blocks.len());
                    assert!(output.blocks.starts_with(&f.before.blocks));
                    let epoch = runtime.active_future_epoch().expect("epoch");
                    let anchor = output.anchor.as_ref().expect("anchor");
                    let round = depth(runtime.ingress().blocklace(), anchor).expect("depth");
                    let wave = wave_of_round(round, WAVELENGTH).expect("wave");
                    assert!(wave >= epoch.effective_wave());
                }
                total
            })
        });
    }
    group.finish();
}

criterion_group! {
    name = benches;
    // The charts come from scripts/weight_epoch_table.py instead.
    config = Criterion::default().without_plots();
    targets = stages, rating_volume, ordering, activation, end_to_end
}
criterion_main!(benches);
