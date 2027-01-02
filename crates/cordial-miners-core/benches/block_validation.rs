//! Block validation, crypto primitives, isolated checks, insertion and buffered retry
//! workloads over parameterized signed DAGs.
//!
//! Fixture construction, signing, DAG rebuilds and preflight assertions are setup.
//! Each timed region is one validation, crypto, insertion or buffered-retry call.
use cordial_miners_core::Block;
use cordial_miners_core::bench_support as support;
use cordial_miners_core::blocklace::Blocklace;
use cordial_miners_core::consensus::{
    BufferOutcome, PendingBlockBuffer,
    validation::{InvalidBlock, ValidationConfig, validate_block, validated_insert},
};
use cordial_miners_core::crypto::{self, Secp256k1Scheme};
use cordial_miners_core::types::{BlockIdentity, NodeId};
use criterion::{BatchSize, BenchmarkId, Criterion, criterion_group, criterion_main};
use k256::ecdsa::SigningKey;
use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::hint::black_box;
use std::time::Duration;

fn fresh_history(
    dag: &Blocklace,
    ordered: &[BlockIdentity],
    bonds: &HashMap<NodeId, u64>,
    candidate: &Block,
) -> (Blocklace, HashMap<NodeId, u64>, Option<Block>) {
    let mut fresh = Blocklace::new();
    // Signatures were checked by signed_dag. Rebuild in production xsort order
    // without re-signing/re-verifying every calibration loop.
    for id in ordered {
        fresh
            .insert(
                dag.get(id).expect("history block"),
                &support::FixtureVerifier,
            )
            .expect("rebuild");
    }
    (fresh, bonds.clone(), Some(candidate.clone()))
}

fn bench_validation(c: &mut Criterion) {
    let sizes = if support::smoke() {
        vec![8, 16]
    } else {
        // Strict validation scales steeply with history depth. Routine measurements
        // stay small; thousand-block histories are explicitly opt-in.
        support::sizes(&[16, 32], &[16, 32, 100, 1_000, 4_000])
    };
    let group_id = "block_validation";
    let mut group = c.benchmark_group(group_id);
    cordial_miners_core::configure_benchmark_group!(
        &mut group,
        group_id,
        serde_json::json!({"block_counts": sizes}),
        Some(20),
        None,
        Some(Duration::from_secs(2)),
    );
    for n in sizes {
        for (name, config) in [
            (
                "validate_default_no_signature",
                ValidationConfig {
                    check_signature: false,
                    ..ValidationConfig::default()
                },
            ),
            ("validate_default_signed", ValidationConfig::default()),
            ("validate_strict_signed", ValidationConfig::strict()),
        ] {
            cordial_miners_core::record_benchmark_workload!(
                group_id,
                name,
                Some(&n.to_string()),
                serde_json::json!({
                    "fixture": "signed_dag",
                    "block_count": n,
                    "validator_count": 4,
                    "payload_bytes": 256,
                    "validation_configuration": name,
                }),
                "Iter",
                Some(20),
                None,
                Some(Duration::from_secs(2)),
            );
            let fixture = OnceCell::new();
            group.bench_function(BenchmarkId::new(name, n), |b| {
                // Criterion applies its filter before invoking this callback.
                // Initialize once across warmup/sampling, outside the timed loop.
                let (dag, bonds, candidate) = fixture.get_or_init(|| {
                    eprintln!("fixture: block_validation/{name}/{n}");
                    let (dag, bonds, candidate) = support::signed_dag(n);
                    assert!(!candidate.identity.signature.is_empty());
                    let result = validate_block(&candidate, &dag, &bonds, &config);
                    assert!(result.is_valid(), "invalid fixture: {:?}", result.errors());
                    if config.check_signature {
                        let mut bad = candidate.clone();
                        bad.identity.signature = vec![0xFF];
                        assert!(
                            validate_block(&bad, &dag, &bonds, &config)
                                .errors()
                                .contains(&InvalidBlock::InvalidSignature)
                        );
                    }
                    (dag, bonds, candidate)
                });
                b.iter(|| {
                    validate_block(
                        black_box(candidate),
                        black_box(dag),
                        black_box(bonds),
                        black_box(&config),
                    )
                });
            });
        }
        let fixture = OnceCell::new();
        let batch_size = BatchSize::PerIteration;
        let batching_mode = format!("{batch_size:?}");
        cordial_miners_core::record_benchmark_workload!(
            group_id,
            "validated_insert_signed",
            Some(&n.to_string()),
            serde_json::json!({
                "fixture": "signed_dag",
                "block_count": n,
                "validator_count": 4,
                "payload_bytes": 256,
                "validation_configuration": "default",
                "insert_operation": "validated_insert",
            }),
            &batching_mode,
            Some(20),
            None,
            Some(Duration::from_secs(2)),
        );
        group.bench_function(BenchmarkId::new("validated_insert_signed", n), |b| {
            let (dag, bonds, candidate, ordered) = fixture.get_or_init(|| {
                eprintln!("fixture: block_validation/validated_insert_signed/{n}");
                let (dag, bonds, candidate) = support::signed_dag(n);
                let history = dag
                    .dom()
                    .iter()
                    .map(|id| dag.get(id).expect("signed history"))
                    .collect();
                let ordered =
                    cordial_miners_core::consensus::xsort(&history).expect("signed topology");
                let (mut checked, weights, mut value) =
                    fresh_history(&dag, &ordered, &bonds, &candidate);
                assert!(
                    validated_insert(
                        value.take().expect("signed candidate"),
                        &mut checked,
                        &weights,
                        &ValidationConfig::default()
                    )
                    .is_valid()
                );
                assert_eq!(checked.dom().len(), n + 1);
                support::assert_content_eq(
                    &checked
                        .get(&candidate.identity)
                        .expect("inserted candidate")
                        .content,
                    &candidate.content,
                );
                (dag, bonds, candidate, ordered)
            });
            b.iter_batched_ref(
                || fresh_history(dag, ordered, bonds, candidate),
                |(dag, bonds, candidate)| {
                    // Move the signed candidate without timing allocation/cloning.
                    let owned = candidate.take().expect("one insertion per fresh fixture");
                    black_box(validated_insert(
                        owned,
                        dag,
                        bonds,
                        &ValidationConfig::default(),
                    ))
                },
                batch_size,
            );
        });
    }
    group.finish();

    bench_primitives(c);
    bench_isolated_checks(c);
    bench_insertion(c);
    bench_scenarios(c);
    bench_missing_parent_buffer(c);
}

