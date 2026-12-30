//! Canonical consensus trace fixture generator.
//!
//! Runs five canonical scenarios and writes their JSON traces to the
//! `lean/traces/` directory:
//!
//! | File                          | Scenario                                     |
//! |-------------------------------|----------------------------------------------|
//! | `normal.json`                 | 7-node happy-path consensus                  |
//! | `equivocation.json`           | A non-leader equivocates; finality stays safe|
//! | `low_stake.json`              | Weighted quorum rejects insufficient stake  |
//! | `delayed_equivocation.json`   | Three-run prefix growth after fork discovery|
//! | `visible_equivocation.json`   | Every leader sees both fork branches         |
//!
//! Run with:
//! ```sh
//! cargo test --features trace --test generate_trace_fixtures \
//!   generate_all_fixtures -- --nocapture
//! ```
//!
//! The tests set `CORDIAL_TRACE_FILE` before exercising the consensus
//! functions so the feature-gated `trace::emit` calls land in the right file.

#![cfg(feature = "trace")]

use cordial_miners_core::blocklace::Blocklace;
use cordial_miners_core::consensus::cordiality::all_equivocations_for_observer;
use cordial_miners_core::consensus::ordering::weighted_tau;
use cordial_miners_core::consensus::validation::{ValidationConfig, validate_block};
use cordial_miners_core::crypto::CryptoVerifier;
use cordial_miners_core::trace::TraceEvent;
use cordial_miners_core::{Block, BlockContent, BlockIdentity, NodeId};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

// ─────────────────────────────────────────────────────────────────────────────
// Test helpers
// ─────────────────────────────────────────────────────────────────────────────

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

/// Unique 1-byte node id shorthand.
fn node(id: u8) -> NodeId {
    NodeId(vec![id])
}

/// Construct a deterministic mock block.
fn make_block(creator_id: u8, seq: u8, predecessors: HashSet<BlockIdentity>) -> Block {
    let mut content_hash = [0u8; 32];
    content_hash[0] = creator_id;
    content_hash[1] = seq;

    Block {
        identity: BlockIdentity {
            content_hash,
            creator: node(creator_id),
            signature: vec![],
        },
        content: BlockContent {
            payload: vec![creator_id, seq],
            predecessors,
        },
    }
}

fn insert(blocklace: &mut Blocklace, block: &Block) {
    blocklace
        .insert(block.clone(), &MockVerifier)
        .expect("insert failed");
}

/// Return the path for a trace fixture, creating parent dirs as needed.
fn fixture_path(name: &str) -> PathBuf {
    let dir = std::env::var_os("CORDIAL_TRACE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .parent() // crates/
                .unwrap()
                .parent() // workspace root
                .unwrap()
                .join("lean")
                .join("traces")
        });
    std::fs::create_dir_all(&dir).expect("failed to create traces/ dir");
    dir.join(name)
}

#[derive(Serialize)]
struct WeightEntry {
    node_id: String,
    weight: u64,
}

#[derive(Serialize)]
struct LeaderEntry {
    wave: u64,
    node_id: String,
}

#[derive(Serialize)]
struct ReplayConfig {
    hash_algorithm: &'static str,
    weight_table_hash: String,
    wavelength: u64,
    validators: Vec<WeightEntry>,
    leaders: Vec<LeaderEntry>,
}

fn prepare_fixture_with_leaders(
    name: &str,
    bonds: &HashMap<NodeId, u64>,
    wavelength: u64,
    leader_fn: fn(u64) -> Option<NodeId>,
) -> PathBuf {
    let path = fixture_path(name);
    std::fs::write(&path, "").expect("failed to truncate trace fixture");
    let mut validators: Vec<_> = bonds
        .iter()
        .map(|(node, weight)| WeightEntry {
            node_id: cordial_miners_core::trace::hex(&node.0),
            weight: *weight,
        })
        .collect();
    validators.sort_by(|left, right| left.node_id.cmp(&right.node_id));
    let leaders = (0..8)
        .filter_map(|wave| {
            leader_fn(wave).map(|node| LeaderEntry {
                wave,
                node_id: cordial_miners_core::trace::hex(&node.0),
            })
        })
        .collect();
    let config = ReplayConfig {
        hash_algorithm: "fnv1a64-v1",
        weight_table_hash: cordial_miners_core::trace::weight_table_hash(bonds),
        wavelength,
        validators,
        leaders,
    };
    let weights_path = path.with_extension("weights.json");
    std::fs::write(weights_path, serde_json::to_vec_pretty(&config).unwrap())
        .expect("failed to write replay config");
    path
}

