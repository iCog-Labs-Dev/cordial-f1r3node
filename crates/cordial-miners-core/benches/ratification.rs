//! Approval, ratification, super-ratification, supermajority and outcome
//! workloads over prepared DAGs.
//!
//! DAGs, witness sets, bonds and preflight checks are setup; cold cases rebuild
//! the DAG in setup. Timed regions call one public consensus API.
use cordial_miners_core::Block;
use cordial_miners_core::bench_support::{self as support, Distribution};
use cordial_miners_core::blocklace::Blocklace;
use cordial_miners_core::consensus::{
    ThresholdCertificate, WeightSnapshot, approves, approving_blocks, is_final_leader,
    is_weighted_final_leader, is_weighted_supermajority, leader_block_for_wave, ratifies,
    super_ratifies, weighted_approving_creators, weighted_ratifies, weighted_ratifies_certificate,
    weighted_super_ratifies, weighted_super_ratifies_certificate,
};
use cordial_miners_core::simulation::adversary::max_byzantine_faults;
use cordial_miners_core::types::{BlockIdentity, NodeId};
use criterion::measurement::WallTime;
use criterion::{
    BatchSize, BenchmarkGroup, BenchmarkId, Criterion, criterion_group, criterion_main,
};
use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::hint::black_box;
use std::time::Duration;

struct Fixture {
    blocks: Vec<Block>,
    dag: Blocklace,
    bonds: HashMap<NodeId, u64>,
    leader: Block,
    witness: HashSet<Block>,
    round2: Block,
    round1: Block,
    observed_approver: BlockIdentity,
    observed_target: BlockIdentity,
    unobserved_approver: BlockIdentity,
    unobserved_target: BlockIdentity,
}

struct EquivFixture {
    blocks: Vec<Block>,
    dag: Blocklace,
    target: Block,
    approver: BlockIdentity,
}

#[derive(Clone, Copy)]
struct FixtureSpec {
    validators: usize,
    waves: usize,
    distribution: Distribution,
    include_cold: bool,
}

#[derive(Clone, Copy)]
struct MeasurementSettings {
    sample_size: usize,
    warm_up_time: Option<Duration>,
    measurement_time: Duration,
}

fn record_workload(
    group_id: &str,
    function_id: &str,
    value_str: &str,
    fixture: serde_json::Value,
    batching: &str,
    settings: MeasurementSettings,
) {
    cordial_miners_core::bench_support::record_workload_configuration(
        group_id,
        function_id,
        Some(value_str),
        fixture,
        cordial_miners_core::bench_support::WorkloadMeasurementSettings {
            sample_size: Some(settings.sample_size),
            warm_up_time: settings.warm_up_time,
            measurement_time: Some(settings.measurement_time),
            batching_mode: Some(batching.to_owned()),
        },
    );
}

fn weight_values(distribution: Distribution, validators: usize) -> Vec<u64> {
    let weights = support::weights(distribution, validators);
    (0..validators)
        .map(|index| weights[&support::node(index)])
        .collect()
}

fn verify_certificate(
    certificate: Option<ThresholdCertificate>,
    expected: bool,
    bonds: &HashMap<NodeId, u64>,
) {
    assert_eq!(certificate.is_some(), expected);
    if let Some(certificate) = certificate {
        assert!(certificate.satisfies_threshold());
        assert!(certificate.verify_quorum_against(&WeightSnapshot::from_bonds(bonds)));
    }
}

fn make_fixture(validators: usize, waves: usize, distribution: Distribution) -> Fixture {
    let layers = support::rounds(validators, waves * 3);
    let blocks = support::flatten(&layers);
    let dag = support::insert_all(&blocks);
    let bonds = support::weights(distribution, validators);
    let leader = layers[0][0].clone();
    let witness = support::witness_blocks(&dag, 0, 2);
    let round2 = layers[2][1].clone();
    let round1 = layers[1][1].clone();
    let observed_approver = layers[2][0].identity.clone();
    let observed_target = leader.identity.clone();
    let unobserved_approver = layers[2][0].identity.clone();
    let unobserved_target = layers[2][1].identity.clone();
    let all_creators: HashSet<_> = (0..validators).map(support::node).collect();
    let n = validators;
    let f = max_byzantine_faults(validators);
    let leader_selection = support::rotating_leader(validators);

    assert!(approves(&dag, &observed_approver, &observed_target));
    assert!(!approves(&dag, &unobserved_approver, &unobserved_target));
    assert!(ratifies(&dag, &round2, &leader, n, f));
    assert!(!ratifies(&dag, &round1, &leader, n, f));

    let expected_round1_weighted =
        is_weighted_supermajority(&HashSet::from([support::node(0), support::node(1)]), &bonds);
    assert!(weighted_ratifies(&dag, &round2, &leader, &bonds));
    assert_eq!(
        weighted_ratifies(&dag, &round1, &leader, &bonds),
        expected_round1_weighted
    );
    verify_certificate(
        weighted_ratifies_certificate(&dag, &round2, &leader, &bonds),
        true,
        &bonds,
    );
    verify_certificate(
        weighted_ratifies_certificate(&dag, &round1, &leader, &bonds),
        expected_round1_weighted,
        &bonds,
    );

    let approving = approving_blocks(&dag, &leader.identity);
    assert!(approving.contains(&leader));
    assert!(approving.contains(&round2));
    assert_eq!(
        weighted_approving_creators(&dag, &witness, &leader.identity, &bonds),
        all_creators
    );

    assert!(super_ratifies(&dag, &witness, &leader, n, f));
    assert!(weighted_super_ratifies(&dag, &witness, &leader, &bonds));
    verify_certificate(
        weighted_super_ratifies_certificate(&dag, &witness, &leader, &bonds),
        true,
        &bonds,
    );
    assert_eq!(
        weighted_super_ratifies(&dag, &witness, &leader, &bonds),
        is_weighted_final_leader(&dag, &leader.identity, 3, &bonds, leader_selection)
    );
    assert_eq!(
        super_ratifies(&dag, &witness, &leader, n, f),
        is_final_leader(&dag, &leader.identity, 3, n, f, leader_selection)
    );

    Fixture {
        blocks,
        dag,
        bonds,
        leader,
        witness,
        round2,
        round1,
        observed_approver,
        observed_target,
        unobserved_approver,
        unobserved_target,
    }
}