fn bench_primitives(c: &mut Criterion) {
    let routine = !support::large();
    let sample_size = if routine { 10 } else { 20 };
    let warm_up_time = routine.then(|| Duration::from_millis(250));
    let measurement_time = if routine {
        Duration::from_millis(250)
    } else {
        Duration::from_secs(2)
    };
    let payload_bytes = 256;
    let group_id = "block_validation/primitives";
    let mut group = c.benchmark_group(group_id);
    cordial_miners_core::configure_benchmark_group!(
        &mut group,
        group_id,
        serde_json::json!({"payload_bytes": payload_bytes}),
        Some(sample_size),
        warm_up_time,
        Some(measurement_time),
    );

    let creator = support::node(0);
    let content = cordial_miners_core::types::BlockContent {
        payload: vec![0xAB; payload_bytes],
        predecessors: Default::default(),
    };
    let hash = crypto::block_hash(&creator, &content);
    let key = k256::ecdsa::SigningKey::from_slice(&[1u8; 32]).expect("fixture key");
    let public_key = key
        .verifying_key()
        .to_encoded_point(true)
        .as_bytes()
        .to_vec();
    let signature = crypto::sign(&hash, &key.to_bytes());
    assert!(crypto::verify(&hash, &public_key, &signature));

    for function_id in ["block_hash", "verify"] {
        cordial_miners_core::record_benchmark_workload!(
            group_id,
            function_id,
            None,
            serde_json::json!({
                "payload_bytes": payload_bytes,
                "key_type": "secp256k1",
                "signature_bytes": signature.len(),
            }),
            "Iter",
            Some(sample_size),
            warm_up_time,
            Some(measurement_time),
        );
    }
    group.bench_function("block_hash", |b| {
        b.iter(|| crypto::block_hash(black_box(&creator), black_box(&content)))
    });
    group.bench_function("verify", |b| {
        b.iter(|| {
            crypto::verify(
                black_box(&hash),
                black_box(&public_key),
                black_box(&signature),
            )
        })
    });
    group.finish();
}

fn isolated_config(check: &str) -> ValidationConfig {
    let mut config = ValidationConfig {
        check_content_hash: false,
        check_signature: false,
        check_sender: false,
        check_closure: false,
        check_chain_axiom: false,
        check_cordial: false,
    };
    match check {
        "floor" => {}
        "hash_only" => config.check_content_hash = true,
        "signature_only" => config.check_signature = true,
        "sender_only" => config.check_sender = true,
        "closure_only" => config.check_closure = true,
        "chain_axiom_only" => config.check_chain_axiom = true,
        "cordial_only" => config.check_cordial = true,
        _ => panic!("unknown isolated check: {check}"),
    }
    config
}