fn prepare_fixture(name: &str, bonds: &HashMap<NodeId, u64>, wavelength: u64) -> PathBuf {
    prepare_fixture_with_leaders(name, bonds, wavelength, leader)
}

fn read_trace_events(name: &str) -> Vec<TraceEvent> {
    std::fs::read_to_string(fixture_path(name))
        .expect("read generated trace")
        .lines()
        .map(|line| serde_json::from_str(line).expect("generated trace event is valid JSON"))
        .collect()
}

// ─────────────────────────────────────────────────────────────────────────────
// Leader selection
// ─────────────────────────────────────────────────────────────────────────────

/// Leader selection: node (wave % 7) + 1 for a 7-node committee.
fn leader(wave: u64) -> Option<NodeId> {
    Some(node(((wave % 7) + 1) as u8))
}

/// Leader selection: node (wave % 4) + 1 for a 4-node committee.
fn leader_4(wave: u64) -> Option<NodeId> {
    Some(node(((wave % 4) + 1) as u8))
}

/// Delayed-fork scenario leader selection skips equivocating node 4.
fn leader_3(wave: u64) -> Option<NodeId> {
    Some(node(((wave % 3) + 1) as u8))
}

/// Leader selection for `visible_equivocation`: no leader for wave 0,
/// otherwise node (wave % 4) + 1.
fn leader_4_no_wave0(wave: u64) -> Option<NodeId> {
    if wave == 0 { None } else { leader_4(wave) }
}

// ─────────────────────────────────────────────────────────────────────────────
// Scenario 1: normal 7-node consensus
// ─────────────────────────────────────────────────────────────────────────────

/// Build a 7-node, one-wave happy-path blocklace.
///
/// Parameters: n=7, f=2, wavelength=3.
/// - Wave 0: rounds 0, 1, 2  (leader = node 1, at round 0)
///
/// Topology: each round's blocks reference ALL blocks from the previous
/// round (fully-connected cross-round DAG). This guarantees every block
/// at round r observes the leader at round 0 and can approve it without
/// any equivocation conflict.
fn build_normal_blocklace_with_rounds(rounds: u8) -> (Blocklace, HashMap<NodeId, u64>) {
    let mut b = Blocklace::new();
    let bonds: HashMap<NodeId, u64> = (1u8..=7).map(|i| (node(i), 100u64)).collect();

    let mut prev_ids: HashSet<BlockIdentity> = HashSet::new();

    for round in 0u8..rounds {
        let round_blocks: Vec<Block> = (1u8..=7)
            .map(|creator| make_block(creator, round * 10 + creator, prev_ids.clone()))
            .collect();
        for blk in &round_blocks {
            insert(&mut b, blk);
        }
        prev_ids = round_blocks
            .iter()
            .map(|blk| blk.identity.clone())
            .collect();
    }

    (b, bonds)
}

fn build_normal_blocklace() -> (Blocklace, HashMap<NodeId, u64>) {
    // Three rounds are sufficient for approval, ratification, and
    // super-ratification of the wave-0 leader.
    build_normal_blocklace_with_rounds(3)
}

fn build_benchmark_blocklace() -> (Blocklace, HashMap<NodeId, u64>) {
    let mut blocklace = Blocklace::new();
    let bonds: HashMap<NodeId, u64> = (1u8..=7).map(|i| (node(i), 100u64)).collect();
    let mut previous = HashSet::new();
    // Use one block per round so the benchmark measures replay growth without
    // turning the fully-connected fixture into a combinatorial DAG workload.
    for round in 0u8..15u8 {
        let creator = (round % 7) + 1;
        let block = make_block(creator, round * 10 + creator, previous.clone());
        insert(&mut blocklace, &block);
        previous = [block.identity].into_iter().collect();
    }
    (blocklace, bonds)
}

// ─────────────────────────────────────────────────────────────────────────────
// Scenario 2: equivocation
// ─────────────────────────────────────────────────────────────────────────────

