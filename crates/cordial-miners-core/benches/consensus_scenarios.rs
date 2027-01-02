//! Non-ideal graph workloads. Fixture labels describe actual graph structure.
//!
//! Matrix fixtures, bonds, expected orderings and cache warming are setup.
//! Each timed region is one ordering call; cached cold cases build a fresh
//! `OrderingCache` per iteration and `pending_parent` builds the post-arrival
//! DAG and cache in setup.
use cordial_miners_core::Block;
use cordial_miners_core::bench_support::{self as support, Distribution};
use cordial_miners_core::blocklace::Blocklace;
use cordial_miners_core::consensus::{
    OrderingCache, PendingBlockBuffer, ValidationConfig, is_weighted_supermajority,
    latest_weighted_final_leader, leader_block_for_wave, weighted_tau, weighted_tau_with_cache,
};
use cordial_miners_core::types::{BlockIdentity, NodeId};
use criterion::measurement::WallTime;
use criterion::{
    BatchSize, BenchmarkGroup, BenchmarkId, Criterion, criterion_group, criterion_main,
};
use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::time::Duration;

#[derive(Clone, Copy)]
struct MeasurementSettings {
    sample_size: usize,
    warm_up_time: Option<Duration>,
    measurement_time: Duration,
}

fn measurement_settings(validators: usize) -> MeasurementSettings {
    let routine = !support::large();
    let heavy = validators > 10;
    MeasurementSettings {
        sample_size: if routine || heavy { 10 } else { 20 },
        warm_up_time: routine.then_some(Duration::from_millis(250)),
        measurement_time: if routine {
            Duration::from_millis(250)
        } else {
            Duration::from_secs(2)
        },
    }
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

fn bench_scenarios(c: &mut Criterion) {
    let round_counts = support::sizes(&[3, 9], &[3, 9, 30]);
    let group_id = "consensus_scenarios";
    let mut group = c.benchmark_group(group_id);
    cordial_miners_core::configure_benchmark_group!(
        &mut group,
        group_id,
        serde_json::json!({"round_counts": round_counts, "validators": 4}),
        Some(20),
        None,
        Some(Duration::from_secs(2)),
    );
    for rounds in round_counts {
        for scenario in [
            "sparse",
            "missing_leader",
            "equivocation",
            "insufficient_support",
        ] {
            let mut blocks = Vec::new();
            let mut previous = Vec::<cordial_miners_core::Block>::new();
            for round in 0..rounds {
                let mut next = Vec::new();
                for validator in 0..4 {
                    if scenario == "missing_leader" && validator == 0 {
                        continue;
                    }
                    if scenario == "insufficient_support" && validator != 0 {
                        continue;
                    }
                    let predecessors = if scenario == "sparse" {
                        previous
                            .iter()
                            .filter(|b| {
                                b.identity.creator == support::node(validator)
                                    || b.identity.creator == support::node((validator + 1) % 4)
                            })
                            .map(|b| b.identity.clone())
                            .collect()
                    } else {
                        previous.iter().map(|b| b.identity.clone()).collect()
                    };
                    next.push(support::block(
                        support::node(validator),
                        (round * 4 + validator) as u64,
                        predecessors,
                        256,
                    ));
                }
                if scenario == "equivocation" && round == 0 {
                    next.push(support::block(
                        support::node(3),
                        u64::MAX,
                        HashSet::new(),
                        256,
                    ));
                }
                blocks.extend(next.iter().cloned());
                previous = next;
            }
            let dag = support::insert_all(&blocks);
            match scenario {
                "missing_leader" => assert!(dag.blocks_by(&support::node(0)).is_empty()),
                "insufficient_support" => assert_eq!(dag.dom().len(), rounds),
                "equivocation" => assert!(dag.find_equivacators().contains(&support::node(3))),
                "sparse" => assert!(blocks.iter().all(|b| b.content.predecessors.len() <= 2)),
                _ => unreachable!(),
            }
            let bonds = support::bonds(4);
            // A fixed leader isolates absence of that leader in missing_leader.
            let leader = |_| Some(support::node(0));
            let expected = weighted_tau(&dag, 3, &bonds, leader).expect("ordering");
            if scenario == "missing_leader" || scenario == "insufficient_support" {
                assert!(latest_weighted_final_leader(&dag, 3, &bonds, leader).is_none());
                assert!(expected.is_empty());
            }
            let mut cache = OrderingCache::default();
            assert_eq!(
                weighted_tau_with_cache(&dag, 3, &bonds, 0, leader, &mut cache).expect("cached"),
                expected
            );
            record_workload(
                group_id,
                scenario,
                &rounds.to_string(),
                serde_json::json!({
                    "fixture": "consensus_scenario",
                    "scenario": scenario,
                    "rounds": rounds,
                    "validators": 4,
                    "block_count": dag.dom().len(),
                    "payload_bytes": 256,
                    "bond_distribution": "uniform",
                    "leader": 0,
                    "wavelength": 3,
                }),
                "Iter",
                MeasurementSettings {
                    sample_size: 20,
                    warm_up_time: None,
                    measurement_time: Duration::from_secs(2),
                },
            );
            group.bench_function(BenchmarkId::new(scenario, rounds), |b| {
                b.iter(|| weighted_tau(&dag, 3, &bonds, leader).expect("ordering"));
            });
        }
    }
    group.finish();
}

fn distribution_name(distribution: Distribution) -> &'static str {
    match distribution {
        Distribution::Uniform => "uniform",
        Distribution::Skewed => "skewed",
        Distribution::LongTail => "long_tail",
        Distribution::Boundary => "boundary",
    }
}