enum IsolatedExpectation {
    InvalidContentHash {
        expected: [u8; 32],
        actual: [u8; 32],
    },
    InvalidSignature,
    UnknownSender {
        creator: NodeId,
    },
    MissingPredecessors {
        missing: Vec<BlockIdentity>,
    },
    Equivocation,
    NotCordial {
        missing_tips: Vec<BlockIdentity>,
    },
}

fn assert_isolated_error(errors: &[InvalidBlock], expected: &IsolatedExpectation) {
    match expected {
        IsolatedExpectation::InvalidContentHash { expected, actual } => assert_eq!(
            errors,
            [InvalidBlock::InvalidContentHash {
                expected: *expected,
                actual: *actual,
            }]
        ),
        IsolatedExpectation::InvalidSignature => {
            assert_eq!(errors, [InvalidBlock::InvalidSignature])
        }
        IsolatedExpectation::UnknownSender { creator } => assert_eq!(
            errors,
            [InvalidBlock::UnknownSender {
                creator: creator.clone(),
            }]
        ),
        IsolatedExpectation::MissingPredecessors { missing } => assert_eq!(
            errors,
            [InvalidBlock::MissingPredecessors {
                missing: missing.clone(),
            }]
        ),
        IsolatedExpectation::Equivocation => {
            assert!(matches!(errors, [InvalidBlock::Equivocation { .. }]))
        }
        IsolatedExpectation::NotCordial { missing_tips } => assert_eq!(
            errors,
            [InvalidBlock::NotCordial {
                missing_tips: missing_tips.clone(),
            }]
        ),
    }
}

fn isolated_reject_candidate(
    check: &str,
    dag: &Blocklace,
    candidate: &Block,
    validators: usize,
) -> (Block, IsolatedExpectation) {
    let mut mutated = candidate.clone();
    match check {
        "floor" => panic!("floor has no reject case"),
        "hash_only" => {
            mutated.identity.content_hash[0] ^= 0xFF;
            (
                mutated,
                IsolatedExpectation::InvalidContentHash {
                    expected: candidate.identity.content_hash,
                    actual: {
                        let mut value = candidate.identity.content_hash;
                        value[0] ^= 0xFF;
                        value
                    },
                },
            )
        }
        "signature_only" => {
            mutated.identity.signature = vec![0xFF];
            (mutated, IsolatedExpectation::InvalidSignature)
        }
        "sender_only" => {
            let unknown = NodeId(vec![0xEE; 33]);
            mutated.identity.creator = unknown.clone();
            (
                mutated,
                IsolatedExpectation::UnknownSender { creator: unknown },
            )
        }
        "closure_only" => {
            let phantom =
                support::block(support::node(validators), u64::MAX, Default::default(), 8).identity;
            mutated.content.predecessors.insert(phantom.clone());
            (
                mutated,
                IsolatedExpectation::MissingPredecessors {
                    missing: vec![phantom],
                },
            )
        }
        "chain_axiom_only" => {
            let key = k256::ecdsa::SigningKey::from_slice(&[1u8; 32]).expect("fixture key");
            assert_eq!(
                NodeId(
                    key.verifying_key()
                        .to_encoded_point(true)
                        .as_bytes()
                        .to_vec()
                ),
                candidate.identity.creator,
                "fixture creator must be the first signing key"
            );
            let fork = support::signed_block(&key, u64::MAX, HashSet::new());
            (fork, IsolatedExpectation::Equivocation)
        }
        "cordial_only" => {
            let tip = dag
                .tip_of(&candidate.identity.creator)
                .expect("candidate creator has history");
            let mut predecessors = candidate.content.predecessors.clone();
            predecessors.remove(&tip.identity);
            mutated.content.predecessors = predecessors;
            mutated.identity.content_hash =
                crypto::block_hash(&mutated.identity.creator, &mutated.content);
            let missing_tips = vec![tip.identity];
            (mutated, IsolatedExpectation::NotCordial { missing_tips })
        }
        _ => unreachable!(),
    }
}