fn make_equiv_fixture(validators: usize, waves: usize) -> EquivFixture {
    let (layers, leader_blocks) = support::rounds_equivocating_leader(validators, waves * 3);
    assert_eq!(leader_blocks.len(), 2);
    let blocks = support::flatten(&layers);
    let dag = support::insert_all(&blocks);
    let approver = layers[2][0].identity.clone();
    let witness = support::witness_blocks(&dag, 0, 2);
    let bonds = support::weights(Distribution::Uniform, validators);
    let n = validators;
    let f = max_byzantine_faults(validators);
    let leader_selection = support::rotating_leader(validators);

    for leader in &leader_blocks {
        assert!(!approves(&dag, &approver, leader));
        let target = dag.get(leader).expect("leader fork block");
        let round2 = &layers[2][1];
        assert!(!ratifies(&dag, round2, &target, n, f));
        assert!(!weighted_ratifies(&dag, round2, &target, &bonds));
        verify_certificate(
            weighted_ratifies_certificate(&dag, round2, &target, &bonds),
            false,
            &bonds,
        );
        assert!(!super_ratifies(&dag, &witness, &target, n, f));
        assert!(!weighted_super_ratifies(&dag, &witness, &target, &bonds));
        verify_certificate(
            weighted_super_ratifies_certificate(&dag, &witness, &target, &bonds),
            false,
            &bonds,
        );
        assert!(!is_weighted_final_leader(
            &dag,
            leader,
            3,
            &bonds,
            leader_selection
        ));
        assert!(!is_final_leader(&dag, leader, 3, n, f, leader_selection));
    }
    assert_eq!(leader_block_for_wave(&dag, 0, 3, leader_selection), None);
    let target = dag
        .get(&leader_blocks[0])
        .expect("first equivocating leader block");

    EquivFixture {
        blocks,
        dag,
        target,
        approver,
    }
}

fn distribution_name(distribution: Distribution) -> &'static str {
    match distribution {
        Distribution::Uniform => "uniform",
        Distribution::Skewed => "skewed",
        Distribution::LongTail => "long_tail",
        Distribution::Boundary => "boundary",
    }
}

fn distributions() -> [Distribution; 4] {
    [
        Distribution::Uniform,
        Distribution::Skewed,
        Distribution::LongTail,
        Distribution::Boundary,
    ]
}

fn distributions_for(decision_sensitive: &[Distribution]) -> Vec<Distribution> {
    if support::smoke() || support::large() {
        return distributions().to_vec();
    }
    let mut selected = vec![Distribution::Uniform, Distribution::Skewed];
    for &distribution in decision_sensitive {
        if !selected.contains(&distribution) {
            selected.push(distribution);
        }
    }
    selected
}

fn include_cold(validators: usize, waves: usize) -> bool {
    validators <= 10 && (!support::large() || waves <= 3)
}

fn configure_timing(
    group: &mut BenchmarkGroup<'_, WallTime>,
    group_id: &str,
    heavy: bool,
    fixture_parameters: serde_json::Value,
) -> MeasurementSettings {
    let routine = !support::large();
    let sample_size = if routine || heavy { 10 } else { 20 };
    let warm_up_time = if routine {
        Some(Duration::from_millis(250))
    } else {
        None
    };
    let measurement_time = if routine {
        Duration::from_millis(250)
    } else {
        Duration::from_secs(2)
    };
    let settings = MeasurementSettings {
        sample_size,
        warm_up_time,
        measurement_time,
    };
    cordial_miners_core::configure_benchmark_group!(
        group,
        group_id,
        fixture_parameters,
        Some(settings.sample_size),
        settings.warm_up_time,
        Some(settings.measurement_time),
    );
    settings
}

