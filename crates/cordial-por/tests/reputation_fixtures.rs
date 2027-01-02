//! Capture production stage results and check that they agree with audited replay.
#[path = "support/slashing.rs"]
mod support;

use cordial_miners_core::NodeId;
use cordial_por::*;
use serde_json::{Value, json};
use support::{node, penalty_at};

fn id(key: &NodeId) -> u8 {
    (1..=8).find(|n| node(*n) == *key).unwrap()
}

fn ratings(rows: &[RatingRecord]) -> Value {
    json!(
        rows.iter()
            .map(|r| json!({
                "round": r.round, "rater": id(&r.rater), "recipient": id(&r.recipient),
                "score": r.score, "signature": r.signature
            }))
            .collect::<Vec<_>>()
    )
}

fn values(v: &ReputationVector) -> Value {
    json!(
        v.values
            .iter()
            .map(|e| (id(&e.node_id), e.reputation))
            .collect::<Vec<_>>()
    )
}

fn snapshot(list: &ReputationList) -> Value {
    json!({"round": list.round, "entries": list.entries.iter().map(|e| json!({
        "id": id(&e.node_id), "active": e.reputation,
        "retained": e.retained_reputation, "excluded": e.is_excluded
    })).collect::<Vec<_>>()})
}

fn category(error: &PorError) -> &'static str {
    match error {
        PorError::InvalidRatingRound => "invalid_rating_round",
        PorError::DuplicateRating => "duplicate_rating",
        PorError::SelfRating => "self_rating",
        PorError::RatingAboveMaximum => "rating_above_maximum",
        PorError::RatingBelowMinimum => "rating_below_minimum",
        PorError::MissingRatingSignature => "missing_rating_signature",
        PorError::NormalizationOverflow => "normalization_overflow",
        PorError::MissingRaterReputation => "missing_rater_reputation",
        PorError::LiquidRankOverflow => "liquid_rank_overflow",
        PorError::InvalidTransitionRound => "invalid_transition_round",
        PorError::MissingPreviousReputation => "missing_previous_reputation",
        PorError::MissingContributionEntry => "missing_contribution_entry",
        PorError::ClampOverflow => "clamp_overflow",
        PorError::EmptyAuthorizedValidatorSet => "empty_authorized_validator_set",
        PorError::MissingAuthorizedValidatorReputation(_) => {
            "missing_authorized_validator_reputation"
        }
        PorError::ZeroAuthorizedValidatorWeight => "zero_authorized_validator_weight",
        other => support::slashing_category(other),
    }
}

struct Case {
    name: &'static str,
    round: u64,
    state: ReputationState,
    config: PorConfig,
    ratings: Vec<RatingRecord>,
    events: ReputationPenaltyEvents,
    authorized: Vec<u8>,
}

fn case(name: &'static str, balances: &[u64], rows: &[(u8, u8, u64)]) -> Case {
    let mut state = ReputationState::new(0);
    let authorized: Vec<_> = (1..=balances.len() as u8).collect();
    for (&key, &balance) in authorized.iter().zip(balances) {
        state.set_reputation(node(key), balance);
    }
    Case {
        name,
        round: 1,
        state,
        config: PorConfig::new(1000, 200),
        ratings: rows
            .iter()
            .map(|&(a, b, x)| RatingRecord::new(1, node(a), node(b), x, vec![7]))
            .collect(),
        events: ReputationPenaltyEvents {
            round: 1,
            equivocations: vec![],
            inactivity: vec![],
        },
        authorized,
    }
}

fn stage<T>(
    out: &mut Value,
    key: &str,
    result: Result<T, PorError>,
    project: impl FnOnce(&T) -> Value,
) -> Result<T, PorError> {
    out[key] = match &result {
        Ok(value) => project(value),
        Err(error) => json!(category(error)),
    };
    result
}