fn configure_group(
    group: &mut BenchmarkGroup<'_, WallTime>,
    group_id: &str,
    validators: usize,
    distributions: &[String],
) -> MeasurementSettings {
    let settings = measurement_settings(validators);
    cordial_miners_core::configure_benchmark_group!(
        group,
        group_id,
        serde_json::json!({"validators": validators, "distributions": distributions}),
        Some(settings.sample_size),
        settings.warm_up_time,
        Some(settings.measurement_time),
    );
    settings
}

fn check_order(dag: &Blocklace, result: &[BlockIdentity]) {
    let unique: HashSet<_> = result.iter().collect();
    assert_eq!(
        unique.len(),
        result.len(),
        "ordering must not contain duplicates"
    );
    let positions: HashMap<_, _> = result.iter().enumerate().map(|(i, id)| (id, i)).collect();
    for id in result {
        if let Some(block) = dag.get(id) {
            for predecessor in &block.content.predecessors {
                if let Some(position) = positions.get(predecessor) {
                    assert!(
                        position < &positions[id],
                        "predecessors precede descendants"
                    );
                }
            }
        }
    }
}

fn sparse_layers(validators: usize, rounds: usize) -> Vec<Vec<Block>> {
    let mut layers = Vec::with_capacity(rounds);
    let mut previous: Vec<Block> = Vec::new();
    for round in 0..rounds {
        let mut next = Vec::with_capacity(validators);
        for validator in 0..validators {
            let predecessors = previous
                .iter()
                .filter(|block| {
                    block.identity.creator == support::node(validator)
                        || block.identity.creator == support::node((validator + 1) % validators)
                })
                .map(|block| block.identity.clone())
                .collect();
            next.push(support::block(
                support::node(validator),
                (round * validators + validator) as u64,
                predecessors,
                256,
            ));
        }
        layers.push(next.clone());
        previous = next;
    }
    layers
}

fn nonleader_equivocation_layers(validators: usize, equivocator_index: usize) -> Vec<Vec<Block>> {
    let equivocator = support::node(equivocator_index);
    let mut layers = Vec::with_capacity(3);
    for round in 0..3 {
        let predecessors: HashSet<BlockIdentity> = layers
            .last()
            .map(|layer: &Vec<Block>| layer.iter().map(|b| b.identity.clone()).collect())
            .unwrap_or_default();
        let mut layer = (0..validators)
            .filter(|&index| index != equivocator_index)
            .map(|index| {
                support::block(
                    support::node(index),
                    (round * validators + index) as u64,
                    predecessors.clone(),
                    256,
                )
            })
            .collect::<Vec<_>>();
        if round == 0 {
            layer.push(support::block(
                equivocator.clone(),
                u64::MAX - 1,
                HashSet::new(),
                256,
            ));
            layer.push(support::block(
                equivocator.clone(),
                u64::MAX,
                HashSet::new(),
                256,
            ));
        }
        layers.push(layer);
    }
    layers
}