fn configure_group(
    group: &mut BenchmarkGroup<'_, WallTime>,
    group_id: &str,
    validators: usize,
    waves: usize,
) -> MeasurementSettings {
    configure_timing(
        group,
        group_id,
        validators > 10 || waves > 3,
        serde_json::json!({"validators": validators, "waves": waves}),
    )
}

struct RatificationWorkloadSettings<'a> {
    group_id: &'a str,
    label: &'a str,
    spec: FixtureSpec,
    measurement_settings: MeasurementSettings,
}

fn bench_fixture_warm_cold<F, G>(
    group: &mut BenchmarkGroup<'_, WallTime>,
    fixture: &OnceCell<Fixture>,
    workload: RatificationWorkloadSettings<'_>,
    warm: F,
    cold: G,
) where
    F: Fn(&Fixture),
    G: Fn(&Blocklace, &Fixture),
{
    let RatificationWorkloadSettings {
        group_id,
        label,
        spec,
        measurement_settings,
    } = workload;
    let FixtureSpec {
        validators,
        waves,
        distribution,
        include_cold,
    } = spec;
    let bond_weights = support::weights(distribution, validators);
    let warm_value = format!("v{validators}_warm");
    let fixture_parameters = serde_json::json!({
        "fixture": "ratification_dag",
        "validators": validators,
        "waves": waves,
        "rounds": waves * 3,
        "block_count": validators * waves * 3,
        "distribution": distribution_name(distribution),
        "bond_weights": (0..validators)
            .map(|index| bond_weights[&support::node(index)])
            .collect::<Vec<_>>(),
        "wavelength": 3,
        "leader_selection": "rotating",
    });
    record_workload(
        group_id,
        label,
        &warm_value,
        fixture_parameters.clone(),
        "Iter",
        measurement_settings,
    );
    group.bench_function(
        BenchmarkId::new(label, format!("v{validators}_warm")),
        |b| {
            let fixture = fixture.get_or_init(|| make_fixture(validators, waves, distribution));
            b.iter(|| warm(fixture));
        },
    );
    if include_cold {
        let cold_value = format!("v{validators}_cold");
        let batch_size = BatchSize::PerIteration;
        record_workload(
            group_id,
            label,
            &cold_value,
            fixture_parameters,
            &format!("{batch_size:?}"),
            measurement_settings,
        );
        group.bench_function(
            BenchmarkId::new(label, format!("v{validators}_cold")),
            |b| {
                let fixture = fixture.get_or_init(|| make_fixture(validators, waves, distribution));
                b.iter_batched_ref(
                    || support::insert_all(&fixture.blocks),
                    |dag| cold(dag, fixture),
                    batch_size,
                );
            },
        );
    }
}

fn bench_equiv_warm_cold<F, G>(
    group: &mut BenchmarkGroup<'_, WallTime>,
    fixture: &OnceCell<EquivFixture>,
    workload: RatificationWorkloadSettings<'_>,
    warm: F,
    cold: G,
) where
    F: Fn(&EquivFixture),
    G: Fn(&Blocklace, &EquivFixture),
{
    let RatificationWorkloadSettings {
        group_id,
        label,
        spec,
        measurement_settings,
    } = workload;
    let FixtureSpec {
        validators,
        waves,
        include_cold,
        ..
    } = spec;
    let bond_weights = support::weights(Distribution::Uniform, validators);
    let warm_value = format!("v{validators}_warm");
    let fixture_parameters = serde_json::json!({
        "fixture": "equivocating_leader",
        "validators": validators,
        "waves": waves,
        "rounds": waves * 3,
        "block_count": validators * waves * 3 + 1,
        "bond_weights": (0..validators).map(|index| {
            bond_weights[&support::node(index)]
        }).collect::<Vec<_>>(),
        "wavelength": 3,
        "leader_selection": "rotating",
    });
    record_workload(
        group_id,
        label,
        &warm_value,
        fixture_parameters.clone(),
        "Iter",
        measurement_settings,
    );
    group.bench_function(
        BenchmarkId::new(label, format!("v{validators}_warm")),
        |b| {
            let fixture = fixture.get_or_init(|| make_equiv_fixture(validators, waves));
            b.iter(|| warm(fixture));
        },
    );
    if include_cold {
        let cold_value = format!("v{validators}_cold");
        let batch_size = BatchSize::PerIteration;
        record_workload(
            group_id,
            label,
            &cold_value,
            fixture_parameters,
            &format!("{batch_size:?}"),
            measurement_settings,
        );
        group.bench_function(
            BenchmarkId::new(label, format!("v{validators}_cold")),
            |b| {
                let fixture = fixture.get_or_init(|| make_equiv_fixture(validators, waves));
                b.iter_batched_ref(
                    || support::insert_all(&fixture.blocks),
                    |dag| cold(dag, fixture),
                    batch_size,
                );
            },
        );
    }
}

