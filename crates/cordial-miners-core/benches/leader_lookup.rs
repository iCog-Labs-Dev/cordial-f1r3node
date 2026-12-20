//! Final-leader lookup workloads over parameterized DAGs, validator sets,
//! weight distributions, and ancestor-index cache states.
//!
//! Timing boundaries:
//! - DAG construction, bond maps, structural expectations, and preflight
//!   assertions are setup and never timed. Fixtures are built lazily via
//!   `OnceCell` so filtered-out cases do no setup.
//! - `latest_weighted_final_leader`, `latest_final_leader`, and the weighted
//!   per-wave predicates time only the public lookup call on a prepared DAG.
//! - `leader_block_for_wave` is index-free and is measured warm only. The
//!   weighted per-wave lookups include ancestor-index construction on `cold`
//!   runs and reuse the prepared index on `warm` runs.
//! - `cold` rebuilds a fresh `Blocklace` per iteration with `iter_batched_ref`;
//!   rebuilding and destruction are untimed. `warm` uses the prepared DAG whose
//!   ancestor index was built by preflight approval/finality calls.
//! - Weighted lookup APIs construct `WeightSnapshot::from_bonds` and a fresh
//!   ratification memo on every public call; both are included in the timed
//!   region.
//! - `scan_depth` compares a full wave 0 followed by insufficient-support tail
//!   waves (backward scan to wave 0) against a same-sized fully supported DAG
//!   (early exit at the newest wave). `scenarios` uses one-wave fixtures.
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