struct ScenarioData {
    blocks: Vec<Block>,
    bonds: HashMap<NodeId, u64>,
    expected_final: bool,
    expected_leader_present: bool,
}

fn scenario_data(scenario: &str, validators: usize, distribution: Distribution) -> ScenarioData {
    match scenario {
        "sparse" => {
            let layers = sparse_layers(validators, 3);
            assert!(
                layers
                    .iter()
                    .flatten()
                    .all(|block| block.content.predecessors.len() <= 2),
                "sparse fixture must keep predecessor sets small"
            );
            let blocks = support::flatten(&layers);
            let bonds = support::weights(distribution, validators);
            let leader_only: HashSet<_> = HashSet::from([support::node(0)]);
            let expected_final = is_weighted_supermajority(&leader_only, &bonds);
            ScenarioData {
                blocks,
                bonds,
                expected_final,
                expected_leader_present: true,
            }
        }
        "missing_leader" => {
            let (layers, leaders) = support::rounds_missing_leader(validators, 3);
            assert!(leaders.is_empty());
            let blocks = support::flatten(&layers);
            assert!(
                blocks
                    .iter()
                    .all(|block| block.identity.creator != support::node(0)),
                "missing-leader fixture must omit validator 0"
            );
            ScenarioData {
                blocks,
                bonds: support::weights(distribution, validators),
                expected_final: false,
                expected_leader_present: false,
            }
        }
        "insufficient_support" => {
            let supporters = 2 * validators / 3;
            let (layers, leaders) = support::rounds_insufficient_support(validators, supporters, 3);
            assert_eq!(leaders.len(), 1);
            let blocks = support::flatten(&layers);
            let bonds = support::weights(distribution, validators);
            let support_set: HashSet<_> = (0..supporters).map(support::node).collect();
            let expected_final = is_weighted_supermajority(&support_set, &bonds);
            ScenarioData {
                blocks,
                bonds,
                expected_final,
                expected_leader_present: true,
            }
        }
        "equivocation" => {
            let (layers, leader_blocks) = support::rounds_equivocating_leader(validators, 3);
            assert_eq!(leader_blocks.len(), 2);
            ScenarioData {
                blocks: support::flatten(&layers),
                bonds: support::weights(distribution, validators),
                expected_final: false,
                expected_leader_present: false,
            }
        }
        "insufficient_support_boundary_under" => {
            let (layers, leaders) =
                support::rounds_insufficient_support(validators, validators - 1, 3);
            assert_eq!(leaders.len(), 1);
            let bonds = support::weights(Distribution::Boundary, validators);
            let support_set: HashSet<_> = (0..validators - 1).map(support::node).collect();
            assert!(
                !is_weighted_supermajority(&support_set, &bonds),
                "boundary-under fixture must hold exactly two thirds, not more"
            );
            ScenarioData {
                blocks: support::flatten(&layers),
                bonds,
                expected_final: false,
                expected_leader_present: true,
            }
        }
        "insufficient_support_boundary_over" => {
            let bonds = support::weights(Distribution::Boundary, validators);
            let support_set: HashSet<_> = (0..validators).map(support::node).collect();
            assert!(is_weighted_supermajority(&support_set, &bonds));
            ScenarioData {
                blocks: support::flatten(&support::rounds(validators, 3)),
                bonds,
                expected_final: true,
                expected_leader_present: true,
            }
        }
        "equivocation_dominant_stake" | "equivocation_negligible_stake" => {
            let equivocator_index = validators - 1;
            let mut bonds = support::bonds(validators);
            let weight = if scenario == "equivocation_dominant_stake" {
                100 * (2 * validators as u64 + 1)
            } else {
                1
            };
            bonds.insert(support::node(equivocator_index), weight);
            let non_equivocators: HashSet<_> = (0..equivocator_index).map(support::node).collect();
            let expected_final = is_weighted_supermajority(&non_equivocators, &bonds);
            assert_eq!(
                expected_final,
                scenario == "equivocation_negligible_stake",
                "equivocator stake must decide whether the remaining quorum clears two thirds"
            );
            ScenarioData {
                blocks: support::flatten(&nonleader_equivocation_layers(
                    validators,
                    equivocator_index,
                )),
                bonds,
                expected_final,
                expected_leader_present: true,
            }
        }
        _ => panic!("unknown consensus scenario: {scenario}"),
    }
}

