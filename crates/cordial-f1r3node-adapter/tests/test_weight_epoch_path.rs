//! Correctness of the inputs timed by `benches/weight_epoch.rs`.
#[path = "../benches/support/weight_epoch_fixture.rs"]
mod fixture;

use cordial_f1r3node_adapter::{
    live_ingress::PorWeightActivationError,
    por::{DurablePorStateError, PorWeightActivationOutcome},
};
use cordial_miners_core::{
    BlockIdentity, NodeId,
    consensus::{
        WeightedEpochBoundary, depth, wave_of_round, weighted_tau,
        weighted_tau_after_epoch_boundary,
    },
};
use cordial_por::{authorized_validator_weights, replay_reputation_transition_with_penalties};
use fixture::*;

fn specs() -> Vec<Spec> {
    let mut specs = Vec::new();
    for n in [4, 10] {
        specs.push(Spec::new(n, Scenario::NoChange));
        specs.push(Spec::new(n, Scenario::Update));
        specs.push(Spec::new(n, Scenario::Update).skewed());
        specs.push(Spec::new(n, Scenario::Exclusion(1)));
        specs.push(Spec::new(n, Scenario::Exclusion(2)));
    }
    specs
}

fn leaders(f: &Fixture) -> Vec<NodeId> {
    f.seeds.iter().map(|&seed| f.node(seed)).collect()
}

#[test]
fn committed_weights_and_epoch_match_an_independent_replay() {
    for spec in specs() {
        let f = Fixture::new(spec);
        let label = spec.label();
        let batch = f.completed.batch();
        let next = replay_reputation_transition_with_penalties(
            &previous_vector(&f.initial),
            &batch.ratings,
            batch.round,
            &config(),
            f.completed.penalties(),
        )
        .unwrap();

        let (_dir, runtime) = f.committed();
        let weights = runtime.ingress().bonds();
        let record = runtime.active_future_epoch().expect("installed epoch");
        assert_eq!(&record.new_weights(), weights, "{label}");
        assert_eq!(record.old_weights(), f.old_weights(), "{label}");
        assert_eq!(record.por_round(), 1, "{label}");
        let anchor = f.before.anchor.as_ref().unwrap();
        let anchor_wave = wave_of_round(
            depth(runtime.ingress().blocklace(), anchor).unwrap(),
            WAVELENGTH,
        )
        .unwrap();
        assert_eq!(record.effective_wave(), anchor_wave + 1, "{label}");

        let state = runtime.state().state().unwrap();
        assert_eq!(state.reputation_list().entries, next.entries, "{label}");
        assert_eq!(
            weights,
            &authorized_validator_weights(state, &leaders(&f)).unwrap(),
            "{label}"
        );
        for &seed in &f.offenders {
            assert_eq!(weights[&f.node(seed)], 0, "{label}");
        }
        match spec.scenario {
            Scenario::NoChange => assert_eq!(weights, &f.old_weights(), "{label}"),
            // Observed behaviour: an unrated validator carries its reputation
            // forward while rated ones are reduced by the clamp.
            Scenario::Update => {
                assert_ne!(weights, &f.old_weights(), "{label}");
                let absent = *f.seeds.last().unwrap();
                assert_eq!(
                    weights[&f.node(absent)],
                    f.old_weights()[&f.node(absent)],
                    "{label}"
                );
                if spec.distribution == Distribution::Equal {
                    assert!(
                        f.seeds[..f.seeds.len() - 1]
                            .iter()
                            .all(|&seed| weights[&f.node(seed)] < f.old_weights()[&f.node(seed)]),
                        "{label}: {weights:?}"
                    );
                }
            }
            Scenario::Exclusion(n) => {
                assert_eq!(weights.values().filter(|&&w| w == 0).count(), n, "{label}")
            }
        }
    }
}