/// Build a blocklace where non-leader node 7 equivocates at round 0 while
/// the other six validators still safely finalize node 1's wave-0 leader.
fn build_equivocation_blocklace() -> (Blocklace, HashMap<NodeId, u64>) {
    let mut b = Blocklace::new();
    let bonds: HashMap<NodeId, u64> = (1u8..=7).map(|i| (node(i), 100u64)).collect();
    let e1a = make_block(7, 7, HashSet::new());
    let e1b = make_block(7, 8, HashSet::new());
    let r0_others: Vec<Block> = (1u8..=6).map(|id| make_block(id, id, HashSet::new())).collect();
    insert(&mut b, &e1a);
    insert(&mut b, &e1b);
    for blk in &r0_others {
        insert(&mut b, blk);
    }

    let config = ValidationConfig {
        check_content_hash: false,
        check_signature: false,
        ..ValidationConfig::default()
    };
    let _res = validate_block(&r0_others[0], &b, &bonds, &config);

    let mut r0_all: HashSet<BlockIdentity> = [e1a.identity, e1b.identity].into();
    for blk in &r0_others { r0_all.insert(blk.identity.clone()); }
    let r1: Vec<Block> = (1u8..=6).map(|id| make_block(id, id + 10, r0_all.clone())).collect();
    for blk in &r1 {
        insert(&mut b, blk);
    }
    let r1_ids: HashSet<BlockIdentity> = r1.iter().map(|block| block.identity.clone()).collect();
    let r2: Vec<Block> = (1u8..=6).map(|id| make_block(id, id + 20, r1_ids.clone())).collect();
    for blk in &r2 {
        insert(&mut b, blk);
    }
    (b, bonds)
}

fn insert_honest_round(
    blocklace: &mut Blocklace,
    creators: std::ops::RangeInclusive<u8>,
    round: u8,
    parents: &HashSet<BlockIdentity>,
) -> Vec<Block> {
    let round_blocks: Vec<Block> = creators
        .map(|id| make_block(id, round * 10 + id, parents.clone()))
        .collect();
    for blk in &round_blocks {
        insert(blocklace, blk);
    }
    round_blocks
}

// ─────────────────────────────────────────────────────────────────────────────
// Scenario 3: low-stake ratifier (weighted mode)
// ─────────────────────────────────────────────────────────────────────────────

/// Build a 7-node blocklace in which the participating validators carry only
/// about one third of the stake.  This is the weighted-finality rejection
/// scenario used by the replay; count-based finality is not part of it.
fn build_low_stake_blocklace() -> (Blocklace, HashMap<NodeId, u64>) {
    let mut b = Blocklace::new();
    // Nodes 1–3 carry almost all stake; nodes 4–7 have one unit each.
    let bonds: HashMap<NodeId, u64> = (1u8..=3)
        .map(|i| (node(i), 1000u64))
        .chain((4u8..=7).map(|i| (node(i), 1u64)))
        .collect();

    let r0: Vec<Block> = (1u8..=7)
        .map(|id| make_block(id, id, HashSet::new()))
        .collect();
    for block in &r0 {
        insert(&mut b, block);
    }

    // Five validators participate, but only node 1 among the high-stake
    // validators does: support=1004 of total=3004.
    let voters = [1u8, 4, 5, 6, 7];
    let r0_ids: HashSet<BlockIdentity> = r0.iter().map(|block| block.identity.clone()).collect();
    let r1: Vec<Block> = voters
        .iter()
        .map(|id| make_block(*id, *id + 10, r0_ids.clone()))
        .collect();
    for block in &r1 {
        insert(&mut b, block);
    }
    let r1_ids: HashSet<BlockIdentity> = r1.iter().map(|block| block.identity.clone()).collect();
    let r2: Vec<Block> = voters
        .iter()
        .map(|id| make_block(*id, *id + 20, r1_ids.clone()))
        .collect();
    for block in &r2 {
        insert(&mut b, block);
    }

    (b, bonds)
}