fn isolated_base(
    cell: &OnceCell<(Blocklace, HashMap<NodeId, u64>, Block)>,
    validators: usize,
    count: usize,
) -> &(Blocklace, HashMap<NodeId, u64>, Block) {
    cell.get_or_init(|| {
        eprintln!("fixture: block_validation/checks_isolated/base/v{validators}/{count}");
        let (dag, bonds, candidate) = support::signed_dag_with(validators, count);
        assert!(!candidate.identity.signature.is_empty());
        (dag, bonds, candidate)
    })
}

fn bench_isolated_checks(c: &mut Criterion) {
    let routine = !support::large();
    let sizes = if support::smoke() {
        vec![8, 16]
    } else {
        support::sizes(&[16, 32], &[16, 32, 100, 1_000, 4_000])
    };
    let validator_sets = if support::smoke() {
        vec![4]
    } else {
        vec![4, 10]
    };
    let sample_size = if routine { 10 } else { 20 };
    let warm_up_time = routine.then(|| Duration::from_millis(250));
    let measurement_time = if routine {
        Duration::from_millis(250)
    } else {
        Duration::from_secs(2)
    };
    let group_id = "block_validation/checks_isolated";
    let mut group = c.benchmark_group(group_id);
    cordial_miners_core::configure_benchmark_group!(
        &mut group,
        group_id,
        serde_json::json!({"block_counts": sizes, "validator_sets": validator_sets}),
        Some(sample_size),
        warm_up_time,
        Some(measurement_time),
    );
    for validators in validator_sets {
        for n in sizes.clone() {
            let count = support::history_len(n, validators);
            let base = OnceCell::new();
            for check in [
                "floor",
                "hash_only",
                "signature_only",
                "sender_only",
                "closure_only",
                "chain_axiom_only",
                "cordial_only",
            ] {
                let accept_label = if validators == 4 {
                    check.to_string()
                } else {
                    format!("{check}/v{validators}")
                };
                cordial_miners_core::record_benchmark_workload!(
                    group_id,
                    &accept_label,
                    Some(&count.to_string()),
                    serde_json::json!({
                        "fixture": "signed_dag_with",
                        "history_size": n,
                        "history_count": count,
                        "validator_count": validators,
                        "isolated_check": check,
                        "case": "accept",
                    }),
                    "Iter",
                    Some(sample_size),
                    warm_up_time,
                    Some(measurement_time),
                );
                group.bench_function(BenchmarkId::new(accept_label, count), |b| {
                    let (dag, bonds, candidate) = isolated_base(&base, validators, count);
                    let config = isolated_config(check);
                    assert!(
                        validate_block(candidate, dag, bonds, &config).is_valid(),
                        "accept fixture invalid for {check}"
                    );
                    b.iter(|| {
                        validate_block(
                            black_box(candidate),
                            black_box(dag),
                            black_box(bonds),
                            black_box(&isolated_config(check)),
                        )
                    });
                });

                let reject_in_mode = if support::smoke() {
                    validators == 4 && n == sizes[0]
                } else if support::large() {
                    true
                } else {
                    validators == 4
                };
                if check == "floor" || !reject_in_mode {
                    continue;
                }
                let reject_label = if validators == 4 {
                    format!("{check}_reject")
                } else {
                    format!("{check}_reject/v{validators}")
                };
                cordial_miners_core::record_benchmark_workload!(
                    group_id,
                    &reject_label,
                    Some(&count.to_string()),
                    serde_json::json!({
                        "fixture": "signed_dag_with",
                        "history_size": n,
                        "history_count": count,
                        "validator_count": validators,
                        "isolated_check": check,
                        "case": "reject",
                    }),
                    "Iter",
                    Some(sample_size),
                    warm_up_time,
                    Some(measurement_time),
                );
                group.bench_function(BenchmarkId::new(reject_label, count), |b| {
                    let (dag, bonds, candidate) = isolated_base(&base, validators, count);
                    let config = isolated_config(check);
                    assert!(
                        validate_block(candidate, dag, bonds, &config).is_valid(),
                        "accept fixture invalid for {check}"
                    );
                    let (mutated, expected) =
                        isolated_reject_candidate(check, dag, candidate, validators);
                    let result = validate_block(&mutated, dag, bonds, &config);
                    assert_isolated_error(result.errors(), &expected);
                    b.iter(|| {
                        validate_block(
                            black_box(&mutated),
                            black_box(dag),
                            black_box(bonds),
                            black_box(&isolated_config(check)),
                        )
                    });
                });
            }
        }
    }
    group.finish();
}