fn bench_leader_lookup(c: &mut Criterion) {
    for skewed in [false, true] {
        let mut group = c.benchmark_group(if skewed {
            "leader_lookup/skewed_bonds"
        } else {
            "leader_lookup/uniform_bonds"
        });
        group.sample_size(20);
        group.measurement_time(Duration::from_secs(2));
        for waves in support::sizes(&[1, 3], &[1, 3, 10]) {
            for validators in support::sizes(&[4, 10], &[4, 10, 50]) {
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
                group.bench_function(
                    BenchmarkId::new(format!("w{waves}_v{validators}"), "lookup"),
                    |b| {
                        b.iter(|| latest_weighted_final_leader(&dag, 3, &bonds, leader));
                    },
                );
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

fn configure_group(group: &mut BenchmarkGroup<'_, WallTime>, validators: usize, waves: usize) {
    let routine = !support::large();
    let heavy = validators > 10 || waves >= 3;
    group.sample_size(if routine || heavy { 10 } else { 20 });
    if routine {
        group.measurement_time(Duration::from_millis(250));
        group.warm_up_time(Duration::from_millis(250));
    } else {
        group.measurement_time(Duration::from_secs(2));
    }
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

fn bench_lookup_warm_cold<B, F, R>(
    group: &mut BenchmarkGroup<'_, WallTime>,
    fixture: &OnceCell<LookupFixture>,
    label: &str,
    parameter: &str,
    include_cold: bool,
    build: B,
    timed: F,
) where
    B: Fn() -> LookupFixture,
    F: Fn(&Blocklace, &LookupFixture) -> R,
{
    group.bench_function(BenchmarkId::new(label, format!("{parameter}_warm")), |b| {
        let fixture = fixture.get_or_init(&build);
        b.iter(|| timed(&fixture.dag, fixture));
    });
    if include_cold {
        group.bench_function(BenchmarkId::new(label, format!("{parameter}_cold")), |b| {
            let fixture = fixture.get_or_init(&build);
            b.iter_batched_ref(
                || support::insert_all(&fixture.blocks),
                |dag| timed(dag, fixture),
                BatchSize::PerIteration,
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
    // Mirrors rounds_insufficient_support while connecting the first tail
    // layer to wave 0's full final layer.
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
    let mut group = c.benchmark_group("leader_lookup/distributions");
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
            configure_group(&mut group, validators, waves);
            let include_cold = include_cold(validators, waves);
            for &distribution in distributions {
                let fixture = OnceCell::new();
                let label = format!(
                    "latest_weighted_final_leader_{}",
                    distribution_name(distribution)
                );
                let parameter = format!("w{waves}_v{validators}");
                bench_lookup_warm_cold(
                    &mut group,
                    &fixture,
                    &label,
                    &parameter,
                    include_cold,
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
    let mut group = c.benchmark_group("leader_lookup/unweighted");
    let validator_sets = support::sizes(&[4, 10], &[4, 10, 50]);
    let wave_sets = support::sizes(&[1, 3], &[1, 3, 10]);
    for &validators in &validator_sets {
        let fault_bound = max_byzantine_faults(validators);
        let leader_selection = support::rotating_leader(validators);
        for &waves in &wave_sets {
            configure_group(&mut group, validators, waves);
            let include_cold = include_cold(validators, waves);
            let fixture = OnceCell::new();
            let parameter = format!("w{waves}_v{validators}");
            bench_lookup_warm_cold(
                &mut group,
                &fixture,
                "latest_final_leader",
                &parameter,
                include_cold,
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
    let mut group = c.benchmark_group("leader_lookup/by_wave");
    let validator_sets = support::sizes(&[4, 10], &[4, 10, 50]);
    let wave_sets = support::sizes(&[1, 3], &[1, 3, 10]);
    for &validators in &validator_sets {
        let leader_selection = support::rotating_leader(validators);
        for &waves in &wave_sets {
            configure_group(&mut group, validators, waves);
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
                bench_lookup_warm_cold(
                    &mut group,
                    &fixture,
                    "leader_block_for_wave",
                    &parameter,
                    false,
                    move || wave_fixture(validators, waves, wave),
                    move |dag, _fixture| {
                        black_box(leader_block_for_wave(dag, wave_u64, 3, leader_selection))
                    },
                );
                bench_lookup_warm_cold(
                    &mut group,
                    &fixture,
                    "weighted_final_leader_for_wave",
                    &parameter,
                    include_cold,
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
                    "is_weighted_final_leader",
                    &parameter,
                    include_cold,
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
                    "weighted_final_leader_certificate",
                    &parameter,
                    include_cold,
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
    let mut group = c.benchmark_group("leader_lookup/scan_depth");
    let validator_sets = support::sizes(&[4, 10], &[4, 10, 50]);
    let tail_sets = support::sizes(&[1, 3], &[1, 3, 10]);
    for &validators in &validator_sets {
        for &tail_waves in &tail_sets {
            configure_group(&mut group, validators, tail_waves);
            let include_cold = include_cold(validators, tail_waves);
            let parameter = format!("k{tail_waves}_v{validators}");
            let leader_selection = |_wave: u64| Some(support::node(0));

            let lagging = OnceCell::new();
            bench_lookup_warm_cold(
                &mut group,
                &lagging,
                "latest_weighted_final_leader_lagging",
                &parameter,
                include_cold,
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
            bench_lookup_warm_cold(
                &mut group,
                &newest,
                "latest_weighted_final_leader_newest",
                &parameter,
                include_cold,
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
    let mut group = c.benchmark_group("leader_lookup/scenarios");
    for validators in support::sizes(&[4, 10], &[4, 10, 50]) {
        configure_group(&mut group, validators, 1);
        let include_cold = include_cold(validators, 1);
        let leader_selection = support::rotating_leader(validators);
        for scenario in [
            "missing_leader",
            "equivocating_leader",
            "insufficient_support",
        ] {
            let fixture = OnceCell::new();
            let parameter = format!("{scenario}_v{validators}");
            bench_lookup_warm_cold(
                &mut group,
                &fixture,
                "latest_weighted_final_leader",
                &parameter,
                include_cold,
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
                "leader_block_for_wave",
                &parameter,
                false,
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
