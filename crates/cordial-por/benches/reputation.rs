//! PoR computation starts with structurally valid records. The 70-byte
//! signatures stand in for authenticated input. The adapter's por_checkpoint
//! target measures real rating verification separately.
use cordial_miners_core::bench_support as support;
use cordial_por::{
    InactivityPenalty, PorConfig, RatingRecord, ReputationEntry, ReputationPenaltyEvents,
    ReputationState, ReputationVector, apply_inactivity_decay, apply_slash_to_reputation,
    authorized_validator_weights, build_rating_batch, build_rating_matrix, clamp_reputation_value,
    compute_liquid_rank_contribution, compute_slash_penalty, normalize_rating_matrix,
    replay_reputation_transition, replay_reputation_transition_with_penalties, reputation_weights,
};
use criterion::{
    BatchSize, BenchmarkGroup, BenchmarkId, Criterion, Throughput, criterion_group, criterion_main,
    measurement::WallTime,
};
use std::{hint::black_box, time::Duration};

// Emit one offset at a time, so batching has to reorder the input. Each
// recipient gets distinct peers, with either all high scores or one high score.
fn ratings(n: usize, degree: usize, skewed: bool, config: &PorConfig) -> Vec<RatingRecord> {
    assert!((2..n).contains(&degree));
    let mut records = Vec::with_capacity(n * degree);
    for offset in 1..=degree {
        let score = if skewed && offset > 1 {
            config.minimum_rating
        } else {
            config.maximum_rating
        };
        for recipient in 0..n {
            records.push(RatingRecord::new(
                1,
                support::node((recipient + offset) % n),
                support::node(recipient),
                score,
                vec![1; 70],
            ));
        }
    }
    records
}

fn bench_ratings(
    group: &mut BenchmarkGroup<'_, WallTime>,
    previous: &ReputationVector,
    config: &PorConfig,
    degree: usize,
    skewed: bool,
) {
    let n = previous.values.len();
    let distribution = if skewed { "skewed" } else { "uniform" };
    let case = format!("n{n}_k{degree}_{distribution}");
    let records = ratings(n, degree, skewed, config);
    let batch = build_rating_batch(1, records.clone(), config).expect("batch");
    assert_eq!(batch.round, 1);
    assert_eq!(batch.ratings.len(), n * degree);
    assert!(batch.ratings.windows(2).all(|pair| {
        (&pair[0].recipient, &pair[0].rater) < (&pair[1].recipient, &pair[1].rater)
    }));
    let matrix = build_rating_matrix(&batch).expect("matrix");
    assert_eq!(matrix.round, 1);
    assert_eq!(matrix.ratings, batch.ratings);

    // With default bounds, maxima normalize to 1 and minima to 1/2 in
    // mixed rows. Uniform prior weights give a closed-form row sum.
    let normalized = normalize_rating_matrix(&matrix, config).expect("normalize");
    assert_eq!(normalized.round, 1);
    assert_eq!(normalized.ratings.len(), records.len());
    for (entry, raw) in normalized.ratings.iter().zip(&matrix.ratings) {
        assert_eq!(entry.recipient, raw.recipient);
        assert_eq!(entry.rater, raw.rater);
        assert_eq!(entry.score, raw.score);
        let expected = if raw.score == 0 {
            config.scale / 2
        } else {
            config.scale
        };
        assert_eq!(entry.normalized_score, expected);
    }
    let initial = config.initial_reputation;
    let rank = if skewed {
        initial + (degree as u64 - 1) * (initial / 2)
    } else {
        initial * degree as u64
    };
    let contribution =
        compute_liquid_rank_contribution(&normalized, previous, config).expect("rank");
    assert_eq!(contribution.round, 1);
    assert_eq!(contribution.values.len(), n);
    let next = replay_reputation_transition(previous, &records, 1, config).expect("replay");
    assert_eq!(next.round, 1);
    assert_eq!(next.entries.len(), n);
    // Default alpha is 3/5. Check replay against the scalar clamp, independent
    // of matrix construction, vector blending and replay order.
    let blended = (3 * rank + 2 * initial) / 5;
    let expected = clamp_reputation_value(blended, config.scale).expect("scalar clamp");
    for i in 0..n {
        assert_eq!(
            contribution.values[i],
            ReputationEntry::new(support::node(i), rank)
        );
        assert_eq!(
            next.entries[i],
            ReputationEntry::new(support::node(i), expected)
        );
    }

    group.throughput(Throughput::Elements(records.len() as u64));
    group.bench_function(BenchmarkId::new("rating_batch", &case), |b| {
        b.iter_batched(
            || records.clone(),
            |input| build_rating_batch(1, input, config).expect("batch"),
            BatchSize::LargeInput,
        )
    });
    group.bench_function(BenchmarkId::new("rating_matrix", &case), |b| {
        b.iter(|| build_rating_matrix(&batch).expect("matrix"))
    });
    group.bench_function(BenchmarkId::new("normalization", &case), |b| {
        b.iter(|| normalize_rating_matrix(&matrix, config).expect("normalize"))
    });
    group.bench_function(BenchmarkId::new("liquid_rank", &case), |b| {
        b.iter(|| compute_liquid_rank_contribution(&normalized, previous, config).expect("rank"))
    });
    group.bench_function(BenchmarkId::new("transition_replay", &case), |b| {
        b.iter(|| replay_reputation_transition(previous, &records, 1, config).expect("replay"))
    });
}