fn bench_approval(c: &mut Criterion) {
    let validator_sets = support::sizes(&[4, 10], &[4, 10, 50]);
    let wave_sets = support::sizes(&[1, 3], &[1, 3, 10]);

    let group_id = "ratification/approval";
    let mut group = c.benchmark_group(group_id);
    for &validators in &validator_sets {
        for &waves in &wave_sets {
            let settings = configure_group(&mut group, group_id, validators, waves);
            let include_cold = include_cold(validators, waves);
            let spec = FixtureSpec {
                validators,
                waves,
                distribution: Distribution::Uniform,
                include_cold,
            };
            let fixture = OnceCell::new();
            let observed_label = format!("approves_observed/w{waves}");
            bench_fixture_warm_cold(
                &mut group,
                &fixture,
                RatificationWorkloadSettings {
                    group_id,
                    label: &observed_label,
                    spec,
                    measurement_settings: settings,
                },
                |fixture| {
                    black_box(approves(
                        &fixture.dag,
                        &fixture.observed_approver,
                        &fixture.observed_target,
                    ));
                },
                |dag, fixture| {
                    black_box(approves(
                        dag,
                        &fixture.observed_approver,
                        &fixture.observed_target,
                    ));
                },
            );
            let unobserved_label = format!("approves_unobserved/w{waves}");
            bench_fixture_warm_cold(
                &mut group,
                &fixture,
                RatificationWorkloadSettings {
                    group_id,
                    label: &unobserved_label,
                    spec,
                    measurement_settings: settings,
                },
                |fixture| {
                    black_box(approves(
                        &fixture.dag,
                        &fixture.unobserved_approver,
                        &fixture.unobserved_target,
                    ));
                },
                |dag, fixture| {
                    black_box(approves(
                        dag,
                        &fixture.unobserved_approver,
                        &fixture.unobserved_target,
                    ));
                },
            );
            let approving_label = format!("approving_blocks/w{waves}");
            bench_fixture_warm_cold(
                &mut group,
                &fixture,
                RatificationWorkloadSettings {
                    group_id,
                    label: &approving_label,
                    spec,
                    measurement_settings: settings,
                },
                |fixture| {
                    black_box(approving_blocks(&fixture.dag, &fixture.leader.identity));
                },
                |dag, fixture| {
                    black_box(approving_blocks(dag, &fixture.leader.identity));
                },
            );

            let equiv_fixture = OnceCell::new();
            let equiv_label = format!("approves_equivocated/w{waves}");
            bench_equiv_warm_cold(
                &mut group,
                &equiv_fixture,
                RatificationWorkloadSettings {
                    group_id,
                    label: &equiv_label,
                    spec,
                    measurement_settings: settings,
                },
                |fixture| {
                    black_box(approves(
                        &fixture.dag,
                        &fixture.approver,
                        &fixture.target.identity,
                    ));
                },
                |dag, fixture| {
                    black_box(approves(dag, &fixture.approver, &fixture.target.identity));
                },
            );
        }
    }
    for &validators in &validator_sets {
        for &waves in &wave_sets {
            for distribution in distributions_for(&[]) {
                let settings = configure_group(&mut group, group_id, validators, waves);
                let include_cold = include_cold(validators, waves);
                let spec = FixtureSpec {
                    validators,
                    waves,
                    distribution,
                    include_cold,
                };
                let fixture = OnceCell::new();
                let label = format!(
                    "weighted_approving_creators/w{waves}_{}",
                    distribution_name(distribution)
                );
                bench_fixture_warm_cold(
                    &mut group,
                    &fixture,
                    RatificationWorkloadSettings {
                        group_id,
                        label: &label,
                        spec,
                        measurement_settings: settings,
                    },
                    |fixture| {
                        black_box(weighted_approving_creators(
                            &fixture.dag,
                            &fixture.witness,
                            &fixture.leader.identity,
                            &fixture.bonds,
                        ));
                    },
                    |dag, fixture| {
                        black_box(weighted_approving_creators(
                            dag,
                            &fixture.witness,
                            &fixture.leader.identity,
                            &fixture.bonds,
                        ));
                    },
                );
            }
        }
    }
    group.finish();
}