fn run(c: &mut Case, out: &mut Value) -> Result<(), PorError> {
    let round = c.round;
    let cfg = &c.config;
    let previous = ReputationVector {
        round: c.state.round(),
        values: c.state.reputation_list().entries.clone(),
    };
    stage(out, "config", cfg.validate(), |_| json!("ok"))?;
    stage(
        out,
        "events",
        penalty_events_commitment(round, Some(&c.events)),
        |_| json!("ok"),
    )?;
    let batch = stage(
        out,
        "batch",
        build_rating_batch(round, c.ratings.clone(), cfg),
        |b| ratings(&b.ratings),
    )?;
    let matrix = stage(out, "matrix", build_rating_matrix(&batch), |m| {
        ratings(&m.ratings)
    })?;
    let normalized = stage(
        out,
        "normalized",
        normalize_rating_matrix(&matrix, cfg),
        |m| {
            json!(
                m.ratings
                    .iter()
                    .map(|r| (id(&r.rater), id(&r.recipient), r.score, r.normalized_score))
                    .collect::<Vec<_>>()
            )
        },
    )?;
    let rank = stage(
        out,
        "rank",
        compute_liquid_rank_contribution(&normalized, &previous, cfg),
        values,
    )?;
    let blended = stage(
        out,
        "blended",
        blend_reputation_transition(&rank, &previous, cfg),
        values,
    )?;
    stage(
        out,
        "clamped",
        clamp_reputation_transition(&blended, &previous, &rank, cfg),
        values,
    )?;
    let candidate = replay_reputation_transition(&previous, &c.ratings, round, cfg).unwrap();
    out["candidate"] = snapshot(&candidate);
    let next = stage(
        out,
        "slashing",
        replay_reputation_transition_with_penalties(
            &previous,
            &c.ratings,
            round,
            cfg,
            Some(&c.events),
        ),
        snapshot,
    )?;
    let context = ReputationBlockContext {
        shard_id: b"root",
        source_finalized_wave: previous.round,
        previous_block: c.state.latest_block(),
    };
    let block =
        build_reputation_block_with_penalties(context, &batch, next.clone(), cfg, Some(&c.events))
            .unwrap();
    c.state
        .apply_reputation_block_with_penalties(
            b"root",
            previous.round,
            &c.ratings,
            block,
            cfg,
            Some(&c.events),
        )
        .unwrap();
    assert_eq!(c.state.reputation_list(), &next);
    let authorized: Vec<_> = c.authorized.iter().copied().map(node).collect();
    stage(
        out,
        "weights",
        authorized_validator_weights(&c.state, &authorized),
        |weights| {
            let mut pairs: Vec<_> = weights.iter().map(|(key, w)| (id(key), *w)).collect();
            pairs.sort_unstable();
            json!(pairs)
        },
    )?;
    Ok(())
}

fn capture(mut c: Case) -> Value {
    let cfg = &c.config;
    let policy = match cfg.missing_entry_policy {
        MissingEntryPolicy::CarryForward => "carry_forward",
        MissingEntryPolicy::Neutral => "neutral",
        MissingEntryPolicy::Reject => "reject",
    };
    let mut fixture = json!({
        "name": c.name, "round": c.round, "previous": snapshot(c.state.reputation_list()),
        "ratings": ratings(&c.ratings), "authorized": c.authorized,
        "config": {"scale": cfg.scale, "initial": cfg.initial_reputation, "alpha": cfg.liquid_rank_alpha,
            "minimum_rating": cfg.minimum_rating, "maximum_rating": cfg.maximum_rating,
            "missing_entry_policy": policy, "threshold": cfg.correlation_threshold,
            "base_penalty": cfg.base_slash_penalty, "gamma": cfg.inactivity_decay_gamma},
        "events": {"round": c.events.round,
            "equivocations": c.events.equivocations.iter().map(|e| json!({
                "id": id(&e.offender), "evidence_length": e.evidence.len(),
                "offense_round": 0, "application_round": c.events.round})).collect::<Vec<_>>(),
            "inactivity": c.events.inactivity.iter().map(|e| json!({
                "id": id(&e.offender), "missed_rounds": e.missed_rounds})).collect::<Vec<_>>()},
        "expected": {}
    });
    if let Err(error) = run(&mut c, &mut fixture["expected"])
        && fixture["expected"].get("weights").is_none()
    {
        let previous = ReputationVector {
            round: c.state.round(),
            values: c.state.reputation_list().entries.clone(),
        };
        let audit = replay_reputation_transition_with_penalties(
            &previous,
            &c.ratings,
            c.round,
            &c.config,
            Some(&c.events),
        )
        .unwrap_err();
        assert_eq!(category(&error), category(&audit), "{}", c.name);
    }
    fixture
}