#[test]
fn history_is_retained_and_ordering_matches_the_core_reference() {
    for spec in specs() {
        let f = Fixture::new(spec);
        let label = spec.label();
        let leaders = leaders(&f);
        let leader = |wave: u64| Some(leaders[wave as usize % leaders.len()].clone());
        let (dir, mut runtime) = f.committed();
        let immediately = runtime.publish_finalized_output().unwrap();
        assert_eq!(immediately.blocks, f.before.blocks, "{label}");

        let extension = f.extension(&f.honest(), 2);
        for block in &extension {
            runtime
                .ingress_mut()
                .ingest_trusted_block(block.clone())
                .unwrap();
        }
        let cold = runtime.publish_finalized_output().unwrap();
        let warm = runtime.publish_finalized_output().unwrap();
        assert_eq!(cold.blocks, warm.blocks, "{label}");
        assert_eq!(cold.anchor, warm.anchor, "{label}");
        assert_eq!(
            &cold.blocks[..f.before.blocks.len()],
            f.before.blocks,
            "{label}"
        );

        let record = runtime.active_future_epoch().unwrap().clone();
        let lace = runtime.ingress().blocklace();
        let (reference, reference_leader) = weighted_tau_after_epoch_boundary(
            lace,
            WAVELENGTH,
            &record.old_weights(),
            &record.new_weights(),
            WeightedEpochBoundary {
                final_leader: record.sealed_leader(),
                ordered_prefix: &f.before.blocks,
                effective_wave: record.effective_wave(),
            },
            leader,
        )
        .unwrap();
        assert_eq!(cold.blocks, reference, "{label}");
        // The published anchor carries no signature, so compare consensus identity.
        assert!(
            cold.anchor
                .as_ref()
                .is_some_and(|anchor| anchor.same_consensus_identity(&reference_leader)),
            "{label}: final leader differs from the reference"
        );
        if spec.scenario == Scenario::NoChange {
            let plain = weighted_tau(lace, WAVELENGTH, &f.old_weights(), leader).unwrap();
            assert_eq!(cold.blocks, plain, "{label}");
        }
        assert!(
            cold.blocks.len() > f.before.blocks.len(),
            "{label}: nothing new finalized"
        );

        // Restart and replay from the durable record.
        let blocks: Vec<_> = f.blocks.iter().chain(&extension).cloned().collect();
        drop(runtime);
        let mut restarted = cordial_f1r3node_adapter::por::PorRuntime::open(
            dir.path(),
            f.initial.clone(),
            f.ingress(),
            config(),
            SHARD,
            WAVELENGTH,
        )
        .unwrap();
        for block in blocks {
            restarted.ingress_mut().ingest_trusted_block(block).unwrap();
        }
        let recovered = restarted.publish_finalized_output().unwrap();
        let weights = restarted.ingress().bonds();
        assert_eq!(weights, &record.new_weights(), "{label}");
        assert_eq!(weights.len(), leaders.len(), "{label}");
        for &seed in &f.offenders {
            assert_eq!(weights.get(&f.node(seed)), Some(&0), "{label}");
        }
        assert_eq!(recovered.blocks, cold.blocks, "{label}");
        assert_eq!(recovered.anchor, cold.anchor, "{label}");
    }
}

/// Two of four excluded: the two remaining producers are 50% of the old table
/// and 100% of the new one, so the weights alone decide finality.
#[test]
fn new_weights_alone_change_the_finality_decision_at_the_boundary() {
    let f = Fixture::new(Spec::new(4, Scenario::Exclusion(2)));
    let extension = f.extension(&f.honest(), 2);
    let leaders = leaders(&f);
    let leader = |wave: u64| Some(leaders[wave as usize % leaders.len()].clone());

    let ordered = |commit: bool| -> (Vec<BlockIdentity>, u64) {
        let (_dir, mut runtime) = if commit { f.committed() } else { f.runtime() };
        for block in &extension {
            runtime
                .ingress_mut()
                .ingest_trusted_block(block.clone())
                .unwrap();
        }
        let output = runtime.publish_finalized_output().unwrap();
        let wave = wave_of_round(
            depth(
                runtime.ingress().blocklace(),
                output.anchor.as_ref().unwrap(),
            )
            .unwrap(),
            WAVELENGTH,
        )
        .unwrap();
        (output.blocks, wave)
    };

    let (old, old_wave) = ordered(false);
    let (new, new_wave) = ordered(true);
    assert_eq!(old, f.before.blocks);
    assert!(new.len() > old.len());
    assert!(new_wave > old_wave);
    // Same answer from the core function on the old table alone.
    let mut ingress = f.published_ingress();
    for block in &extension {
        ingress.ingest_trusted_block(block.clone()).unwrap();
    }
    assert_eq!(
        weighted_tau(ingress.blocklace(), WAVELENGTH, &f.old_weights(), leader).unwrap(),
        old
    );
}

