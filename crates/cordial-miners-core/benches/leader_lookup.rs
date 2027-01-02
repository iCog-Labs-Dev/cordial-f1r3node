//! Final-leader lookup workloads over parameterized DAGs, validator sets,
//! weights and ancestor-index cache states.
//!
//! Fixture construction, bond maps and preflight assertions are setup; cold
//! cases rebuild the DAG in setup. Timed regions call one public lookup.
use cordial_miners_core::Block;
use cordial_miners_core::bench_support::{self as support, Distribution};
use cordial_miners_core::blocklace::Blocklace;
use cordial_miners_core::consensus::{
    ThresholdCertificate, WeightSnapshot, is_weighted_final_leader, latest_final_leader,
    latest_weighted_final_leader, leader_block_for_wave, weighted_final_leader_certificate,
    weighted_final_leader_for_wave,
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

fn bench_leader_lookup(c: &mut Criterion) {
    for skewed in [false, true] {
        let group_id = if skewed {
            "leader_lookup/skewed_bonds"
        } else {
            "leader_lookup/uniform_bonds"
        };
        let wave_sets = support::sizes(&[1, 3], &[1, 3, 10]);
        let validator_sets = support::sizes(&[4, 10], &[4, 10, 50]);
        let mut group = c.benchmark_group(group_id);
        cordial_miners_core::configure_benchmark_group!(
            &mut group,
            group_id,
            serde_json::json!({
                "wave_sets": wave_sets,
                "validator_sets": validator_sets,
                "skewed_bonds": skewed,
            }),
            Some(20),
            None,
            Some(Duration::from_secs(2)),
        );
        for &waves in &wave_sets {
            for &validators in &validator_sets {
                let layers = support::rounds(validators, waves * 3 + 1);
                let dag = support::insert_all(&support::flatten(&layers));
                let mut bonds = support::bonds(validators);
                if skewed {
                    bonds.insert(support::node(0), 1_000);
                }
                let leader = |wave: u64| Some(support::node(wave as usize % validators));
                let expected = layers[(waves - 1) * 3][(waves - 1) % validators]
                    .identity
                    .clone();
                assert_eq!(
                    latest_weighted_final_leader(&dag, 3, &bonds, leader),
                    Some(expected)
                );
                let function_id = format!("w{waves}_v{validators}");
                record_workload(
                    group_id,
                    &function_id,
                    "lookup",
                    serde_json::json!({
                        "validators": validators,
                        "waves": waves,
                        "block_count": validators * (waves * 3 + 1),
                        "bond_distribution": if skewed { "skewed" } else { "uniform" },
                        "bond_weights": (0..validators).map(|index| {
                            if skewed && index == 0 { 1_000 } else { 100 }
                        }).collect::<Vec<_>>(),
                        "wavelength": 3,
                        "leader_selection": "round_mod_validators",
                    }),
                    "Iter",
                    MeasurementSettings {
                        sample_size: 20,
                        warm_up_time: None,
                        measurement_time: Duration::from_secs(2),
                    },
                );
                group.bench_function(BenchmarkId::new(function_id, "lookup"), |b| {
                    b.iter(|| latest_weighted_final_leader(&dag, 3, &bonds, leader));
                });
            }
        }
        group.finish();
    }
}

struct LookupFixture {
    blocks: Vec<Block>,
    dag: Blocklace,
    bonds: HashMap<NodeId, u64>,
    leader: Option<BlockIdentity>,
}

fn distribution_name(distribution: Distribution) -> &'static str {
    match distribution {
        Distribution::Uniform => "uniform",
        Distribution::Skewed => "skewed",
        Distribution::LongTail => "long_tail",
        Distribution::Boundary => "boundary",
    }
}

fn weight_values(distribution: Distribution, validators: usize) -> Vec<u64> {
    let weights = support::weights(distribution, validators);
    (0..validators)
        .map(|index| weights[&support::node(index)])
        .collect()
}