fn bench_insertion(c: &mut Criterion) {
    let routine = !support::large();
    let sizes = if support::smoke() {
        vec![8, 16]
    } else {
        support::sizes(&[16, 32], &[16, 32, 100, 1_000, 4_000])
    };
    let validator_sets = if support::smoke() {
        vec![4]
    } else {
        vec![4, 10]
    };
    let sample_size = if routine { 10 } else { 20 };
    let warm_up_time = routine.then(|| Duration::from_millis(250));
    let measurement_time = if routine {
        Duration::from_millis(250)
    } else {
        Duration::from_secs(2)
    };
    let group_id = "block_validation/insertion";
    let mut group = c.benchmark_group(group_id);
    cordial_miners_core::configure_benchmark_group!(
        &mut group,
        group_id,
        serde_json::json!({"block_counts": sizes, "validator_sets": validator_sets}),
        Some(sample_size),
        warm_up_time,
        Some(measurement_time),
    );
    for validators in validator_sets {
        for n in sizes.clone() {
            let count = support::history_len(n, validators);
            for (name, verified, use_secp) in [
                ("raw_insert_fixture_verifier", false, false),
                ("raw_insert_secp256k1", false, true),
                ("validated_insert_graph_only", true, false),
            ] {
                let fixture = OnceCell::new();
                let label = if validators == 4 {
                    name.to_string()
                } else {
                    format!("{name}/v{validators}")
                };
                let batch_size = BatchSize::PerIteration;
                let batching_mode = format!("{batch_size:?}");
                cordial_miners_core::record_benchmark_workload!(
                    group_id,
                    &label,
                    Some(&count.to_string()),
                    serde_json::json!({
                        "fixture": "signed_dag_with",
                        "history_size": n,
                        "history_count": count,
                        "validator_count": validators,
                        "insert_operation": name,
                        "use_secp256k1": use_secp,
                        "validated": verified,
                        "validation_configuration": if verified {
                            "default_without_signature"
                        } else {
                            "not_applicable"
                        },
                        "payload_bytes": 256,
                    }),
                    &batching_mode,
                    Some(sample_size),
                    warm_up_time,
                    Some(measurement_time),
                );
                group.bench_function(BenchmarkId::new(label, count), |b| {
                    let (dag, bonds, candidate, ordered) = fixture.get_or_init(|| {
                        eprintln!(
                            "fixture: block_validation/insertion/{name}/v{validators}/{count}"
                        );
                        let (dag, bonds, candidate) = support::signed_dag_with(validators, count);
                        let history: HashSet<_> = dag
                            .dom()
                            .iter()
                            .map(|id| dag.get(id).expect("signed history"))
                            .collect();
                        let ordered = cordial_miners_core::consensus::xsort(&history)
                            .expect("signed topology");
                        let (mut fresh, weights, mut value) =
                            fresh_history(&dag, &ordered, &bonds, &candidate);
                        let config = if verified {
                            ValidationConfig {
                                check_signature: false,
                                ..ValidationConfig::default()
                            }
                        } else {
                            ValidationConfig::default()
                        };
                        let inserted = if verified {
                            validated_insert(
                                value.take().expect("candidate"),
                                &mut fresh,
                                &weights,
                                &config,
                            )
                            .is_valid()
                        } else if use_secp {
                            fresh
                                .insert(value.take().expect("candidate"), &Secp256k1Scheme)
                                .is_ok()
                        } else {
                            fresh
                                .insert(value.take().expect("candidate"), &support::FixtureVerifier)
                                .is_ok()
                        };
                        assert!(inserted);
                        assert_eq!(fresh.dom().len(), count + 1);
                        (dag, bonds, candidate, ordered)
                    });
                    b.iter_batched_ref(
                        || fresh_history(dag, ordered, bonds, candidate),
                        |(fresh, bonds, candidate)| {
                            let owned = candidate.take().expect("fresh candidate");
                            if verified {
                                black_box(validated_insert(
                                    owned,
                                    fresh,
                                    bonds,
                                    &ValidationConfig {
                                        check_signature: false,
                                        ..ValidationConfig::default()
                                    },
                                ));
                            } else if use_secp {
                                let _ = black_box(fresh.insert(owned, &Secp256k1Scheme));
                            } else {
                                let _ = black_box(fresh.insert(owned, &support::FixtureVerifier));
                            }
                        },
                        batch_size,
                    );
                });
            }
        }
    }
    group.finish();
}