fn bench_ratification(c: &mut Criterion) {
    let validator_sets = support::sizes(&[4, 10], &[4, 10, 50]);
    let wave_sets = support::sizes(&[1, 3], &[1, 3, 10]);

    let group_id = "ratification/ratification";
    let mut group = c.benchmark_group(group_id);
    for &validators in &validator_sets {
        let fault_bound = max_byzantine_faults(validators);
        for &waves in &wave_sets {
            let settings = configure_group(&mut group, group_id, validators, waves);
            let include_cold = include_cold(validators, waves);
            let spec = FixtureSpec {
                validators,
                waves,
                distribution: Distribution::Uniform,
                include_cold,
            };
            let fixture = OnceCell::new();
            for (case, round) in [("round2", true), ("round1", false)] {
                let label = format!("ratifies_{case}/w{waves}");
                bench_fixture_warm_cold(
                    &mut group,
                    &fixture,
                    RatificationWorkloadSettings {
                        group_id,
                        label: &label,
                        spec,
                        measurement_settings: settings,
                    },
                    |fixture| {
                        let ratifier = if round {
                            &fixture.round2
                        } else {
                            &fixture.round1
                        };
                        black_box(ratifies(
                            &fixture.dag,
                            ratifier,
                            &fixture.leader,
                            validators,
                            fault_bound,
                        ));
                    },
                    |dag, fixture| {
                        let ratifier = if round {
                            &fixture.round2
                        } else {
                            &fixture.round1
                        };
                        black_box(ratifies(
                            dag,
                            ratifier,
                            &fixture.leader,
                            validators,
                            fault_bound,
                        ));
                    },
                );
            }
        }
    }
    for &validators in &validator_sets {
        for &waves in &wave_sets {
            for distribution in distributions_for(&[]) {
                let settings = configure_group(&mut group, group_id, validators, waves);
                let include_cold = include_cold(validators, waves);
                let spec = FixtureSpec {
                    validators,
                    waves,
                    distribution,
                    include_cold,
                };
                let fixture = OnceCell::new();
                for (case, round) in [("round2", true), ("round1", false)] {
                    let label = format!(
                        "weighted_ratifies_{case}/w{waves}_{}",
                        distribution_name(distribution)
                    );
                    bench_fixture_warm_cold(
                        &mut group,
                        &fixture,
                        RatificationWorkloadSettings {
                            group_id,
                            label: &label,
                            spec,
                            measurement_settings: settings,
                        },
                        |fixture| {
                            let ratifier = if round {
                                &fixture.round2
                            } else {
                                &fixture.round1
                            };
                            black_box(weighted_ratifies(
                                &fixture.dag,
                                ratifier,
                                &fixture.leader,
                                &fixture.bonds,
                            ));
                        },
                        |dag, fixture| {
                            let ratifier = if round {
                                &fixture.round2
                            } else {
                                &fixture.round1
                            };
                            black_box(weighted_ratifies(
                                dag,
                                ratifier,
                                &fixture.leader,
                                &fixture.bonds,
                            ));
                        },
                    );
                    let cert_label = format!(
                        "weighted_ratifies_certificate_{case}/w{waves}_{}",
                        distribution_name(distribution)
                    );
                    bench_fixture_warm_cold(
                        &mut group,
                        &fixture,
                        RatificationWorkloadSettings {
                            group_id,
                            label: &cert_label,
                            spec,
                            measurement_settings: settings,
                        },
                        |fixture| {
                            let ratifier = if round {
                                &fixture.round2
                            } else {
                                &fixture.round1
                            };
                            black_box(weighted_ratifies_certificate(
                                &fixture.dag,
                                ratifier,
                                &fixture.leader,
                                &fixture.bonds,
                            ));
                        },
                        |dag, fixture| {
                            let ratifier = if round {
                                &fixture.round2
                            } else {
                                &fixture.round1
                            };
                            black_box(weighted_ratifies_certificate(
                                dag,
                                ratifier,
                                &fixture.leader,
                                &fixture.bonds,
                            ));
                        },
                    );
                }
            }
        }
    }
    group.finish();
}