fn configure_group(
    group: &mut BenchmarkGroup<'_, WallTime>,
    group_id: &str,
    validators: usize,
    waves: usize,
) -> MeasurementSettings {
    let routine = !support::large();
    let heavy = validators > 10 || waves >= 3;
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
        serde_json::json!({
            "validators": validators,
            "waves": waves,
            "routine": routine,
            "heavy": heavy,
        }),
        Some(settings.sample_size),
        settings.warm_up_time,
        Some(settings.measurement_time),
    );
    settings
}

fn include_cold(validators: usize, waves: usize) -> bool {
    validators <= 10 && (!support::large() || waves <= 3)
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

struct LookupWorkloadSettings<'a> {
    group_id: &'a str,
    label: &'a str,
    parameter: &'a str,
    fixture_parameters: serde_json::Value,
    measurement_settings: MeasurementSettings,
    include_cold: bool,
}

fn bench_lookup_warm_cold<B, F, R>(
    group: &mut BenchmarkGroup<'_, WallTime>,
    fixture: &OnceCell<LookupFixture>,
    workload: LookupWorkloadSettings<'_>,
    build: B,
    timed: F,
) where
    B: Fn() -> LookupFixture,
    F: Fn(&Blocklace, &LookupFixture) -> R,
{
    let LookupWorkloadSettings {
        group_id,
        label,
        parameter,
        fixture_parameters,
        measurement_settings,
        include_cold,
    } = workload;
    let warm_value = format!("{parameter}_warm");
    record_workload(
        group_id,
        label,
        &warm_value,
        fixture_parameters.clone(),
        "Iter",
        measurement_settings,
    );
    group.bench_function(BenchmarkId::new(label, format!("{parameter}_warm")), |b| {
        let fixture = fixture.get_or_init(&build);
        b.iter(|| timed(&fixture.dag, fixture));
    });
    if include_cold {
        let cold_value = format!("{parameter}_cold");
        let batch_size = BatchSize::PerIteration;
        record_workload(
            group_id,
            label,
            &cold_value,
            fixture_parameters,
            &format!("{batch_size:?}"),
            measurement_settings,
        );
        group.bench_function(BenchmarkId::new(label, format!("{parameter}_cold")), |b| {
            let fixture = fixture.get_or_init(&build);
            b.iter_batched_ref(
                || support::insert_all(&fixture.blocks),
                |dag| timed(dag, fixture),
                batch_size,
            );
        });
    }
}

fn full_fixture(validators: usize, waves: usize, distribution: Distribution) -> LookupFixture {
    let layers = support::rounds(validators, waves * 3 + 1);
    let blocks = support::flatten(&layers);
    let dag = support::insert_all(&blocks);
    let bonds = support::weights(distribution, validators);
    let leader_selection = support::rotating_leader(validators);
    let expected = layers[(waves - 1) * 3][(waves - 1) % validators]
        .identity
        .clone();

    let weighted = latest_weighted_final_leader(&dag, 3, &bonds, leader_selection);
    assert_eq!(weighted, Some(expected.clone()));
    if distribution == Distribution::Uniform {
        let unweighted = latest_final_leader(
            &dag,
            3,
            validators,
            max_byzantine_faults(validators),
            leader_selection,
        );
        assert_eq!(unweighted, Some(expected.clone()));
        assert_eq!(weighted, unweighted);
    }

    LookupFixture {
        blocks,
        dag,
        bonds,
        leader: Some(expected),
    }
}

fn wave_fixture(validators: usize, waves: usize, wave: usize) -> LookupFixture {
    let layers = support::rounds(validators, waves * 3 + 1);
    let expected = layers[wave * 3][wave % validators].identity.clone();
    let blocks = support::flatten(&layers);
    let dag = support::insert_all(&blocks);
    let bonds = support::bonds(validators);
    let leader_selection = support::rotating_leader(validators);
    let wave = wave as u64;

    assert_eq!(
        leader_block_for_wave(&dag, wave, 3, leader_selection),
        Some(expected.clone())
    );
    assert_eq!(
        weighted_final_leader_for_wave(&dag, wave, 3, &bonds, leader_selection),
        Some(expected.clone())
    );
    assert!(is_weighted_final_leader(
        &dag,
        &expected,
        3,
        &bonds,
        leader_selection
    ));
    let certificate =
        weighted_final_leader_certificate(&dag, &expected, 3, &bonds, leader_selection);
    verify_certificate(certificate.clone(), true, &bonds);
    assert_eq!(
        certificate.expect("final leader certificate").leader,
        expected
    );

    LookupFixture {
        blocks,
        dag,
        bonds,
        leader: Some(expected),
    }
}