// The last tenth of the participants neither give nor receive ratings.
// Compare identical inputs with carry-forward and with explicit missed rounds.
fn bench_inactivity(
    group: &mut BenchmarkGroup<'_, WallTime>,
    previous: &ReputationVector,
    config: &PorConfig,
) -> ReputationVector {
    let n = previous.values.len();
    let active = n - n / 10;
    let records = ratings(active, 4, true, config);
    let events = ReputationPenaltyEvents {
        round: 1,
        equivocations: Vec::new(),
        inactivity: (active..n)
            .map(|i| InactivityPenalty {
                offender: support::node(i),
                missed_rounds: 1,
            })
            .collect(),
    };
    let replay = |penalties| {
        replay_reputation_transition_with_penalties(previous, &records, 1, config, penalties)
            .expect("sparse replay")
    };
    let carried = replay(None);
    let penalized = replay(Some(&events));
    assert_eq!(carried.round, 1);
    assert_eq!(penalized.round, 1);
    assert_eq!(penalized.entries.len(), n);
    assert_eq!(carried.entries[active..], previous.values[active..]);
    assert_eq!(penalized.entries[..active], carried.entries[..active]);
    for (i, entry) in penalized.entries.iter().enumerate().skip(active) {
        assert_eq!(
            entry,
            &ReputationEntry::new(support::node(i), config.initial_reputation * 99 / 100)
        );
    }

    group.throughput(Throughput::Elements(records.len() as u64));
    group.bench_function(BenchmarkId::new("carry_forward_replay", n), |b| {
        b.iter(|| replay(None))
    });
    group.bench_function(BenchmarkId::new("inactivity_replay", n), |b| {
        b.iter(|| replay(Some(&events)))
    });
    ReputationVector {
        round: penalized.round,
        values: penalized.entries,
    }
}

fn bench_state(
    group: &mut BenchmarkGroup<'_, WallTime>,
    previous: &ReputationVector,
    next: &ReputationVector,
) {
    let n = previous.values.len();
    let validators: Vec<_> = (0..n).map(support::node).collect();
    let mut state = ReputationState::new(0);
    state
        .apply_reputation_vector(previous.clone())
        .expect("seed");
    state.eject_validator(&validators[0]).expect("eject");
    let update = |mut state: ReputationState, vector| {
        state.apply_reputation_vector(vector).expect("apply vector");
        state
    };
    let updated = update(state.clone(), next.clone());
    assert_eq!(updated.round(), 1);
    assert!(updated.is_ejected(&validators[0]));
    let entries = &updated.reputation_list().entries;
    assert_eq!(entries[0], ReputationEntry::ejected(validators[0].clone()));
    assert_eq!(entries[1..], next.values[1..]);

    let active = reputation_weights(&updated);
    let authorized = authorized_validator_weights(&updated, &validators).expect("weights");
    assert_eq!(active.len(), n - 1);
    assert!(!active.contains_key(&validators[0]));
    assert_eq!(authorized.len(), n);
    assert_eq!(authorized[&validators[0]], 0);
    for entry in &next.values[1..] {
        assert_eq!(active[&entry.node_id], entry.reputation);
        assert_eq!(authorized[&entry.node_id], entry.reputation);
    }

    group.throughput(Throughput::Elements(n as u64));
    group.bench_function(BenchmarkId::new("apply_reputation_vector", n), |b| {
        b.iter_batched(
            || (state.clone(), next.clone()),
            |(state, vector)| update(state, vector),
            BatchSize::LargeInput,
        )
    });
    group.bench_function(BenchmarkId::new("reputation_weights", n), |b| {
        b.iter(|| reputation_weights(&updated))
    });
    group.bench_function(BenchmarkId::new("authorized_validator_weights", n), |b| {
        b.iter(|| authorized_validator_weights(&updated, &validators).expect("weights"))
    });
}

fn bench_penalties(c: &mut Criterion) {
    let config = PorConfig::default();
    let mut group = c.benchmark_group("por/penalties");
    group.measurement_time(Duration::from_secs(2));
    // At the default 30% threshold the slash is 25%. Just above it the
    // offender loses the full balance. Keep these scalar inputs opaque.
    for (case, weight, retained) in [("base", 30, 150_000_000), ("full", 31, 0)] {
        let slash = || {
            let ratio = compute_slash_penalty(black_box(weight), 100, &config).expect("tier");
            apply_slash_to_reputation(black_box(config.initial_reputation), ratio, &config)
                .expect("slash")
        };
        assert_eq!(slash(), retained);
        group.bench_function(BenchmarkId::new("slash", case), |b| b.iter(slash));
    }
    let decay =
        || apply_inactivity_decay(black_box(config.initial_reputation), &config).expect("decay");
    assert_eq!(decay(), 198_000_000);
    group.bench_function("inactivity_decay", |b| b.iter(decay));
    group.finish();
}

fn bench_reputation(c: &mut Criterion) {
    let config = PorConfig::default();
    let mut group = c.benchmark_group("por");
    group.sample_size(20);
    group.measurement_time(Duration::from_secs(2));
    for n in support::sizes(&[10, 100], &[10, 100, 1_000]) {
        let previous = ReputationVector {
            round: 0,
            values: (0..n)
                .map(|i| ReputationEntry::new(support::node(i), config.initial_reputation))
                .collect(),
        };
        bench_ratings(&mut group, &previous, &config, 4, false);
        bench_ratings(&mut group, &previous, &config, 4, true);
        // Keep all-to-all inputs bounded even when large mode adds 1,000 nodes.
        if n <= 100 {
            bench_ratings(&mut group, &previous, &config, n - 1, true);
        }
        let next = bench_inactivity(&mut group, &previous, &config);
        bench_state(&mut group, &previous, &next);
    }
    group.finish();
}

criterion_group!(benches, bench_reputation, bench_penalties);
criterion_main!(benches);