fn scenario_fixture(
    case: &str,
    validators: usize,
    count: usize,
) -> (Blocklace, HashMap<NodeId, u64>, Block, ValidationConfig) {
    let config = ValidationConfig::strict();
    match case {
        "missing_parent" => {
            let (dag, bonds, candidate) = support::signed_dag_with(validators, count);
            let phantom =
                support::block(support::node(validators), u64::MAX, HashSet::new(), 8).identity;
            let mut content = candidate.content.clone();
            content.predecessors.insert(phantom.clone());
            let creator = candidate.identity.creator;
            let content_hash = crypto::block_hash(&creator, &content);
            let candidate = Block {
                identity: BlockIdentity {
                    content_hash,
                    creator,
                    signature: crypto::sign(&content_hash, &[1u8; 32]),
                },
                content,
            };
            let result = validate_block(&candidate, &dag, &bonds, &config);
            assert_eq!(
                result.errors(),
                [InvalidBlock::MissingPredecessors {
                    missing: vec![phantom],
                }]
            );
            (dag, bonds, candidate, config)
        }
        "equivocation" => {
            let (dag, bonds, _) = support::signed_dag_with(validators, count);
            let key = SigningKey::from_slice(&[1u8; 32]).expect("fixture key");
            let candidate = support::signed_block(&key, u64::MAX, HashSet::new());
            let result = validate_block(&candidate, &dag, &bonds, &config);
            assert!(
                result.errors().iter().any(|error| matches!(
                    error,
                    InvalidBlock::Equivocation { conflicting }
                        if conflicting.creator == candidate.identity.creator
                )),
                "expected an equivocation naming validator 0: {:?}",
                result.errors()
            );
            (dag, bonds, candidate, config)
        }
        "hidden_equivocation" => {
            let (mut dag, bonds, candidate) = support::signed_dag_with(validators, count);
            let key = SigningKey::from_slice(&[2u8; 32]).expect("fixture key");
            let extra = support::signed_block(&key, u64::MAX, HashSet::new());
            dag.insert(extra.clone(), &Secp256k1Scheme)
                .expect("insert known fork");
            let result = validate_block(&candidate, &dag, &bonds, &config);
            assert_eq!(
                result.errors(),
                [InvalidBlock::HiddenEquivocation {
                    creator: extra.identity.creator.clone(),
                    round: 0,
                    hidden: vec![extra.identity],
                }]
            );
            (dag, bonds, candidate, config)
        }
        "unknown_sender" => {
            let (dag, bonds, original) = support::signed_dag_with(validators, count);
            let key = SigningKey::from_slice(&[0x55; 32]).expect("fixture key");
            let candidate =
                support::signed_block(&key, u64::MAX, original.content.predecessors.clone());
            let result = validate_block(&candidate, &dag, &bonds, &config);
            assert_eq!(
                result.errors(),
                [InvalidBlock::UnknownSender {
                    creator: candidate.identity.creator.clone(),
                }]
            );
            (dag, bonds, candidate, config)
        }
        "invalid_signature" => {
            let (dag, bonds, mut candidate) = support::signed_dag_with(validators, count);
            candidate.identity.signature = vec![0xFF];
            let result = validate_block(&candidate, &dag, &bonds, &config);
            assert_eq!(result.errors(), [InvalidBlock::InvalidSignature]);
            (dag, bonds, candidate, config)
        }
        "invalid_content_hash" => {
            let (dag, bonds, mut candidate) = support::signed_dag_with(validators, count);
            let expected = candidate.identity.content_hash;
            candidate.identity.content_hash[0] ^= 0xFF;
            candidate.identity.signature =
                crypto::sign(&candidate.identity.content_hash, &[1u8; 32]);
            let actual = candidate.identity.content_hash;
            let result = validate_block(&candidate, &dag, &bonds, &config);
            assert_eq!(
                result.errors(),
                [InvalidBlock::InvalidContentHash { expected, actual }]
            );
            (dag, bonds, candidate, config)
        }
        _ => panic!("unknown scenario: {case}"),
    }
}