fn bench_super_ratification(c: &mut Criterion) {
    let validator_sets = support::sizes(&[4, 10], &[4, 10, 50]);
    let wave_sets = support::sizes(&[1, 3], &[1, 3, 10]);

    let group_id = "ratification/super_ratification";
    let mut group = c.benchmark_group(group_id);
    for &validators in &validator_sets {
        let fault_bound = max_byzantine_faults(validators);
        for &waves in &wave_sets {
            let settings = configure_group(&mut group, group_id, validators, waves);
            let include_cold = include_cold(validators, waves);
            let spec = FixtureSpec {
                validators,
                waves,
                distribution: Distribution::Uniform,
                include_cold,
            };
            let fixture = OnceCell::new();
            let label = format!("super_ratifies/w{waves}");
            bench_fixture_warm_cold(
                &mut group,
                &fixture,
                RatificationWorkloadSettings {
                    group_id,
                    label: &label,
                    spec,
                    measurement_settings: settings,
                },
                |fixture| {
                    black_box(super_ratifies(
                        &fixture.dag,
                        &fixture.witness,
                        &fixture.leader,
                        validators,
                        fault_bound,
                    ));
                },
                |dag, fixture| {
                    black_box(super_ratifies(
                        dag,
                        &fixture.witness,
                        &fixture.leader,
                        validators,
                        fault_bound,
                    ));
                },
            );
        }
    }
    for &validators in &validator_sets {
        for &waves in &wave_sets {
            for distribution in distributions_for(&[]) {
                let settings = configure_group(&mut group, group_id, validators, waves);
                let include_cold = include_cold(validators, waves);
                let spec = FixtureSpec {
                    validators,
                    waves,
                    distribution,
                    include_cold,
                };
                let fixture = OnceCell::new();
                let label = format!(
                    "weighted_super_ratifies/w{waves}_{}",
                    distribution_name(distribution)
                );
                bench_fixture_warm_cold(
                    &mut group,
                    &fixture,
                    RatificationWorkloadSettings {
                        group_id,
                        label: &label,
                        spec,
                        measurement_settings: settings,
                    },
                    |fixture| {
                        black_box(weighted_super_ratifies(
                            &fixture.dag,
                            &fixture.witness,
                            &fixture.leader,
                            &fixture.bonds,
                        ));
                    },
                    |dag, fixture| {
                        black_box(weighted_super_ratifies(
                            dag,
                            &fixture.witness,
                            &fixture.leader,
                            &fixture.bonds,
                        ));
                    },
                );
                let cert_label = format!(
                    "weighted_super_ratifies_certificate/w{waves}_{}",
                    distribution_name(distribution)
                );
                bench_fixture_warm_cold(
                    &mut group,
                    &fixture,
                    RatificationWorkloadSettings {
                        group_id,
                        label: &cert_label,
                        spec,
                        measurement_settings: settings,
                    },
                    |fixture| {
                        black_box(weighted_super_ratifies_certificate(
                            &fixture.dag,
                            &fixture.witness,
                            &fixture.leader,
                            &fixture.bonds,
                        ));
                    },
                    |dag, fixture| {
                        black_box(weighted_super_ratifies_certificate(
                            dag,
                            &fixture.witness,
                            &fixture.leader,
                            &fixture.bonds,
                        ));
                    },
                );
            }
        }
    }
    group.finish();
}

fn bench_supermajority(c: &mut Criterion) {
    let group_id = "ratification/supermajority";
    let mut group = c.benchmark_group(group_id);
    for validators in support::sizes(&[4, 10], &[4, 10, 50]) {
        let settings = configure_timing(
            &mut group,
            group_id,
            validators > 10,
            serde_json::json!({"validators": validators}),
        );
        for distribution in distributions_for(&[Distribution::Boundary]) {
            let bonds = support::weights(distribution, validators);
            let total: u128 = bonds.values().map(|weight| u128::from(*weight)).sum();
            for (count_name, count) in [
                ("one", 1),
                ("one_third", validators.div_ceil(3)),
                ("two_thirds", validators - validators / 3),
                ("all", validators),
            ] {
                let creators: HashSet<NodeId> = (0..count).map(support::node).collect();
                let support: u128 = creators
                    .iter()
                    .map(|creator| u128::from(bonds.get(creator).copied().unwrap_or(0)))
                    .sum();
                assert_eq!(
                    is_weighted_supermajority(&creators, &bonds),
                    support * 3 > total * 2
                );
                let label = format!("{}/{}", distribution_name(distribution), count_name);
                record_workload(
                    group_id,
                    &label,
                    &format!("v{validators}"),
                    serde_json::json!({
                        "validators": validators,
                        "distribution": distribution_name(distribution),
                        "bond_weights": weight_values(distribution, validators),
                        "selected_creators": count,
                        "selected_creator_label": count_name,
                        "wavelength": 3,
                    }),
                    "Iter",
                    settings,
                );
                group.bench_function(BenchmarkId::new(label, format!("v{validators}")), |b| {
                    b.iter(|| {
                        black_box(is_weighted_supermajority(
                            black_box(&creators),
                            black_box(&bonds),
                        ))
                    });
                });
            }
        }
    }
    group.finish();
}

struct ScenarioFixture {
    dag: Blocklace,
    bonds: HashMap<NodeId, u64>,
    leader: Block,
    witness: HashSet<Block>,
}