fn fixtures() -> Vec<Value> {
    let mut sparse = case(
        "sparse_slash",
        &[100, 201, 300, 399],
        &[(3, 5, 77), (2, 3, 900), (1, 3, 100), (1, 5, 77)],
    );
    sparse.events.equivocations.push(penalty_at(1, 0, 1));
    sparse.authorized = vec![5, 3, 1, 3];
    let mut prior = case("prior_exclusion", &[100, 900], &[]);
    prior.events.equivocations.push(penalty_at(1, 0, 1));
    run(&mut prior, &mut json!({})).unwrap();
    prior.events.equivocations.clear();
    prior.round = 2;
    prior.events.round = prior.round;
    prior
        .ratings
        .push(RatingRecord::new(2, node(2), node(1), 800, vec![7]));

    let mut neutral = case("neutral", &[251, 70], &[(1, 3, 7)]);
    neutral.config.missing_entry_policy = MissingEntryPolicy::Neutral;
    let mut missing_old = case(
        "missing_previous",
        &[40, 50],
        &[(1, 2, 1), (2, 1, 1), (1, 3, 1)],
    );
    missing_old.config.missing_entry_policy = MissingEntryPolicy::Reject;
    let mut unrated = case("missing_contribution", &[40, 50], &[(1, 2, 1)]);
    unrated.config.missing_entry_policy = MissingEntryPolicy::Reject;
    // Blend 6.5 down to 6, then round 36 / floor(sqrt(72)) = 4.5 up to 5.
    let mut rounding = case("rounding", &[6, 7], &[(1, 2, 1), (2, 1, 1)]);
    rounding.config = PorConfig::new(6, 0);
    rounding.config.liquid_rank_alpha = 3;
    rounding.config.missing_entry_policy = MissingEntryPolicy::Reject;
    let mut unsigned = case("unsigned", &[1, 2], &[(1, 2, 1)]);
    unsigned.ratings[0].signature.clear();
    let mut below = case("below_minimum", &[1, 2], &[(1, 2, 0)]);
    below.config.minimum_rating = 1;
    let mut alpha = case("invalid_alpha", &[1], &[]);
    alpha.config.liquid_rank_alpha = 1001;
    let mut invalid = case("zero_scale", &[1], &[]);
    invalid.config = PorConfig::new(0, 0);
    let mut wrong = case("wrong_round", &[1, 2], &[(1, 2, 1)]);
    wrong.ratings[0].round = 2;
    let mut skipped = case("skipped_round", &[1], &[]);
    skipped.round = 2;
    skipped.events.round = skipped.round;
    let mut inactive = case("inactive_rater", &[1, 2], &[(1, 2, 1)]);
    inactive.events.inactivity.push(InactivityPenalty {
        offender: node(1),
        missed_rounds: 1,
    });
    let mut unknown = case("unknown_authorized", &[1], &[]);
    unknown.authorized = vec![2];
    let mut empty = case("empty_authorized", &[1], &[]);
    empty.authorized.clear();

    let max = u64::MAX;
    // Commitment errors precede both batch rejection and Liquid Rank overflow.
    let mut wrong_event_round = case("events_before_batch", &[1], &[(1, 1, 1)]);
    wrong_event_round.events.round = 2;
    let mut duplicate_inactivity = case("events_before_rank", &[max, 1], &[(1, 3, 1), (2, 3, 1)]);
    duplicate_inactivity.events.inactivity = vec![
        InactivityPenalty {
            offender: node(1),
            missed_rounds: 1,
        };
        2
    ];
    let mut slash_overflow = case("arithmetic_overflow", &[max; 4], &[]);
    slash_overflow.events.equivocations = vec![penalty_at(1, 0, 1), penalty_at(2, 0, 1)];
    let mut cases = vec![
        slash_overflow,
        case("normalization_overflow", &[1, 2], &[(1, 3, 0), (2, 3, max)]),
        case("sum_overflow", &[max, max], &[(1, 3, 1), (2, 3, 1)]),
        case("clamp_overflow", &[max, max], &[(1, 2, 1)]),
    ];
    for c in &mut cases {
        c.config = PorConfig::new(max, 0);
    }
    cases.extend([
        sparse,
        prior,
        neutral,
        missing_old,
        unrated,
        rounding,
        unsigned,
        below,
        alpha,
        case("above_maximum", &[1, 2], &[(1, 2, 1001)]),
        case("self_rating", &[1], &[(1, 1, 1)]),
        invalid,
        wrong,
        skipped,
        wrong_event_round,
        duplicate_inactivity,
        inactive,
        unknown,
        empty,
        case("rank_out_of_range", &[max, 1], &[(1, 3, 1), (2, 3, 1)]),
        // Two half units must contribute one, even though each would floor to zero.
        case(
            "sum_before_division",
            &[1, 1, 0, 10],
            &[(1, 4, 0), (2, 4, 0), (3, 4, 1000)],
        ),
        case("zero_contribution", &[0, 300], &[(1, 2, 500)]),
        case("zero_weight", &[0], &[]),
        case("duplicate", &[1, 2], &[(1, 2, 1), (1, 2, 2)]),
        case("unknown_rater", &[1], &[(2, 1, 1)]),
        case("carry_above_scale", &[max], &[]),
    ]);
    cases.sort_by_key(|c| c.name);
    cases.into_iter().map(capture).collect()
}

#[test]
fn canonical_reputation_fixtures() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../lean/reputation/fixtures.v1.json");
    // One fixture per line keeps independent stage changes easy to locate.
    let rows = fixtures()
        .into_iter()
        .map(|f| f.to_string())
        .collect::<Vec<_>>()
        .join(",\n");
    let bytes = format!("{{\"schema_version\":1,\"fixtures\":[\n{rows}\n]}}\n");
    if std::env::var("POR_REGENERATE_REPUTATION").as_deref() == Ok("1") {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &bytes).unwrap();
    }
    assert_eq!(std::fs::read_to_string(path).unwrap(), bytes);
}