fn support_tail_layers(validators: usize, supporters: usize, tail_waves: usize) -> Vec<Vec<Block>> {
    let mut layers = support::rounds(validators, 3);
    let mut previous = layers.last().expect("wave 0 layers").clone();
    for round in 3..(tail_waves + 1) * 3 {
        let predecessors: HashSet<BlockIdentity> = previous
            .iter()
            .map(|block| block.identity.clone())
            .collect();
        let layer: Vec<Block> = (0..supporters)
            .map(|index| {
                support::block(
                    support::node(index),
                    (round * validators + index) as u64,
                    predecessors.clone(),
                    256,
                )
            })
            .collect();
        previous = layer.clone();
        layers.push(layer);
    }
    layers
}

fn lagging_fixture(validators: usize, tail_waves: usize) -> LookupFixture {
    let supporters = 2 * validators / 3;
    let layers = support_tail_layers(validators, supporters, tail_waves);
    let blocks = support::flatten(&layers);
    let dag = support::insert_all(&blocks);
    let bonds = support::bonds(validators);
    let leader_selection = |_wave: u64| Some(support::node(0));
    let expected = layers[0][0].identity.clone();

    let weighted = latest_weighted_final_leader(&dag, 3, &bonds, leader_selection);
    let unweighted = latest_final_leader(
        &dag,
        3,
        validators,
        max_byzantine_faults(validators),
        leader_selection,
    );
    assert_eq!(weighted, Some(expected.clone()));
    assert_eq!(unweighted, Some(expected.clone()));
    assert_eq!(weighted, unweighted);

    LookupFixture {
        blocks,
        dag,
        bonds,
        leader: Some(expected),
    }
}

fn newest_fixture(validators: usize, tail_waves: usize) -> LookupFixture {
    let layers = support::rounds(validators, (tail_waves + 1) * 3);
    let blocks = support::flatten(&layers);
    let dag = support::insert_all(&blocks);
    let bonds = support::bonds(validators);
    let leader_selection = |_wave: u64| Some(support::node(0));
    let expected = layers[tail_waves * 3][0].identity.clone();

    let weighted = latest_weighted_final_leader(&dag, 3, &bonds, leader_selection);
    let unweighted = latest_final_leader(
        &dag,
        3,
        validators,
        max_byzantine_faults(validators),
        leader_selection,
    );
    assert_eq!(weighted, Some(expected.clone()));
    assert_eq!(unweighted, Some(expected.clone()));
    assert_eq!(weighted, unweighted);

    LookupFixture {
        blocks,
        dag,
        bonds,
        leader: Some(expected),
    }
}

fn scenario_fixture(case: &str, validators: usize) -> LookupFixture {
    let leader_selection = support::rotating_leader(validators);
    let (layers, expected_leader) = match case {
        "missing_leader" => {
            let (layers, leaders) = support::rounds_missing_leader(validators, 3);
            assert!(leaders.is_empty());
            (layers, None)
        }
        "equivocating_leader" => {
            let (layers, leaders) = support::rounds_equivocating_leader(validators, 3);
            assert_eq!(leaders.len(), 2);
            (layers, None)
        }
        "insufficient_support" => {
            let (layers, leaders) =
                support::rounds_insufficient_support(validators, 2 * validators / 3, 3);
            assert_eq!(leaders.len(), 1);
            (layers, Some(leaders[0].clone()))
        }
        _ => panic!("unknown leader lookup scenario: {case}"),
    };

    let blocks = support::flatten(&layers);
    let dag = support::insert_all(&blocks);
    let bonds = support::bonds(validators);
    assert_eq!(
        leader_block_for_wave(&dag, 0, 3, leader_selection),
        expected_leader
    );
    assert_eq!(
        latest_weighted_final_leader(&dag, 3, &bonds, leader_selection),
        None
    );
    assert_eq!(
        latest_final_leader(
            &dag,
            3,
            validators,
            max_byzantine_faults(validators),
            leader_selection,
        ),
        None
    );

    LookupFixture {
        blocks,
        dag,
        bonds,
        leader: expected_leader,
    }
}

