//! Benchmark: proposer dissemination and predecessor selection
//!
//! Measures performance of block proposal construction:
//!
//! * **`select_predecessors`** — collecting honest tips across 4, 20, and 100
//!   bonded validators under `Compatibility` vs `Strict` modes.
//! * **`build_block_candidate`** — block-content assembly including payload
//!   ownership and predecessor selection; excludes signing and content hashing.

use cordial_miners_core::bench_support as support;

use std::collections::{HashMap, HashSet};

use cordial_miners_core::Block;
use cordial_miners_core::blocklace::Blocklace;
use cordial_miners_core::consensus::dissemination::{
    PredecessorSelectionMode, build_block_candidate_with_mode, select_predecessors_with_mode,
};
use cordial_miners_core::crypto::CryptoVerifier;
use cordial_miners_core::types::{BlockContent, BlockIdentity, NodeId};

use std::time::Duration;

use criterion::{BenchmarkId, Criterion, criterion_group, criterion_main};

// ── helpers ───────────────────────────────────────────────────────────────────

struct MockVerifier;

impl CryptoVerifier for MockVerifier {
    type Error = String;

    fn verify_block(
        &self,
        _content: &BlockContent,
        _sig: &[u8],
        _creator: &NodeId,
    ) -> Result<(), Self::Error> {
        Ok(())
    }
}

fn node(id: u16) -> NodeId {
    NodeId(id.to_le_bytes().to_vec())
}

fn make_id(creator: &NodeId, tag: u64) -> BlockIdentity {
    let mut hash = [0u8; 32];
    hash[0..8].copy_from_slice(&tag.to_le_bytes());
    if creator.0.len() >= 2 {
        hash[8] = creator.0[0];
        hash[9] = creator.0[1];
    }
    BlockIdentity {
        content_hash: hash,
        creator: creator.clone(),
        signature: tag.to_le_bytes().to_vec(),
    }
}

fn make_block(creator: &NodeId, tag: u64, predecessors: HashSet<BlockIdentity>) -> Block {
    Block {
        identity: make_id(creator, tag),
        content: BlockContent {
            payload: tag.to_le_bytes().to_vec(),
            predecessors,
        },
    }
}

fn build_dag_with_validator_count(
    num_validators: usize,
    rounds: usize,
) -> (Blocklace, HashMap<NodeId, u64>) {
    let validators: Vec<NodeId> = (0..num_validators as u16).map(node).collect();
    let bonds: HashMap<NodeId, u64> = validators.iter().map(|v| (v.clone(), 100)).collect();
    let mut blocklace = Blocklace::new();
    let mut prev_round: Vec<Block> = Vec::new();
    let mut tag: u64 = 1;

    for _ in 0..rounds {
        let preds: HashSet<BlockIdentity> = prev_round.iter().map(|b| b.identity.clone()).collect();
        let mut this_round = Vec::new();
        for v in &validators {
            let block = make_block(v, tag, preds.clone());
            tag += 1;
            blocklace
                .insert(block.clone(), &MockVerifier)
                .expect("block insert");
            this_round.push(block);
        }
        prev_round = this_round;
    }

    (blocklace, bonds)
}

// ── benchmarks ────────────────────────────────────────────────────────────────