fn make_scenario(case: &str, validators: usize) -> ScenarioFixture {
    let n = validators;
    let f = max_byzantine_faults(validators);
    let leader_selection = support::rotating_leader(validators);
    match case {
        "full_participation" => {
            let layers = support::rounds(validators, 3);
            let dag = support::insert_all(&support::flatten(&layers));
            let bonds = support::weights(Distribution::Uniform, validators);
            let leader = layers[0][0].clone();
            let witness = support::witness_blocks(&dag, 0, 2);
            assert!(approves(&dag, &layers[2][0].identity, &leader.identity));
            assert_eq!(
                leader_block_for_wave(&dag, 0, 3, leader_selection),
                Some(leader.identity.clone())
            );
            assert!(ratifies(&dag, &layers[2][1], &leader, n, f));
            assert!(!ratifies(&dag, &layers[1][1], &leader, n, f));
            assert!(weighted_ratifies(&dag, &layers[2][1], &leader, &bonds));
            assert!(!weighted_ratifies(&dag, &layers[1][1], &leader, &bonds));
            verify_certificate(
                weighted_ratifies_certificate(&dag, &layers[2][1], &leader, &bonds),
                true,
                &bonds,
            );
            verify_certificate(
                weighted_ratifies_certificate(&dag, &layers[1][1], &leader, &bonds),
                false,
                &bonds,
            );
            assert!(super_ratifies(&dag, &witness, &leader, n, f));
            assert!(weighted_super_ratifies(&dag, &witness, &leader, &bonds));
            verify_certificate(
                weighted_super_ratifies_certificate(&dag, &witness, &leader, &bonds),
                true,
                &bonds,
            );
            assert_eq!(
                weighted_super_ratifies(&dag, &witness, &leader, &bonds),
                is_weighted_final_leader(&dag, &leader.identity, 3, &bonds, leader_selection)
            );
            assert_eq!(
                super_ratifies(&dag, &witness, &leader, n, f),
                is_final_leader(&dag, &leader.identity, 3, n, f, leader_selection)
            );
            ScenarioFixture {
                dag,
                bonds,
                leader,
                witness,
            }
        }
        "insufficient_support" => {
            let (layers, leader_blocks) =
                support::rounds_insufficient_support(validators, 2 * validators / 3, 3);
            assert_eq!(leader_blocks.len(), 1);
            let dag = support::insert_all(&support::flatten(&layers));
            let bonds = support::weights(Distribution::Uniform, validators);
            let leader = dag.get(&leader_blocks[0]).expect("leader block");
            let witness = support::witness_blocks(&dag, 0, 2);
            assert_eq!(
                leader_block_for_wave(&dag, 0, 3, leader_selection),
                Some(leader_blocks[0].clone())
            );
            assert!(!super_ratifies(&dag, &witness, &leader, n, f));
            assert!(!weighted_super_ratifies(&dag, &witness, &leader, &bonds));
            assert!(!ratifies(&dag, &layers[2][1], &leader, n, f));
            assert!(!weighted_ratifies(&dag, &layers[2][1], &leader, &bonds));
            verify_certificate(
                weighted_ratifies_certificate(&dag, &layers[2][1], &leader, &bonds),
                false,
                &bonds,
            );
            verify_certificate(
                weighted_super_ratifies_certificate(&dag, &witness, &leader, &bonds),
                false,
                &bonds,
            );
            assert!(!is_weighted_final_leader(
                &dag,
                &leader_blocks[0],
                3,
                &bonds,
                leader_selection
            ));
            assert!(!is_final_leader(
                &dag,
                &leader_blocks[0],
                3,
                n,
                f,
                leader_selection
            ));
            ScenarioFixture {
                dag,
                bonds,
                leader,
                witness,
            }
        }
        "equivocating_leader" => {
            let (layers, leader_blocks) = support::rounds_equivocating_leader(validators, 3);
            let dag = support::insert_all(&support::flatten(&layers));
            let bonds = support::weights(Distribution::Uniform, validators);
            let witness = support::witness_blocks(&dag, 0, 2);
            let approver = layers[2][0].identity.clone();
            assert_eq!(leader_block_for_wave(&dag, 0, 3, leader_selection), None);
            for leader in &leader_blocks {
                assert!(!approves(&dag, &approver, leader));
                let target = dag.get(leader).expect("leader fork");
                assert!(!ratifies(&dag, &layers[2][1], &target, n, f));
                assert!(!weighted_ratifies(&dag, &layers[2][1], &target, &bonds));
                verify_certificate(
                    weighted_ratifies_certificate(&dag, &layers[2][1], &target, &bonds),
                    false,
                    &bonds,
                );
                assert!(!super_ratifies(&dag, &witness, &target, n, f));
                assert!(!weighted_super_ratifies(&dag, &witness, &target, &bonds));
                verify_certificate(
                    weighted_super_ratifies_certificate(&dag, &witness, &target, &bonds),
                    false,
                    &bonds,
                );
                assert!(!is_weighted_final_leader(
                    &dag,
                    leader,
                    3,
                    &bonds,
                    leader_selection
                ));
                assert!(!is_final_leader(&dag, leader, 3, n, f, leader_selection));
            }
            let leader = dag
                .get(&leader_blocks[0])
                .expect("first equivocating leader block");
            ScenarioFixture {
                dag,
                bonds,
                leader,
                witness,
            }
        }
        "boundary_without_last" => {
            let (layers, leader_blocks) =
                support::rounds_insufficient_support(validators, validators - 1, 3);
            assert_eq!(leader_blocks.len(), 1);
            let dag = support::insert_all(&support::flatten(&layers));
            let bonds = support::weights(Distribution::Boundary, validators);
            let leader = dag.get(&leader_blocks[0]).expect("leader block");
            let witness = support::witness_blocks(&dag, 0, 2);
            assert_eq!(
                leader_block_for_wave(&dag, 0, 3, leader_selection),
                Some(leader_blocks[0].clone())
            );
            assert!(super_ratifies(&dag, &witness, &leader, n, f));
            assert!(is_final_leader(
                &dag,
                &leader_blocks[0],
                3,
                n,
                f,
                leader_selection
            ));
            assert!(!weighted_super_ratifies(&dag, &witness, &leader, &bonds));
            assert!(!weighted_ratifies(&dag, &layers[2][1], &leader, &bonds));
            verify_certificate(
                weighted_ratifies_certificate(&dag, &layers[2][1], &leader, &bonds),
                false,
                &bonds,
            );
            verify_certificate(
                weighted_super_ratifies_certificate(&dag, &witness, &leader, &bonds),
                false,
                &bonds,
            );
            assert!(!is_weighted_final_leader(
                &dag,
                &leader_blocks[0],
                3,
                &bonds,
                leader_selection
            ));
            assert_eq!(
                weighted_super_ratifies(&dag, &witness, &leader, &bonds),
                is_weighted_final_leader(&dag, &leader_blocks[0], 3, &bonds, leader_selection)
            );
            assert_eq!(
                super_ratifies(&dag, &witness, &leader, n, f),
                is_final_leader(&dag, &leader_blocks[0], 3, n, f, leader_selection)
            );
            ScenarioFixture {
                dag,
                bonds,
                leader,
                witness,
            }
        }
        "boundary_with_last" => {
            let layers = support::rounds(validators, 3);
            let dag = support::insert_all(&support::flatten(&layers));
            let bonds = support::weights(Distribution::Boundary, validators);
            let leader = layers[0][0].clone();
            let witness = support::witness_blocks(&dag, 0, 2);
            assert_eq!(
                leader_block_for_wave(&dag, 0, 3, leader_selection),
                Some(leader.identity.clone())
            );
            assert!(super_ratifies(&dag, &witness, &leader, n, f));
            assert!(is_final_leader(
                &dag,
                &leader.identity,
                3,
                n,
                f,
                leader_selection
            ));
            assert!(weighted_super_ratifies(&dag, &witness, &leader, &bonds));
            assert!(weighted_ratifies(&dag, &layers[2][1], &leader, &bonds));
            verify_certificate(
                weighted_ratifies_certificate(&dag, &layers[2][1], &leader, &bonds),
                true,
                &bonds,
            );
            verify_certificate(
                weighted_super_ratifies_certificate(&dag, &witness, &leader, &bonds),
                true,
                &bonds,
            );
            assert!(is_weighted_final_leader(
                &dag,
                &leader.identity,
                3,
                &bonds,
                leader_selection
            ));
            assert_eq!(
                weighted_super_ratifies(&dag, &witness, &leader, &bonds),
                is_weighted_final_leader(&dag, &leader.identity, 3, &bonds, leader_selection)
            );
            assert_eq!(
                super_ratifies(&dag, &witness, &leader, n, f),
                is_final_leader(&dag, &leader.identity, 3, n, f, leader_selection)
            );
            ScenarioFixture {
                dag,
                bonds,
                leader,
                witness,
            }
        }
        _ => panic!("unknown ratification scenario: {case}"),
    }
}