struct OrderingScenarioFixture {
    dag: Blocklace,
    bonds: HashMap<NodeId, u64>,
    warm_cache: OrderingCache,
}

fn scenario_fixture(
    scenario: &str,
    validators: usize,
    distribution: Distribution,
) -> OrderingScenarioFixture {
    let data = scenario_data(scenario, validators, distribution);
    let dag = support::insert_all(&data.blocks);
    let leader = support::rotating_leader(validators);
    assert_eq!(
        leader_block_for_wave(&dag, 0, 3, leader).is_some(),
        data.expected_leader_present,
        "unexpected leader presence for {scenario}"
    );
    let latest = latest_weighted_final_leader(&dag, 3, &data.bonds, leader);
    assert_eq!(
        latest.is_some(),
        data.expected_final,
        "unexpected weighted finality for {scenario}"
    );
    let expected = weighted_tau(&dag, 3, &data.bonds, leader).expect("scenario ordering");
    if data.expected_final {
        assert!(
            !expected.is_empty(),
            "finalized scenario must produce a non-empty ordering: {scenario}"
        );
    } else {
        assert!(
            expected.is_empty(),
            "unfinalized scenario must produce an empty ordering: {scenario}"
        );
    }
    check_order(&dag, &expected);
    match scenario {
        "missing_leader" => assert!(dag.blocks_by(&support::node(0)).is_empty()),
        "equivocation" => assert!(dag.find_equivacators().contains(&support::node(0))),
        "equivocation_dominant_stake" | "equivocation_negligible_stake" => {
            assert!(
                dag.find_equivacators()
                    .contains(&support::node(validators - 1))
            );
        }
        _ => {}
    }

    let mut warm_cache = OrderingCache::default();
    assert_eq!(
        weighted_tau_with_cache(&dag, 3, &data.bonds, 0, leader, &mut warm_cache)
            .expect("cached scenario ordering"),
        expected,
        "cached ordering must match uncached for {scenario}"
    );
    OrderingScenarioFixture {
        dag,
        bonds: data.bonds,
        warm_cache,
    }
}

struct ScenarioOrderingSettings<'a> {
    group_id: &'a str,
    label: &'a str,
    parameter: &'a str,
    fixture_parameters: serde_json::Value,
    measurement_settings: MeasurementSettings,
}

fn bench_scenario_ordering<B, F>(
    group: &mut BenchmarkGroup<'_, WallTime>,
    fixture: &OnceCell<OrderingScenarioFixture>,
    workload: ScenarioOrderingSettings<'_>,
    build: B,
    leader_selection: F,
) where
    B: Fn() -> OrderingScenarioFixture,
    F: Fn(u64) -> Option<NodeId> + Copy,
{
    let ScenarioOrderingSettings {
        group_id,
        label,
        parameter,
        fixture_parameters,
        measurement_settings,
    } = workload;
    record_workload(
        group_id,
        &format!("{label}_uncached"),
        parameter,
        fixture_parameters.clone(),
        "Iter",
        measurement_settings,
    );
    group.bench_function(
        BenchmarkId::new(format!("{label}_uncached"), parameter),
        |b| {
            let fixture = fixture.get_or_init(&build);
            b.iter(|| {
                weighted_tau(&fixture.dag, 3, &fixture.bonds, leader_selection)
                    .expect("scenario ordering")
            });
        },
    );
    record_workload(
        group_id,
        &format!("{label}_warm"),
        parameter,
        fixture_parameters.clone(),
        "Iter",
        measurement_settings,
    );
    group.bench_function(BenchmarkId::new(format!("{label}_warm"), parameter), |b| {
        let fixture = fixture.get_or_init(&build);
        let mut cache = fixture.warm_cache.clone();
        b.iter(|| {
            weighted_tau_with_cache(
                &fixture.dag,
                3,
                &fixture.bonds,
                0,
                leader_selection,
                &mut cache,
            )
            .expect("warm cached scenario ordering")
        });
    });
    let batch_size = BatchSize::PerIteration;
    record_workload(
        group_id,
        &format!("{label}_cold"),
        parameter,
        fixture_parameters,
        &format!("{batch_size:?}"),
        measurement_settings,
    );
    group.bench_function(BenchmarkId::new(format!("{label}_cold"), parameter), |b| {
        let fixture = fixture.get_or_init(&build);
        b.iter_batched_ref(
            OrderingCache::default,
            |cache| {
                weighted_tau_with_cache(&fixture.dag, 3, &fixture.bonds, 0, leader_selection, cache)
                    .expect("cold cached scenario ordering")
            },
            batch_size,
        );
    });
}