fn bench_scenarios(c: &mut Criterion) {
    let routine = !support::large();
    let sizes = if support::smoke() {
        vec![8, 16]
    } else {
        support::sizes(&[16, 32], &[16, 32, 100, 1_000, 4_000])
    };
    let validator_sets = if support::smoke() {
        vec![4]
    } else {
        vec![4, 10]
    };
    let sample_size = if routine { 10 } else { 20 };
    let warm_up_time = routine.then(|| Duration::from_millis(250));
    let measurement_time = if routine {
        Duration::from_millis(250)
    } else {
        Duration::from_secs(2)
    };
    let group_id = "block_validation/scenarios";
    let mut group = c.benchmark_group(group_id);
    cordial_miners_core::configure_benchmark_group!(
        &mut group,
        group_id,
        serde_json::json!({"block_counts": sizes, "validator_sets": validator_sets}),
        Some(sample_size),
        warm_up_time,
        Some(measurement_time),
    );
    for validators in validator_sets {
        for n in sizes.clone() {
            let count = support::history_len(n, validators);
            for case in [
                "missing_parent",
                "equivocation",
                "hidden_equivocation",
                "unknown_sender",
                "invalid_signature",
                "invalid_content_hash",
            ] {
                let fixture = OnceCell::new();
                let label = if validators == 4 {
                    case.to_string()
                } else {
                    format!("{case}/v{validators}")
                };
                cordial_miners_core::record_benchmark_workload!(
                    group_id,
                    &label,
                    Some(&count.to_string()),
                    serde_json::json!({
                        "fixture": "validation_scenario",
                        "scenario": case,
                        "history_size": n,
                        "history_count": count,
                        "validator_count": validators,
                        "validation_configuration": "strict",
                    }),
                    "Iter",
                    Some(sample_size),
                    warm_up_time,
                    Some(measurement_time),
                );
                group.bench_function(BenchmarkId::new(label, count), |b| {
                    let (dag, bonds, candidate, config) = fixture.get_or_init(|| {
                        eprintln!(
                            "fixture: block_validation/scenarios/{case}/v{validators}/{count}"
                        );
                        scenario_fixture(case, validators, count)
                    });
                    b.iter(|| {
                        validate_block(
                            black_box(candidate),
                            black_box(dag),
                            black_box(bonds),
                            black_box(config),
                        )
                    });
                });
            }
        }
    }
    group.finish();
}

struct BufferFixture {
    history: Blocklace,
    ordered: Vec<BlockIdentity>,
    bonds: HashMap<NodeId, u64>,
    candidate: Block,
    parent: Option<Block>,
    missing: HashSet<BlockIdentity>,
    config: ValidationConfig,
}

fn rebuild_blocklace(
    dag: &Blocklace,
    ordered: &[BlockIdentity],
    extra: Option<&Block>,
) -> Blocklace {
    let mut fresh = Blocklace::new();
    for id in ordered {
        fresh
            .insert(
                dag.get(id).expect("history block"),
                &support::FixtureVerifier,
            )
            .expect("rebuild");
    }
    if let Some(block) = extra {
        fresh
            .insert(block.clone(), &support::FixtureVerifier)
            .expect("insert setup parent");
    }
    fresh
}

fn buffer_fixture(case: &str, validators: usize, count: usize) -> BufferFixture {
    let (history, bonds, base_candidate) = support::signed_dag_with(validators, count);
    let history_blocks: HashSet<_> = history
        .dom()
        .iter()
        .map(|id| history.get(id).expect("signed history"))
        .collect();
    let ordered = cordial_miners_core::consensus::xsort(&history_blocks).expect("signed topology");
    let key0 = SigningKey::from_slice(&[1u8; 32]).expect("fixture key");
    let key1 = SigningKey::from_slice(&[2u8; 32]).expect("fixture key");
    let config = ValidationConfig::strict();

    let (parent, candidate) = match case {
        "retry_resolves" | "retry_still_missing" => {
            let parent =
                support::signed_block(&key1, u64::MAX, base_candidate.content.predecessors.clone());
            let mut predecessors = base_candidate.content.predecessors.clone();
            predecessors.insert(parent.identity.clone());
            let candidate = support::signed_block(&key0, u64::MAX - 1, predecessors);
            (Some(parent), candidate)
        }
        "retry_rejects_equivocation" => {
            let parent = support::signed_block(&key1, u64::MAX, HashSet::new());
            let candidate = support::signed_block(
                &key0,
                u64::MAX - 1,
                HashSet::from([parent.identity.clone()]),
            );
            (Some(parent), candidate)
        }
        _ => panic!("unknown buffer case: {case}"),
    };

    let missing: HashSet<BlockIdentity> = candidate
        .content
        .predecessors
        .iter()
        .filter(|predecessor| history.content(predecessor).is_none())
        .cloned()
        .collect();
    assert_eq!(
        missing.len(),
        1,
        "fixture must have exactly one missing parent"
    );

    let include_parent = case != "retry_still_missing";
    let mut check_dag = rebuild_blocklace(
        &history,
        &ordered,
        include_parent.then_some(parent.as_ref().expect("parent")),
    );
    let mut check_buffer = PendingBlockBuffer::new();
    assert_eq!(
        check_buffer
            .buffer_block_with_missing_predecessors_known(candidate.clone(), missing.clone()),
        BufferOutcome::Buffered
    );
    let rejected = check_buffer.retry_buffered_blocks(&mut check_dag, &bonds, &config);
    match case {
        "retry_resolves" => {
            assert!(rejected.is_empty());
            assert!(check_dag.get(&candidate.identity).is_some());
            assert!(check_buffer.buffered_blocks.is_empty());
        }
        "retry_still_missing" => {
            assert!(rejected.is_empty());
            assert!(check_dag.get(&candidate.identity).is_none());
            assert!(
                check_buffer
                    .buffered_blocks
                    .contains_key(&candidate.identity)
            );
        }
        "retry_rejects_equivocation" => {
            assert_eq!(rejected.len(), 1);
            assert_eq!(rejected[0].0.identity, candidate.identity);
            assert!(
                rejected[0]
                    .1
                    .iter()
                    .any(|error| matches!(error, InvalidBlock::Equivocation { .. })),
                "expected equivocation after parent arrives: {:?}",
                rejected[0].1
            );
            assert!(check_dag.get(&candidate.identity).is_none());
            assert!(check_buffer.buffered_blocks.is_empty());
        }
        _ => unreachable!(),
    }

    BufferFixture {
        history,
        ordered,
        bonds,
        candidate,
        parent,
        missing,
        config,
    }
}