fn bench_lookup_distributions(c: &mut Criterion) {
    let group_id = "leader_lookup/distributions";
    let mut group = c.benchmark_group(group_id);
    let validator_sets = support::sizes(&[4, 10], &[4, 10, 50]);
    let wave_sets = support::sizes(&[1, 3], &[1, 3, 10]);
    let distributions: &[Distribution] = if support::smoke() || support::large() {
        &[Distribution::LongTail, Distribution::Boundary]
    } else {
        &[]
    };
    for &validators in &validator_sets {
        let leader_selection = support::rotating_leader(validators);
        for &waves in &wave_sets {
            let settings = configure_group(&mut group, group_id, validators, waves);
            let include_cold = include_cold(validators, waves);
            for &distribution in distributions {
                let fixture = OnceCell::new();
                let label = format!(
                    "latest_weighted_final_leader_{}",
                    distribution_name(distribution)
                );
                let parameter = format!("w{waves}_v{validators}");
                let fixture_parameters = serde_json::json!({
                    "fixture": "full_dag",
                    "validators": validators,
                    "waves": waves,
                    "block_count": validators * (waves * 3 + 1),
                    "distribution": distribution_name(distribution),
                    "bond_weights": weight_values(distribution, validators),
                    "wavelength": 3,
                    "leader_selection": "rotating",
                });
                bench_lookup_warm_cold(
                    &mut group,
                    &fixture,
                    LookupWorkloadSettings {
                        group_id,
                        label: &label,
                        parameter: &parameter,
                        fixture_parameters,
                        measurement_settings: settings,
                        include_cold,
                    },
                    move || full_fixture(validators, waves, distribution),
                    move |dag, fixture| {
                        black_box(latest_weighted_final_leader(
                            dag,
                            3,
                            &fixture.bonds,
                            leader_selection,
                        ))
                    },
                );
            }
        }
    }
    group.finish();
}

fn bench_lookup_unweighted(c: &mut Criterion) {
    let group_id = "leader_lookup/unweighted";
    let mut group = c.benchmark_group(group_id);
    let validator_sets = support::sizes(&[4, 10], &[4, 10, 50]);
    let wave_sets = support::sizes(&[1, 3], &[1, 3, 10]);
    for &validators in &validator_sets {
        let fault_bound = max_byzantine_faults(validators);
        let leader_selection = support::rotating_leader(validators);
        for &waves in &wave_sets {
            let settings = configure_group(&mut group, group_id, validators, waves);
            let include_cold = include_cold(validators, waves);
            let fixture = OnceCell::new();
            let parameter = format!("w{waves}_v{validators}");
            let fixture_parameters = serde_json::json!({
                "fixture": "full_dag",
                "validators": validators,
                "waves": waves,
                "block_count": validators * (waves * 3 + 1),
                "distribution": "uniform",
                "bond_weights": weight_values(Distribution::Uniform, validators),
                "fault_bound": fault_bound,
                "wavelength": 3,
                "leader_selection": "rotating",
            });
            bench_lookup_warm_cold(
                &mut group,
                &fixture,
                LookupWorkloadSettings {
                    group_id,
                    label: "latest_final_leader",
                    parameter: &parameter,
                    fixture_parameters,
                    measurement_settings: settings,
                    include_cold,
                },
                move || full_fixture(validators, waves, Distribution::Uniform),
                move |dag, _fixture| {
                    black_box(latest_final_leader(
                        dag,
                        3,
                        validators,
                        fault_bound,
                        leader_selection,
                    ))
                },
            );
        }
    }
    group.finish();
}