fn bench_consensus_matrix(c: &mut Criterion) {
    let group_id = "consensus_scenarios/matrix";
    let mut group = c.benchmark_group(group_id);
    let distributions = if support::large() {
        vec![
            Distribution::Uniform,
            Distribution::Skewed,
            Distribution::LongTail,
        ]
    } else {
        vec![Distribution::Uniform, Distribution::Skewed]
    };
    let validator_sets = support::sizes(&[4, 10], &[4, 10, 50]);
    let distribution_names: Vec<_> = distributions
        .iter()
        .map(|&distribution| distribution_name(distribution).to_string())
        .collect();
    for validators in validator_sets {
        let settings = configure_group(&mut group, group_id, validators, &distribution_names);
        let leader = support::rotating_leader(validators);
        let parameter = format!("v{validators}");
        for scenario in [
            "sparse",
            "missing_leader",
            "equivocation",
            "insufficient_support",
        ] {
            for &distribution in &distributions {
                let fixture = OnceCell::new();
                let label = format!("{scenario}_{}", distribution_name(distribution));
                bench_scenario_ordering(
                    &mut group,
                    &fixture,
                    ScenarioOrderingSettings {
                        group_id,
                        label: &label,
                        parameter: &parameter,
                        fixture_parameters: serde_json::json!({
                            "scenario": scenario,
                            "validators": validators,
                            "distribution": distribution_name(distribution),
                            "rounds": 3,
                            "payload_bytes": 256,
                            "wavelength": 3,
                            "leader_selection": "rotating",
                        }),
                        measurement_settings: settings,
                    },
                    || scenario_fixture(scenario, validators, distribution),
                    leader,
                );
            }
        }
        for scenario in [
            "insufficient_support_boundary_under",
            "insufficient_support_boundary_over",
            "equivocation_dominant_stake",
            "equivocation_negligible_stake",
        ] {
            let fixture = OnceCell::new();
            bench_scenario_ordering(
                &mut group,
                &fixture,
                ScenarioOrderingSettings {
                    group_id,
                    label: scenario,
                    parameter: &parameter,
                    fixture_parameters: serde_json::json!({
                        "scenario": scenario,
                        "validators": validators,
                        "distribution": "uniform",
                        "rounds": 3,
                        "payload_bytes": 256,
                        "wavelength": 3,
                        "leader_selection": "rotating",
                    }),
                    measurement_settings: settings,
                },
                || scenario_fixture(scenario, validators, Distribution::Uniform),
                leader,
            );
        }
    }
    group.finish();
}

struct PendingParentFixture {
    before_blocks: Vec<Block>,
    parent: Block,
    candidate: Block,
    support_blocks: Vec<Block>,
    bonds: HashMap<NodeId, u64>,
}

fn post_arrival_dag(fixture: &PendingParentFixture) -> Blocklace {
    let mut dag = support::insert_all(&fixture.before_blocks);
    dag.insert(fixture.parent.clone(), &support::FixtureVerifier)
        .expect("missing parent insertion");
    let mut buffer = PendingBlockBuffer::new();
    let _ = buffer.buffer_block_with_missing_predecessors_known(
        fixture.candidate.clone(),
        HashSet::from([fixture.parent.identity.clone()]),
    );
    let rejected =
        buffer.retry_buffered_blocks(&mut dag, &fixture.bonds, &ValidationConfig::default());
    debug_assert!(rejected.is_empty());
    for block in &fixture.support_blocks {
        dag.insert(block.clone(), &support::FixtureVerifier)
            .expect("support insertion");
    }
    dag
}