/// Four of seven equally weighted validators participate through four rounds.
/// A simple majority accepts both ratification levels, while the protocol's
/// strict two-thirds rule rejects them. This fixture is generated only by the
/// deliberately mutated Rust build.
#[cfg(cordial_trace_threshold_mutation)]
fn build_weakened_threshold_blocklace() -> (Blocklace, HashMap<NodeId, u64>) {
    let mut b = Blocklace::new();
    let bonds: HashMap<NodeId, u64> = (1u8..=7).map(|id| (node(id), 100u64)).collect();
    let voters = [1u8, 2, 3, 4];

    let leader_block = make_block(1, 1, HashSet::new());
    insert(&mut b, &leader_block);
    let mut previous: HashSet<BlockIdentity> = [leader_block.identity].into();

    for round in 1u8..=3 {
        let blocks: Vec<Block> = voters
            .iter()
            .map(|creator| make_block(*creator, round * 10 + *creator, previous.clone()))
            .collect();
        for block in &blocks {
            insert(&mut b, block);
        }
        previous = blocks.iter().map(|block| block.identity.clone()).collect();
    }

    (b, bonds)
}

// ─────────────────────────────────────────────────────────────────────────────
// Test entry points
// ─────────────────────────────────────────────────────────────────────────────

fn generate_normal_fixture() {
    let bonds: HashMap<NodeId, u64> = (1u8..=7).map(|i| (node(i), 100u64)).collect();
    let path = prepare_fixture("normal.json", &bonds, 3);
    // SAFETY: tests are single-threaded here; set_var is safe in this context.
    unsafe {
        std::env::set_var("CORDIAL_TRACE_FILE", path.to_str().unwrap());
    }
    let (blocklace, _) = build_normal_blocklace();

    let wavelength = 3;

    // weighted_tau exercises finality, certificates, approvals, ordering, and
    // output from actual consensus functions.
    let output = weighted_tau(&blocklace, wavelength, &bonds, leader).unwrap_or_default();

    println!("[normal] trace written to {}", path.display());
    println!(
        "[normal] final leader: {:?}",
        output
            .first()
            .map(|id| cordial_miners_core::trace::hex(&id.content_hash))
    );
    println!("[normal] output prefix length: {}", output.len());

    assert!(
        !output.is_empty(),
        "Expected finalized output in the normal scenario"
    );
}

fn generate_equivocation_fixture() {
    let bonds: HashMap<NodeId, u64> = (1u8..=7).map(|i| (node(i), 100u64)).collect();
    let path = prepare_fixture("equivocation.json", &bonds, 3);
    // SAFETY: single-threaded test context.
    unsafe {
        std::env::set_var("CORDIAL_TRACE_FILE", path.to_str().unwrap());
    }
    let (blocklace, _) = build_equivocation_blocklace();
    let equivocations = all_equivocations_for_observer(&blocklace, &node(1));
    use cordial_miners_core::consensus::finality::latest_weighted_final_leader;
    let final_leader = latest_weighted_final_leader(&blocklace, 3, &bonds, leader);

    println!("[equivocation] trace written to {}", path.display());
    println!("[equivocation] detected {} equivocation(s)", equivocations.len());
    assert!(
        equivocations.iter().any(|e| e.creator == node(7)),
        "Expected node 7 to be detected as an equivocator"
    );
    assert_eq!(equivocations[0].round, 0, "Equivocation should be at round 0");
    assert_eq!(
        final_leader.as_ref().map(|id| id.creator.clone()),
        Some(node(1)),
        "Equivocation must not prevent the unique honest leader from finalizing"
    );
}

fn generate_low_stake_fixture() {
    let bonds: HashMap<NodeId, u64> = (1u8..=3)
        .map(|i| (node(i), 1000u64))
        .chain((4u8..=7).map(|i| (node(i), 1u64)))
        .collect();
    let path = prepare_fixture("low_stake.json", &bonds, 3);
    // SAFETY: single-threaded test context.
    unsafe {
        std::env::set_var("CORDIAL_TRACE_FILE", path.to_str().unwrap());
    }
    let (blocklace, _) = build_low_stake_blocklace();

    let wavelength = 3;

    // Exercise the weighted finality path — emits ComputeFinality events.
    use cordial_miners_core::consensus::finality::latest_weighted_final_leader;
    let final_leader = latest_weighted_final_leader(&blocklace, wavelength, &bonds, leader);

    println!("[low_stake] trace written to {}", path.display());
    println!(
        "[low_stake] weighted final leader: {}",
        final_leader
            .as_ref()
            .map(|id| cordial_miners_core::trace::hex(&id.content_hash))
            .unwrap_or_else(|| "none".into())
    );

    assert!(
        final_leader.is_none(),
        "Insufficient stake must not satisfy weighted finality"
    );
}

