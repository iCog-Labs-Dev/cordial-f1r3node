//! Block validation and insertion workloads over parameterized validator sets.
//!
//! Timing boundaries:
//! - Key derivation, signing, fixture verification, DAG construction, and
//!   per-case preflight checks are setup and never timed.
//! - `validate_*` and `checks_isolated` time only `validate_block` against a
//!   prepared DAG and candidate; the candidate signature is genuinely signed.
//! - `primitives` time only `crypto::block_hash` or `crypto::verify` on a
//!   fixed 256-byte payload, independent of DAG size.
//! - `checks_isolated` enables exactly one `ValidationConfig` check per case;
//!   `floor` disables all toggles and measures only the mandatory
//!   identity-collision and missing-predecessor scans.
//! - `insertion` times one insertion into a freshly rebuilt history per
//!   iteration. History reconstruction is untimed setup. `FixtureVerifier`
//!   exercises `Blocklace::insert` without cryptography (closure check and
//!   commit only); `Secp256k1Scheme` adds signature verification. `Blocklace`
//!   insertion does not run hash, sender, chain-axiom, or cordial checks.
use cordial_miners_core::Block;
use cordial_miners_core::bench_support as support;
use cordial_miners_core::blocklace::Blocklace;
use cordial_miners_core::consensus::validation::{
    InvalidBlock, ValidationConfig, validate_block, validated_insert,
};
use cordial_miners_core::crypto::{self, Secp256k1Scheme};
use cordial_miners_core::types::{BlockIdentity, NodeId};
use criterion::{BatchSize, BenchmarkId, Criterion, criterion_group, criterion_main};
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
    let mut group = c.benchmark_group("block_validation");
    group.sample_size(20);
    group.measurement_time(Duration::from_secs(2));
    let sizes = if support::smoke() {
        vec![8, 16]
    } else {
        // Strict validation scales steeply with history depth. Routine measurements
        // stay small; thousand-block histories are explicitly opt-in.
        support::sizes(&[16, 32], &[16, 32, 100, 1_000, 4_000])
    };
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
                BatchSize::PerIteration,
            );
        });
    }
    group.finish();

    bench_primitives(c);
    bench_isolated_checks(c);
    bench_insertion(c);
}

fn bench_primitives(c: &mut Criterion) {
    let mut group = c.benchmark_group("block_validation/primitives");
    group.sample_size(20);
    group.measurement_time(Duration::from_secs(2));

    let creator = support::node(0);
    let content = cordial_miners_core::types::BlockContent {
        payload: vec![0xAB; 256],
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

fn isolated_candidate(
    check: &str,
    dag: &Blocklace,
    bonds: &HashMap<NodeId, u64>,
    candidate: &Block,
    validators: usize,
) -> (Block, Option<IsolatedExpectation>) {
    let config = isolated_config(check);
    assert!(validate_block(candidate, dag, bonds, &config).is_valid());
    let mut mutated = candidate.clone();
    match check {
        "floor" => (mutated, None),
        "hash_only" => {
            mutated.identity.content_hash[0] ^= 0xFF;
            (
                mutated,
                Some(IsolatedExpectation::InvalidContentHash {
                    expected: candidate.identity.content_hash,
                    actual: {
                        let mut value = candidate.identity.content_hash;
                        value[0] ^= 0xFF;
                        value
                    },
                }),
            )
        }
        "signature_only" => {
            mutated.identity.signature = vec![0xFF];
            (mutated, Some(IsolatedExpectation::InvalidSignature))
        }
        "sender_only" => {
            let unknown = NodeId(vec![0xEE; 33]);
            mutated.identity.creator = unknown.clone();
            (
                mutated,
                Some(IsolatedExpectation::UnknownSender { creator: unknown }),
            )
        }
        "closure_only" => {
            let phantom =
                support::block(support::node(validators), u64::MAX, Default::default(), 8).identity;
            mutated.content.predecessors.insert(phantom.clone());
            (
                mutated,
                Some(IsolatedExpectation::MissingPredecessors {
                    missing: vec![phantom],
                }),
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
            (fork, Some(IsolatedExpectation::Equivocation))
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
            (
                mutated,
                Some(IsolatedExpectation::NotCordial { missing_tips }),
            )
        }
        _ => unreachable!(),
    }
}

fn bench_isolated_checks(c: &mut Criterion) {
    let mut group = c.benchmark_group("block_validation/checks_isolated");
    group.sample_size(20);
    group.measurement_time(Duration::from_secs(2));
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
    for validators in validator_sets {
        for n in sizes.clone() {
            let count = support::history_len(n, validators);
            for check in [
                "floor",
                "hash_only",
                "signature_only",
                "sender_only",
                "closure_only",
                "chain_axiom_only",
                "cordial_only",
            ] {
                let fixture = OnceCell::new();
                let label = if validators == 4 {
                    check.to_string()
                } else {
                    format!("{check}/v{validators}")
                };
                group.bench_function(BenchmarkId::new(label, count), |b| {
                    let (dag, bonds, candidate, _) = fixture.get_or_init(|| {
                        eprintln!(
                            "fixture: block_validation/checks_isolated/{check}/v{validators}/{count}"
                        );
                        let (dag, bonds, candidate) = support::signed_dag_with(validators, count);
                        assert!(!candidate.identity.signature.is_empty());
                        let config = isolated_config(check);
                        assert!(validate_block(&candidate, &dag, &bonds, &config).is_valid());
                        let (mutated, expected) =
                            isolated_candidate(check, &dag, &bonds, &candidate, validators);
                        if let Some(expected) = expected {
                            let result = validate_block(&mutated, &dag, &bonds, &config);
                            assert_isolated_error(result.errors(), &expected);
                        } else {
                            assert!(validate_block(&mutated, &dag, &bonds, &config).is_valid());
                        }
                        (dag, bonds, candidate, mutated)
                    });
                    b.iter(|| {
                        validate_block(
                            black_box(candidate),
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
    let mut group = c.benchmark_group("block_validation/insertion");
    group.sample_size(20);
    group.measurement_time(Duration::from_secs(2));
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
                        BatchSize::PerIteration,
                    );
                });
            }
        }
    }
    group.finish();
}
criterion_group!(benches, bench_validation);
criterion_main!(benches);