fn bench_lookup_by_wave(c: &mut Criterion) {
    let group_id = "leader_lookup/by_wave";
    let mut group = c.benchmark_group(group_id);
    let validator_sets = support::sizes(&[4, 10], &[4, 10, 50]);
    let wave_sets = support::sizes(&[1, 3], &[1, 3, 10]);
    for &validators in &validator_sets {
        let leader_selection = support::rotating_leader(validators);
        for &waves in &wave_sets {
            let settings = configure_group(&mut group, group_id, validators, waves);
            let include_cold = include_cold(validators, waves);
            let wave_cases: Vec<(&str, usize)> = if waves == 1 {
                vec![("first", 0)]
            } else {
                vec![("first", 0), ("last", waves - 1)]
            };
            for (wave_name, wave) in wave_cases {
                let fixture = OnceCell::new();
                let parameter = format!("w{waves}_{wave_name}_v{validators}");
                let wave_u64 = wave as u64;
                let fixture_parameters = serde_json::json!({
                    "fixture": "wave_lookup",
                    "validators": validators,
                    "waves": waves,
                    "target_wave": wave,
                    "block_count": validators * (waves * 3 + 1),
                    "distribution": "uniform",
                    "bond_weights": weight_values(Distribution::Uniform, validators),
                    "wavelength": 3,
                    "leader_selection": "rotating",
                });
                bench_lookup_warm_cold(
                    &mut group,
                    &fixture,
                    LookupWorkloadSettings {
                        group_id,
                        label: "leader_block_for_wave",
                        parameter: &parameter,
                        fixture_parameters: fixture_parameters.clone(),
                        measurement_settings: settings,
                        include_cold: false,
                    },
                    move || wave_fixture(validators, waves, wave),
                    move |dag, _fixture| {
                        black_box(leader_block_for_wave(dag, wave_u64, 3, leader_selection))
                    },
                );
                bench_lookup_warm_cold(
                    &mut group,
                    &fixture,
                    LookupWorkloadSettings {
                        group_id,
                        label: "weighted_final_leader_for_wave",
                        parameter: &parameter,
                        fixture_parameters: fixture_parameters.clone(),
                        measurement_settings: settings,
                        include_cold,
                    },
                    move || wave_fixture(validators, waves, wave),
                    move |dag, fixture| {
                        black_box(weighted_final_leader_for_wave(
                            dag,
                            wave_u64,
                            3,
                            &fixture.bonds,
                            leader_selection,
                        ))
                    },
                );
                bench_lookup_warm_cold(
                    &mut group,
                    &fixture,
                    LookupWorkloadSettings {
                        group_id,
                        label: "is_weighted_final_leader",
                        parameter: &parameter,
                        fixture_parameters: fixture_parameters.clone(),
                        measurement_settings: settings,
                        include_cold,
                    },
                    move || wave_fixture(validators, waves, wave),
                    move |dag, fixture| {
                        let candidate = fixture.leader.as_ref().expect("wave leader fixture");
                        black_box(is_weighted_final_leader(
                            dag,
                            candidate,
                            3,
                            &fixture.bonds,
                            leader_selection,
                        ))
                    },
                );
                bench_lookup_warm_cold(
                    &mut group,
                    &fixture,
                    LookupWorkloadSettings {
                        group_id,
                        label: "weighted_final_leader_certificate",
                        parameter: &parameter,
                        fixture_parameters,
                        measurement_settings: settings,
                        include_cold,
                    },
                    move || wave_fixture(validators, waves, wave),
                    move |dag, fixture| {
                        let candidate = fixture.leader.as_ref().expect("wave leader fixture");
                        black_box(weighted_final_leader_certificate(
                            dag,
                            candidate,
                            3,
                            &fixture.bonds,
                            leader_selection,
                        ))
                    },
                );
            }
        }
    }
    group.finish();
}