fn insert_full_honest_round(
    blocklace: &mut Blocklace,
    round: u8,
    parents: &HashSet<BlockIdentity>,
) -> HashSet<BlockIdentity> {
    insert_honest_round(blocklace, 1..=3, round, parents)
        .into_iter()
        .map(|blk| blk.identity)
        .collect()
}

fn generate_delayed_equivocation_fixture() {
    let bonds: HashMap<NodeId, u64> = (1u8..=4).map(|i| (node(i), 100u64)).collect();
    let path = prepare_fixture_with_leaders("delayed_equivocation.json", &bonds, 3, leader_3);
    // SAFETY: single-threaded test context.
    unsafe {
        std::env::set_var("CORDIAL_TRACE_FILE", path.to_str().unwrap());
    }

    let mut blocklace = Blocklace::new();
    let block_a = make_block(4, 4, HashSet::new());
    let block_b = make_block(4, 5, HashSet::new());

    // Round 0: blocks by 01, 02, 03, plus A. B does not exist yet.
    let mut prev_ids = insert_full_honest_round(&mut blocklace, 0, &HashSet::new());
    insert(&mut blocklace, &block_a);
    prev_ids.insert(block_a.identity.clone());

    // Full rounds 1 to 5.
    for round in 1u8..=5u8 {
        prev_ids = insert_full_honest_round(&mut blocklace, round, &prev_ids);
    }

    let run1 = weighted_tau(&blocklace, 3, &bonds, leader_3).unwrap_or_default();

    // Insert B, then round 6 sees all round-5 blocks plus B, followed by full rounds 7 and 8.
    insert(&mut blocklace, &block_b);
    prev_ids.insert(block_b.identity.clone());
    for round in 6u8..=8u8 {
        prev_ids = insert_full_honest_round(&mut blocklace, round, &prev_ids);
    }

    let equivocations = all_equivocations_for_observer(&blocklace, &node(1));
    let run2 = weighted_tau(&blocklace, 3, &bonds, leader_3).unwrap_or_default();

    // A third successive leader extends the already published run 2 prefix.
    for round in 9u8..=11u8 {
        prev_ids = insert_full_honest_round(&mut blocklace, round, &prev_ids);
    }
    let run3 = weighted_tau(&blocklace, 3, &bonds, leader_3).unwrap_or_default();

    println!("[delayed_equivocation] trace written to {}", path.display());
    println!(
        "[delayed_equivocation] run1 len={}, run2 len={}, run3 len={}, equivocations={}",
        run1.len(),
        run2.len(),
        run3.len(),
        equivocations.len()
    );

    let events = read_trace_events("delayed_equivocation.json");
    let run_events: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            TraceEvent::RunTauOrder(ev) => Some(ev),
            _ => None,
        })
        .collect();
    assert_eq!(run_events.len(), 3, "Expected 3 RunTauOrder events");
    let expected_r3_leader =
        cordial_miners_core::trace::hex(&make_block(2, 32, HashSet::new()).identity.content_hash);
    let expected_r6_leader =
        cordial_miners_core::trace::hex(&make_block(3, 63, HashSet::new()).identity.content_hash);
    let expected_r9_leader =
        cordial_miners_core::trace::hex(&make_block(1, 91, HashSet::new()).identity.content_hash);
    assert_eq!(
        run_events[0].latest_leader_hash, expected_r3_leader,
        "Run 1 latest leader should be 02 at round 3"
    );
    assert_eq!(
        run_events[1].latest_leader_hash, expected_r6_leader,
        "Run 2 latest leader should be 03 at round 6"
    );
    assert_eq!(
        run_events[2].latest_leader_hash, expected_r9_leader,
        "Run 3 latest leader should be 01 at round 9"
    );

    assert_eq!(run1.len(), 11, "Run 1 output length should be 11");
    assert!(run1.contains(&block_a.identity), "Run 1 should contain A");
    assert!(
        !run1.contains(&block_b.identity),
        "Run 1 should not contain B"
    );

    assert_eq!(run2.len(), 20, "Run 2 output length should be 20");
    assert!(run3.len() > run2.len(), "Run 3 must strictly extend Run 2");
    assert!(run3.contains(&block_a.identity), "Run 3 should preserve A");
    assert!(!run3.contains(&block_b.identity), "Run 3 should exclude B");
    assert_eq!(
        &run3[..run2.len()],
        run2.as_slice(),
        "Run 3 must preserve Run 2 as an exact prefix"
    );
    assert!(run2.contains(&block_a.identity), "Run 2 should contain A");
    assert!(
        !run2.contains(&block_b.identity),
        "Run 2 should not contain B"
    );

    assert_eq!(
        &run2[..run1.len()],
        run1.as_slice(),
        "Run 2 must preserve Run 1 as an exact prefix"
    );
}