fn bench_select_predecessors(c: &mut Criterion) {
    let validator_counts = support::sizes(&[4, 20, 100], &[4, 20, 100]);
    const ROUNDS: usize = 5;

    let group_id = "proposer_selection/select_predecessors";
    let mut group = c.benchmark_group(group_id);
    cordial_miners_core::configure_benchmark_group!(
        &mut group,
        group_id,
        serde_json::json!({"validator_counts": validator_counts, "rounds": ROUNDS}),
        Some(20),
        None,
        Some(Duration::from_secs(2)),
    );

    for v in validator_counts {
        let (blocklace, bonds) = build_dag_with_validator_count(v, ROUNDS);
        assert_eq!(blocklace.dom().len(), v * ROUNDS);
        let compat = select_predecessors_with_mode(
            &blocklace,
            &bonds,
            PredecessorSelectionMode::Compatibility,
        );
        let strict =
            select_predecessors_with_mode(&blocklace, &bonds, PredecessorSelectionMode::Strict);
        assert_eq!(compat.len(), v);
        assert_eq!(compat, strict);
        assert!(compat.iter().all(|id| blocklace.get(id).is_some()));

        for mode in ["compat", "strict"] {
            let function_id = format!("{mode}_validators_{v}");
            cordial_miners_core::record_benchmark_workload!(
                group_id,
                &function_id,
                Some(""),
                serde_json::json!({
                    "validators": v,
                    "rounds": ROUNDS,
                    "bond_per_validator": 100,
                    "selection_mode": mode,
                }),
                "Iter",
                Some(20),
                None,
                Some(Duration::from_secs(2)),
            );
        }
        group.bench_with_input(
            BenchmarkId::new(format!("compat_validators_{v}"), ""),
            &(),
            |b, _| {
                b.iter(|| {
                    select_predecessors_with_mode(
                        &blocklace,
                        &bonds,
                        PredecessorSelectionMode::Compatibility,
                    )
                });
            },
        );

        group.bench_with_input(
            BenchmarkId::new(format!("strict_validators_{v}"), ""),
            &(),
            |b, _| {
                b.iter(|| {
                    select_predecessors_with_mode(
                        &blocklace,
                        &bonds,
                        PredecessorSelectionMode::Strict,
                    )
                });
            },
        );
    }
    group.finish();
}

fn bench_build_block_candidate(c: &mut Criterion) {
    let validator_counts = support::sizes(&[4, 20, 100], &[4, 20, 100]);
    const ROUNDS: usize = 5;

    let payload_bytes = 256;
    let group_id = "proposer_selection/build_block_candidate";
    let mut group = c.benchmark_group(group_id);
    cordial_miners_core::configure_benchmark_group!(
        &mut group,
        group_id,
        serde_json::json!({
            "validator_counts": validator_counts,
            "rounds": ROUNDS,
            "payload_bytes": payload_bytes,
        }),
        Some(20),
        None,
        Some(Duration::from_secs(2)),
    );

    for v in validator_counts {
        let (blocklace, bonds) = build_dag_with_validator_count(v, ROUNDS);
        assert_eq!(blocklace.dom().len(), v * ROUNDS);
        let compat = select_predecessors_with_mode(
            &blocklace,
            &bonds,
            PredecessorSelectionMode::Compatibility,
        );
        let strict =
            select_predecessors_with_mode(&blocklace, &bonds, PredecessorSelectionMode::Strict);
        assert_eq!(compat.len(), v);
        assert_eq!(compat, strict);
        assert!(compat.iter().all(|id| blocklace.get(id).is_some()));
        let payload = vec![0xAB; payload_bytes];
        let candidate = build_block_candidate_with_mode(
            &blocklace,
            &bonds,
            payload.clone(),
            PredecessorSelectionMode::Compatibility,
        )
        .expect("candidate");
        assert_eq!(candidate.payload, payload);
        assert_eq!(candidate.predecessors.len(), v);

        let function_id = format!("validators_{v}");
        cordial_miners_core::record_benchmark_workload!(
            group_id,
            &function_id,
            Some(""),
            serde_json::json!({
                "validators": v,
                "rounds": ROUNDS,
                "bond_per_validator": 100,
                "payload_bytes": payload.len(),
                "selection_mode": "Compatibility",
            }),
            "Iter",
            Some(20),
            None,
            Some(Duration::from_secs(2)),
        );
        group.bench_with_input(
            BenchmarkId::new(format!("validators_{v}"), ""),
            &(),
            |b, _| {
                b.iter(|| {
                    build_block_candidate_with_mode(
                        &blocklace,
                        &bonds,
                        payload.clone(),
                        PredecessorSelectionMode::Compatibility,
                    )
                    .expect("candidate")
                });
            },
        );
    }
    group.finish();
}

criterion_group!(
    benches,
    bench_select_predecessors,
    bench_build_block_candidate,
);
criterion_main!(benches);