fn bench_lookup_scan_depth(c: &mut Criterion) {
    let group_id = "leader_lookup/scan_depth";
    let mut group = c.benchmark_group(group_id);
    let validator_sets = support::sizes(&[4, 10], &[4, 10, 50]);
    let tail_sets = support::sizes(&[1, 3], &[1, 3, 10]);
    for &validators in &validator_sets {
        for &tail_waves in &tail_sets {
            let settings = configure_group(&mut group, group_id, validators, tail_waves);
            let include_cold = include_cold(validators, tail_waves);
            let parameter = format!("k{tail_waves}_v{validators}");
            let leader_selection = |_wave: u64| Some(support::node(0));
            let lagging_parameters = serde_json::json!({
                "fixture": "lagging_support_tail",
                "validators": validators,
                "tail_waves": tail_waves,
                "supporting_validators": 2 * validators / 3,
                "initial_rounds": 3,
                "wavelength": 3,
                "leader": 0,
            });

            let lagging = OnceCell::new();
            bench_lookup_warm_cold(
                &mut group,
                &lagging,
                LookupWorkloadSettings {
                    group_id,
                    label: "latest_weighted_final_leader_lagging",
                    parameter: &parameter,
                    fixture_parameters: lagging_parameters,
                    measurement_settings: settings,
                    include_cold,
                },
                move || lagging_fixture(validators, tail_waves),
                move |dag, fixture| {
                    black_box(latest_weighted_final_leader(
                        dag,
                        3,
                        &fixture.bonds,
                        leader_selection,
                    ))
                },
            );

            let newest = OnceCell::new();
            let newest_parameters = serde_json::json!({
                "fixture": "newest_finalized_tail",
                "validators": validators,
                "tail_waves": tail_waves,
                "block_count": validators * ((tail_waves + 1) * 3),
                "wavelength": 3,
                "leader": 0,
            });
            bench_lookup_warm_cold(
                &mut group,
                &newest,
                LookupWorkloadSettings {
                    group_id,
                    label: "latest_weighted_final_leader_newest",
                    parameter: &parameter,
                    fixture_parameters: newest_parameters,
                    measurement_settings: settings,
                    include_cold,
                },
                move || newest_fixture(validators, tail_waves),
                move |dag, fixture| {
                    black_box(latest_weighted_final_leader(
                        dag,
                        3,
                        &fixture.bonds,
                        leader_selection,
                    ))
                },
            );
        }
    }
    group.finish();
}

fn bench_lookup_scenarios(c: &mut Criterion) {
    let group_id = "leader_lookup/scenarios";
    let mut group = c.benchmark_group(group_id);
    for validators in support::sizes(&[4, 10], &[4, 10, 50]) {
        let settings = configure_group(&mut group, group_id, validators, 1);
        let include_cold = include_cold(validators, 1);
        let leader_selection = support::rotating_leader(validators);
        for scenario in [
            "missing_leader",
            "equivocating_leader",
            "insufficient_support",
        ] {
            let fixture = OnceCell::new();
            let parameter = format!("{scenario}_v{validators}");
            let fixture_parameters = serde_json::json!({
                "fixture": "leader_lookup_scenario",
                "scenario": scenario,
                "validators": validators,
                "waves": 1,
                "block_count": validators * 3,
                "distribution": "uniform",
                "bond_weights": weight_values(Distribution::Uniform, validators),
                "wavelength": 3,
                "leader_selection": "rotating",
            });
            bench_lookup_warm_cold(
                &mut group,
                &fixture,
                LookupWorkloadSettings {
                    group_id,
                    label: "latest_weighted_final_leader",
                    parameter: &parameter,
                    fixture_parameters: fixture_parameters.clone(),
                    measurement_settings: settings,
                    include_cold,
                },
                move || scenario_fixture(scenario, validators),
                move |dag, fixture| {
                    black_box(latest_weighted_final_leader(
                        dag,
                        3,
                        &fixture.bonds,
                        leader_selection,
                    ))
                },
            );
            bench_lookup_warm_cold(
                &mut group,
                &fixture,
                LookupWorkloadSettings {
                    group_id,
                    label: "leader_block_for_wave",
                    parameter: &parameter,
                    fixture_parameters,
                    measurement_settings: settings,
                    include_cold: false,
                },
                move || scenario_fixture(scenario, validators),
                move |dag, _fixture| black_box(leader_block_for_wave(dag, 0, 3, leader_selection)),
            );
        }
    }
    group.finish();
}

fn bench_leader_lookup_extended(c: &mut Criterion) {
    bench_lookup_distributions(c);
    bench_lookup_unweighted(c);
    bench_lookup_by_wave(c);
    bench_lookup_scan_depth(c);
    bench_lookup_scenarios(c);
}

criterion_group!(benches, bench_leader_lookup, bench_leader_lookup_extended);
criterion_main!(benches);