fn generate_visible_equivocation_fixture() {
    let bonds: HashMap<NodeId, u64> = (1u8..=4).map(|i| (node(i), 100u64)).collect();
    let path =
        prepare_fixture_with_leaders("visible_equivocation.json", &bonds, 3, leader_4_no_wave0);
    // SAFETY: single-threaded test context.
    unsafe {
        std::env::set_var("CORDIAL_TRACE_FILE", path.to_str().unwrap());
    }

    let mut blocklace = Blocklace::new();
    let block_a = make_block(4, 4, HashSet::new());
    let block_b = make_block(4, 5, HashSet::new());

    // Round 0: blocks by 01, 02, 03, plus A and B.
    let mut prev_ids = insert_full_honest_round(&mut blocklace, 0, &HashSet::new());
    insert(&mut blocklace, &block_a);
    insert(&mut blocklace, &block_b);
    prev_ids.insert(block_a.identity.clone());
    prev_ids.insert(block_b.identity.clone());

    // Full rounds 1 to 5 (round 1 sees both A and B).
    for round in 1u8..=5u8 {
        prev_ids = insert_full_honest_round(&mut blocklace, round, &prev_ids);
    }

    let equivocations = all_equivocations_for_observer(&blocklace, &node(1));
    let output = weighted_tau(&blocklace, 3, &bonds, leader_4_no_wave0).unwrap_or_default();

    println!("[visible_equivocation] trace written to {}", path.display());
    println!(
        "[visible_equivocation] output len={}, equivocations={}",
        output.len(),
        equivocations.len()
    );

    let events = read_trace_events("visible_equivocation.json");
    let run_events: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            TraceEvent::RunTauOrder(ev) => Some(ev),
            _ => None,
        })
        .collect();
    assert_eq!(run_events.len(), 1, "Expected 1 RunTauOrder event");
    let expected_r3_leader =
        cordial_miners_core::trace::hex(&make_block(2, 32, HashSet::new()).identity.content_hash);
    assert_eq!(
        run_events[0].latest_leader_hash, expected_r3_leader,
        "Latest leader should be 02 at round 3"
    );

    assert_eq!(output.len(), 10, "Output length should be 10");
    assert!(
        !output.contains(&block_a.identity),
        "Output should not contain A"
    );
    assert!(
        !output.contains(&block_b.identity),
        "Output should not contain B"
    );
}