fn pending_parent_fixture(validators: usize) -> PendingParentFixture {
    let layers = support::rounds(validators, 6);
    let bonds = support::bonds(validators);
    let leader = support::rotating_leader(validators);
    let parent = layers[2][0].clone();
    let before_blocks: Vec<Block> = support::flatten(&layers[..3])
        .into_iter()
        .filter(|block| block.identity != parent.identity)
        .collect();
    let before_dag = support::insert_all(&before_blocks);
    let expected_before =
        weighted_tau(&before_dag, 3, &bonds, leader).expect("pre-arrival ordering");
    assert!(!expected_before.is_empty());
    check_order(&before_dag, &expected_before);

    let candidate = support::block(
        support::node(1),
        (3 * validators) as u64,
        layers[2]
            .iter()
            .map(|block| block.identity.clone())
            .collect(),
        256,
    );
    let predecessors4: HashSet<_> = HashSet::from([candidate.identity.clone()]);
    let round4: Vec<Block> = (0..validators)
        .map(|index| {
            support::block(
                support::node(index),
                (4 * validators + index) as u64,
                predecessors4.clone(),
                256,
            )
        })
        .collect();
    let predecessors5: HashSet<_> = round4.iter().map(|block| block.identity.clone()).collect();
    let round5: Vec<Block> = (0..validators)
        .map(|index| {
            support::block(
                support::node(index),
                (5 * validators + index) as u64,
                predecessors5.clone(),
                256,
            )
        })
        .collect();

    let fixture = PendingParentFixture {
        before_blocks,
        parent,
        candidate,
        support_blocks: round4.into_iter().chain(round5).collect(),
        bonds,
    };
    let post_dag = post_arrival_dag(&fixture);
    assert!(
        post_dag.get(&fixture.candidate.identity).is_some(),
        "buffered candidate must resolve after the parent arrives"
    );
    let expected_after =
        weighted_tau(&post_dag, 3, &fixture.bonds, leader).expect("post-arrival ordering");
    check_order(&post_dag, &expected_after);
    assert!(expected_after.starts_with(&expected_before));
    assert!(expected_after.len() > expected_before.len());
    let mut cache = OrderingCache::default();
    assert_eq!(
        weighted_tau_with_cache(&post_dag, 3, &fixture.bonds, 0, leader, &mut cache,)
            .expect("post-arrival cached ordering"),
        expected_after
    );
    fixture
}

fn bench_pending_parent(c: &mut Criterion) {
    let group_id = "consensus_scenarios/pending_parent";
    let mut group = c.benchmark_group(group_id);
    let validator_sets = support::sizes(&[4, 10], &[4, 10, 50]);
    for validators in validator_sets {
        let settings = configure_group(&mut group, group_id, validators, &[]);
        let leader = support::rotating_leader(validators);
        let fixture = OnceCell::new();
        let function_id = "arrival_first_cached_order";
        let value_str = format!("v{validators}");
        let batch_size = BatchSize::PerIteration;
        record_workload(
            group_id,
            function_id,
            &value_str,
            serde_json::json!({
                "fixture": "pending_parent_arrival",
                "validators": validators,
                "history_rounds": 6,
                "missing_parent_count": 1,
                "candidate_payload_bytes": 256,
                "support_rounds": 2,
                "wavelength": 3,
                "leader_selection": "rotating",
            }),
            &format!("{batch_size:?}"),
            settings,
        );
        group.bench_function(BenchmarkId::new(function_id, value_str), |b| {
            let fixture = fixture.get_or_init(|| pending_parent_fixture(validators));
            b.iter_batched_ref(
                || (post_arrival_dag(fixture), OrderingCache::default()),
                |(dag, cache)| {
                    weighted_tau_with_cache(dag, 3, &fixture.bonds, 0, leader, cache)
                        .expect("post-arrival cached ordering")
                },
                batch_size,
            );
        });
    }
    group.finish();
}

criterion_group!(
    benches,
    bench_scenarios,
    bench_consensus_matrix,
    bench_pending_parent
);
criterion_main!(benches);
