use cordial_miners_core::bench_support as support;
use cordial_miners_core::consensus::{
    ValidationConfig, is_weighted_final_leader, is_weighted_supermajority, leader_block_for_wave,
    validate_block,
};
use std::collections::{BTreeSet, HashSet};

#[test]
fn boundary_weights_require_the_last_validator_for_supermajority() {
    for validators in [4, 10] {
        let bonds = support::weights(support::Distribution::Boundary, validators);
        let without_last: HashSet<_> = (0..validators - 1).map(support::node).collect();
        assert!(
            !is_weighted_supermajority(&without_last, &bonds),
            "validators 0..v-1 hold exactly two thirds, not a strict supermajority"
        );

        let all: HashSet<_> = (0..validators).map(support::node).collect();
        assert!(is_weighted_supermajority(&all, &bonds));
    }
}

#[test]
fn skewed_and_long_tail_weights_match_their_definitions() {
    let skewed = support::weights(support::Distribution::Skewed, 4);
    assert_eq!(skewed[&support::node(0)], 1_000);
    assert_eq!(skewed.values().sum::<u64>(), 1_300);
    assert!((1..4).all(|index| skewed[&support::node(index)] == 100));

    let long_tail = support::weights(support::Distribution::LongTail, 10);
    let expected = [1_000, 500, 333, 250, 200, 166, 142, 125, 111, 100];
    let actual: Vec<_> = (0..10)
        .map(|index| long_tail[&support::node(index)])
        .collect();
    assert_eq!(actual, expected);
    assert_eq!(actual.iter().sum::<u64>(), 2_927);
    assert!(actual.windows(2).all(|pair| pair[0] >= pair[1]));
}

#[test]
fn signed_dag_with_ten_validators_validates_its_candidate() {
    let (dag, bonds, candidate) = support::signed_dag_with(10, 20);
    assert_eq!(dag.dom().len(), 20);
    assert_eq!(bonds.len(), 10);
    assert!(!candidate.identity.signature.is_empty());

    let result = validate_block(&candidate, &dag, &bonds, &ValidationConfig::default());
    assert!(result.is_valid(), "candidate errors: {:?}", result.errors());
}

#[test]
fn signed_dag_with_rounds_every_bench_history_and_validates_its_candidate() {
    let mut cases = BTreeSet::new();
    for n in [8, 16] {
        cases.insert((4, support::history_len(n, 4)));
    }
    for validators in [4, 10] {
        for n in [16, 32, 100, 1_000, 4_000] {
            cases.insert((validators, support::history_len(n, validators)));
        }
    }
    // Chain-axiom validation is quadratic in history depth and is not the
    // fixture-rounding property under test; keep the other default checks.
    let config = ValidationConfig {
        check_chain_axiom: false,
        ..ValidationConfig::default()
    };

    for (validators, count) in cases {
        let (dag, bonds, candidate) = support::signed_dag_with(validators, count);
        assert_eq!(
            dag.dom().len(),
            count,
            "validators={validators} count={count}"
        );
        assert_eq!(bonds.len(), validators);
        assert!(!candidate.identity.signature.is_empty());
        let result = validate_block(&candidate, &dag, &bonds, &config);
        assert!(
            result.is_valid(),
            "validators={validators} count={count} errors: {:?}",
            result.errors()
        );
    }
}

#[test]
fn healthy_scenario_finalizes_its_leader() {
    let validators = 4;
    let layers = support::rounds(validators, 3);
    let dag = support::insert_all(&support::flatten(&layers));
    let bonds = support::weights(support::Distribution::Uniform, validators);
    let leader = support::rotating_leader(validators);

    let leader_block = leader_block_for_wave(&dag, 0, 3, leader).expect("unique leader block");
    assert_eq!(leader_block, layers[0][0].identity);
    assert!(is_weighted_final_leader(
        &dag,
        &leader_block,
        3,
        &bonds,
        leader
    ));
}

#[test]
fn insufficient_support_scenario_does_not_finalize_its_leader() {
    let validators = 4;
    let (layers, leader_blocks) = support::rounds_insufficient_support(validators, 1, 3);
    assert_eq!(leader_blocks.len(), 1);
    let dag = support::insert_all(&support::flatten(&layers));
    let bonds = support::weights(support::Distribution::Uniform, validators);
    let leader = support::rotating_leader(validators);

    assert_eq!(
        leader_block_for_wave(&dag, 0, 3, leader),
        Some(leader_blocks[0].clone())
    );
    assert!(!is_weighted_final_leader(
        &dag,
        &leader_blocks[0],
        3,
        &bonds,
        leader
    ));
}

#[test]
fn equivocating_leader_scenario_has_no_unique_or_final_leader() {
    let validators = 4;
    let (layers, leader_blocks) = support::rounds_equivocating_leader(validators, 3);
    assert_eq!(leader_blocks.len(), 2);
    let dag = support::insert_all(&support::flatten(&layers));
    let bonds = support::weights(support::Distribution::Uniform, validators);
    let leader = support::rotating_leader(validators);

    assert_eq!(leader_block_for_wave(&dag, 0, 3, leader), None);
    for leader_block in &leader_blocks {
        assert!(!is_weighted_final_leader(
            &dag,
            leader_block,
            3,
            &bonds,
            leader
        ));
    }
}

#[test]
fn missing_leader_scenario_has_no_leader_block() {
    let validators = 4;
    let (layers, leader_blocks) = support::rounds_missing_leader(validators, 3);
    assert!(leader_blocks.is_empty());
    let dag = support::insert_all(&support::flatten(&layers));
    let leader = support::rotating_leader(validators);

    assert_eq!(leader_block_for_wave(&dag, 0, 3, leader), None);
}