fn bench_scenarios(c: &mut Criterion) {
    let group_id = "ratification/scenarios";
    let mut group = c.benchmark_group(group_id);
    for validators in support::sizes(&[4, 10], &[4, 10, 50]) {
        let settings = configure_timing(
            &mut group,
            group_id,
            validators > 10,
            serde_json::json!({"validators": validators}),
        );
        for case in [
            "full_participation",
            "insufficient_support",
            "equivocating_leader",
            "boundary_without_last",
            "boundary_with_last",
        ] {
            let fixture = OnceCell::new();
            let distribution = if case.starts_with("boundary_") {
                Distribution::Boundary
            } else {
                Distribution::Uniform
            };
            record_workload(
                group_id,
                case,
                &format!("v{validators}"),
                serde_json::json!({
                    "fixture": "ratification_scenario",
                    "scenario": case,
                    "validators": validators,
                    "rounds": 3,
                    "distribution": distribution_name(distribution),
                    "bond_weights": weight_values(distribution, validators),
                    "wavelength": 3,
                }),
                "Iter",
                settings,
            );
            group.bench_function(BenchmarkId::new(case, format!("v{validators}")), |b| {
                let fixture = fixture.get_or_init(|| make_scenario(case, validators));
                b.iter(|| {
                    black_box(weighted_super_ratifies(
                        &fixture.dag,
                        &fixture.witness,
                        &fixture.leader,
                        &fixture.bonds,
                    ))
                });
            });
        }
    }
    group.finish();
}

fn bench_ratification_workloads(c: &mut Criterion) {
    bench_approval(c);
    bench_ratification(c);
    bench_super_ratification(c);
    bench_supermajority(c);
    bench_scenarios(c);
}

criterion_group!(benches, bench_ratification_workloads);
criterion_main!(benches);