#[test]
fn thinned_batches_vary_rating_volume_and_still_transition() {
    let f = Fixture::new(Spec::new(10, Scenario::Update));
    let batch = f.completed.batch();
    let previous = previous_vector(&f.initial);
    let mut last = 0;
    for per_rater in [1, 5, 9] {
        let ratings = thinned(&batch.ratings, per_rater);
        assert!(ratings.len() > last, "volume did not grow");
        last = ratings.len();
        replay_reputation_transition_with_penalties(
            &previous,
            &ratings,
            batch.round,
            &config(),
            None,
        )
        .unwrap();
    }
    assert_eq!(last, batch.ratings.len());
}

/// Immediate activation clears the live ordering cache. Unlike a future epoch it
/// reorders all history with the new weights, so it must keep the published prefix.
#[test]
fn immediate_activation_invalidates_the_live_cache_and_matches_reference() {
    for spec in specs() {
        let f = Fixture::new(spec.unsigned());
        let label = spec.label();
        let leaders = leaders(&f);
        let leader = |wave: u64| Some(leaders[wave as usize % leaders.len()].clone());
        let (_dir, mut state, mut ingress) = f.awaiting_activation();
        assert!(
            ingress.ordering_diagnostics().cache_entries > 0,
            "{label}: cache not warm"
        );

        assert_eq!(
            state.activate_weights(&mut ingress).unwrap(),
            PorWeightActivationOutcome::Activated,
            "{label}"
        );
        let new = ingress.bonds().clone();
        assert_eq!(
            new,
            authorized_validator_weights(state.state().unwrap(), &leaders).unwrap(),
            "{label}"
        );
        let full = ingress.ordering_diagnostics().full_recomputations;
        let first = ingress.latest_finalized_ordered_output(WAVELENGTH).unwrap();
        // With identical weights and no new blocks, the published output is
        // reused by fingerprint even though the ordering cache was cleared.
        let recomputed = u64::from(new != f.old_weights());
        assert_eq!(
            ingress.ordering_diagnostics().full_recomputations,
            full + recomputed,
            "{label}: unexpected ordering path"
        );
        assert_eq!(
            &first.blocks[..f.before.blocks.len()],
            f.before.blocks,
            "{label}"
        );

        for block in f.extension(&f.honest(), 2) {
            ingress.ingest_trusted_block(block).unwrap();
        }
        let after = ingress.latest_finalized_ordered_output(WAVELENGTH).unwrap();
        let reference = weighted_tau(ingress.blocklace(), WAVELENGTH, &new, leader).unwrap();
        assert_eq!(after.blocks, reference, "{label}");
    }
}

/// Records current behaviour: identical weights are rejected when blocks carry
/// signatures. If this test starts failing, the comparison has been fixed and the
/// activation benchmarks can use signed history.
#[test]
fn immediate_activation_currently_rejects_signed_history() {
    let f = Fixture::new(Spec::new(4, Scenario::NoChange));
    let (_dir, mut state, mut ingress) = f.awaiting_activation();
    assert_eq!(
        authorized_validator_weights(state.state().unwrap(), &leaders(&f)).unwrap(),
        f.old_weights(),
    );
    assert!(matches!(
        state.activate_weights(&mut ingress),
        Err(DurablePorStateError::Activation(
            PorWeightActivationError::WouldRewriteFinalizedLeader
        ))
    ));
}