fn bench_missing_parent_buffer(c: &mut Criterion) {
    let routine = !support::large();
    let sizes = if support::smoke() {
        vec![8, 16]
    } else {
        support::sizes(&[16, 32], &[16, 32, 100, 1_000])
    };
    let validator_sets = if support::smoke() {
        vec![4]
    } else {
        vec![4, 10]
    };
    let warm_up_time = routine.then(|| Duration::from_millis(250));
    let measurement_time = if routine {
        Duration::from_millis(250)
    } else {
        Duration::from_secs(2)
    };
    let group_id = "block_validation/missing_parent_buffer";
    let mut group = c.benchmark_group(group_id);
    cordial_miners_core::configure_benchmark_group!(
        &mut group,
        group_id,
        serde_json::json!({"block_counts": sizes, "validator_sets": validator_sets}),
        Some(10),
        warm_up_time,
        Some(measurement_time),
    );
    for validators in validator_sets {
        for n in sizes.clone() {
            let count = support::history_len(n, validators);
            for case in [
                "retry_resolves",
                "retry_still_missing",
                "retry_rejects_equivocation",
            ] {
                let fixture = OnceCell::new();
                let label = if validators == 4 {
                    case.to_string()
                } else {
                    format!("{case}/v{validators}")
                };
                let batch_size = BatchSize::PerIteration;
                let batching_mode = format!("{batch_size:?}");
                cordial_miners_core::record_benchmark_workload!(
                    group_id,
                    &label,
                    Some(&count.to_string()),
                    serde_json::json!({
                        "fixture": "pending_parent_buffer",
                        "case": case,
                        "history_size": n,
                        "history_count": count,
                        "validator_count": validators,
                        "include_parent_in_setup": case != "retry_still_missing",
                        "validation_configuration": "strict",
                    }),
                    &batching_mode,
                    Some(10),
                    warm_up_time,
                    Some(measurement_time),
                );
                group.bench_function(BenchmarkId::new(label, count), |b| {
                    let fixture = fixture.get_or_init(|| {
                        eprintln!(
                            "fixture: block_validation/missing_parent_buffer/{case}/v{validators}/{count}"
                        );
                        buffer_fixture(case, validators, count)
                    });
                    let include_parent = case != "retry_still_missing";
                    b.iter_batched_ref(
                        || {
                            let dag = rebuild_blocklace(
                                &fixture.history,
                                &fixture.ordered,
                                include_parent.then_some(fixture.parent.as_ref().expect("parent")),
                            );
                            let mut buffer = PendingBlockBuffer::new();
                            assert_eq!(
                                buffer.buffer_block_with_missing_predecessors_known(
                                    fixture.candidate.clone(),
                                    fixture.missing.clone(),
                                ),
                                BufferOutcome::Buffered
                            );
                            (dag, buffer)
                        },
                        |(dag, buffer)| {
                            black_box(buffer.retry_buffered_blocks(
                                dag,
                                &fixture.bonds,
                                &fixture.config,
                            ))
                        },
                        batch_size,
                    );
                });
            }
        }
    }
    group.finish();
}
criterion_group!(benches, bench_validation);
criterion_main!(benches);