/// Convenience test that generates all five canonical fixtures in one run.
#[test]
fn generate_all_fixtures() {
    // SAFETY: this target's canonical generator runs on one test thread.
    // Every runtime emission must succeed, not merely enough to satisfy the
    // fixture's event-count assertions.
    unsafe { std::env::set_var("CORDIAL_TRACE_STRICT", "1") };
    generate_normal_fixture();
    generate_equivocation_fixture();
    generate_low_stake_fixture();
    generate_delayed_equivocation_fixture();
    generate_visible_equivocation_fixture();

    // These are the safety-relevant events produced by the actual consensus
    // calls above. The remaining transport/scheduler/lifecycle boundaries are
    // asserted by `trace_runtime_instrumentation`.
    let events: Vec<TraceEvent> = [
        "normal.json",
        "equivocation.json",
        "low_stake.json",
        "delayed_equivocation.json",
        "visible_equivocation.json",
    ]
    .into_iter()
    .flat_map(read_trace_events)
    .collect();
    assert!(
        events
            .iter()
            .any(|event| matches!(event, TraceEvent::InsertBlock(_)))
    );
    assert!(
        events
            .iter()
            .any(|event| matches!(event, TraceEvent::ValidateBlock(_)))
    );
    assert!(
        events
            .iter()
            .any(|event| matches!(event, TraceEvent::DetectEquivocation(_)))
    );
    assert!(
        events
            .iter()
            .any(|event| matches!(event, TraceEvent::AcceptApproval(_)))
    );
    assert!(
        events
            .iter()
            .any(|event| matches!(event, TraceEvent::BuildThresholdCertificate(_)))
    );
    assert!(
        events
            .iter()
            .any(|event| matches!(event, TraceEvent::ComputeFinality(_)))
    );
    assert!(
        events
            .iter()
            .any(|event| matches!(event, TraceEvent::RunTauOrder(_)))
    );
    assert!(
        events
            .iter()
            .any(|event| matches!(event, TraceEvent::EmitOutput(_)))
    );

    let names = [
        "normal.json",
        "normal.weights.json",
        "equivocation.json",
        "equivocation.weights.json",
        "low_stake.json",
        "low_stake.weights.json",
        "delayed_equivocation.json",
        "delayed_equivocation.weights.json",
        "visible_equivocation.json",
        "visible_equivocation.weights.json",
    ];
    let first: Vec<_> = names
        .iter()
        .map(|name| std::fs::read(fixture_path(name)).expect("read first fixture generation"))
        .collect();

    // Generate the identical executions again in the same process. This
    // catches randomized HashSet traversal in event order as part of the
    // ordinary fixture command instead of relying on a visual diff in CI.
    generate_normal_fixture();
    generate_equivocation_fixture();
    generate_low_stake_fixture();
    generate_delayed_equivocation_fixture();
    generate_visible_equivocation_fixture();
    for (name, expected) in names.iter().zip(first) {
        let actual = std::fs::read(fixture_path(name)).expect("read second fixture generation");
        assert_eq!(actual, expected, "fixture {name} is not deterministic");
    }

    unsafe { std::env::remove_var("CORDIAL_TRACE_FILE") };
    unsafe { std::env::remove_var("CORDIAL_TRACE_STRICT") };
    println!("\n✓ All fixture traces are deterministic and written to lean/traces/");
}

/// Generate a larger deterministic trace for replay performance measurement.
/// This is intentionally separate from the five canonical conformance
/// fixtures so benchmark growth does not change their expected outputs.
#[ignore = "run explicitly through scripts/trace_replay_benchmark.sh"]
#[test]
fn generate_benchmark_15_fixture() {
    unsafe {
        std::env::set_var("CORDIAL_TRACE_STRICT", "1");
    }
    let bonds: HashMap<NodeId, u64> = (1u8..=7).map(|i| (node(i), 100u64)).collect();
    let path = prepare_fixture("benchmark_15.json", &bonds, 3);
    unsafe {
        std::env::set_var("CORDIAL_TRACE_FILE", path.to_str().unwrap());
    }
    let (blocklace, _) = build_benchmark_blocklace();
    let events = read_trace_events("benchmark_15.json");
    println!(
        "[benchmark_15] blocks={} events={} output={} bytes={}",
        blocklace.dom().len(),
        events.len(),
        0,
        std::fs::metadata(&path).unwrap().len()
    );
    unsafe {
        std::env::remove_var("CORDIAL_TRACE_FILE");
        std::env::remove_var("CORDIAL_TRACE_STRICT");
    }
}

/// Generate a trace using the actual Rust finality pipeline compiled with the
/// deliberately weakened `2 * support > total` predicate. The surrounding
/// shell harness feeds this trace to the unchanged Lean CMRef and requires a
/// first-mismatch rejection.
#[cfg(cordial_trace_threshold_mutation)]
#[test]
fn generate_weakened_threshold_fixture() {
    let bonds: HashMap<NodeId, u64> = (1u8..=7).map(|id| (node(id), 100u64)).collect();
    let path = prepare_fixture("weakened_threshold.json", &bonds, 4);
    // SAFETY: this integration-test target is run with one test thread.
    unsafe {
        std::env::set_var("CORDIAL_TRACE_FILE", path.to_str().unwrap());
        std::env::set_var("CORDIAL_TRACE_STRICT", "1");
    }

    let (blocklace, _) = build_weakened_threshold_blocklace();
    use cordial_miners_core::consensus::finality::latest_weighted_final_leader;
    let mutated_result = latest_weighted_final_leader(&blocklace, 4, &bonds, leader);

    unsafe { std::env::remove_var("CORDIAL_TRACE_FILE") };
    unsafe { std::env::remove_var("CORDIAL_TRACE_STRICT") };
    assert!(
        mutated_result.is_some(),
        "the deliberately weakened Rust threshold must finalize four of seven validators"
    );
    println!(
        "[mutation/weakened-threshold] actual Rust execution wrote {}",
        path.display()
    );
}
