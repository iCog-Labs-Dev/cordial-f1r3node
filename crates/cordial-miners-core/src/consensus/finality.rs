use std::collections::HashMap;
use std::collections::HashSet;

use crate::block::Block;
use crate::blocklace::Blocklace;
use crate::consensus::certificate::ThresholdCertificate;
use crate::consensus::cordiality::{
    WeightedRatificationMemo, super_ratifies, weighted_super_ratification_certificate_with_memo,
    weighted_super_ratifies_certificate_with_snapshot,
};
use crate::consensus::round::{blocks_at_depth, compute_all_depths, depth};
use crate::consensus::wave::{last_round_of_wave, leader_blocks_of_wave, wave_of_round};
use crate::consensus::weight_snapshot::WeightSnapshot;
#[cfg(feature = "trace")]
use crate::trace::{self, ComputeFinalityEvent, TraceEvent};
use crate::types::{BlockIdentity, NodeId};

type RoundIndex = HashMap<u64, Vec<Block>>;

/// Finality rule discriminator used to enforce that checkpoints proven under
/// one rule are never trusted by another.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FinalityRule {
    Paper,
    Weighted,
}

/// Return the unique leader block for a wave when exactly one exists.
///
/// Per Definition A.10 of arXiv:2205.09174, a leader block is a block by
/// the elected leader validator in the first round of the wave.
///
/// Returns `None` if:
/// - the wavelength is zero
/// - the leader round has no block by the elected leader
/// - the elected leader equivocated and produced multiple leader blocks
/// - `leader_selection` returns `None` for this wave
pub fn leader_block_for_wave<F>(
    blocklace: &Blocklace,
    wave: u64,
    wavelength: u64,
    leader_selection: F,
) -> Option<BlockIdentity>
where
    F: Fn(u64) -> Option<NodeId>,
{
    let mut leader_blocks: Vec<BlockIdentity> =
        leader_blocks_of_wave(blocklace, wave, wavelength, leader_selection)
            .into_iter()
            .map(|block| block.identity)
            .collect();

    if leader_blocks.len() != 1 {
        return None;
    }

    leader_blocks.pop()
}

/// Check whether a leader block has achieved finality within its wave.
///
/// Per Definition 24 of arXiv:2205.09174, a leader block `b` of round `r`
/// is final if it is super-ratified within `B(r + w - 1)` — the prefix of
/// the blocklace up to the last round of the wave.
///
/// Returns `false` if:
/// - the candidate block is not in the blocklace
/// - the candidate is not one of the actual leader blocks for its wave
/// - the wave boundaries cannot be computed
/// - super-ratification is not achieved
pub fn is_final_leader<F>(
    blocklace: &Blocklace,
    candidate: &BlockIdentity,
    wavelength: u64,
    n: usize,
    f: usize,
    leader_selection: F,
) -> bool
where
    F: Fn(u64) -> Option<NodeId>,
{
    let candidate_block = match blocklace.get(candidate) {
        Some(block) => block,
        None => return false,
    };

    let candidate_round = match depth(blocklace, candidate) {
        Some(d) => d,
        None => return false,
    };

    let wave = match wave_of_round(candidate_round, wavelength) {
        Some(w) => w,
        None => return false,
    };

    let leader_blocks = leader_blocks_of_wave(blocklace, wave, wavelength, &leader_selection);
    if !leader_blocks
        .iter()
        .any(|leader_block| leader_block.identity == *candidate)
    {
        return false;
    }

    let last_round = match last_round_of_wave(wave, wavelength) {
        Some(r) => r,
        None => return false,
    };

    // Def. 24 checks B(r + w - 1). Restricting the witness set to rounds from
    // the candidate round through the end of the wave is equivalent for the
    // candidate, because earlier rounds cannot observe and ratify it.
    let witness_blocks: HashSet<Block> = (candidate_round..=last_round)
        .flat_map(|round| blocks_at_depth(blocklace, round))
        .collect();

    let result = super_ratifies(blocklace, &witness_blocks, &candidate_block, n, f);

    #[cfg(feature = "trace")]
    trace::emit(TraceEvent::ComputeFinality(ComputeFinalityEvent {
        node_id: trace::hex(&candidate.creator.0),
        wave,
        wavelength,
        block_hash: trace::hex(&candidate.content_hash),
        decision: if result {
            "finalized".into()
        } else {
            "not_finalized".into()
        },
        certificate_id: None,
        output_prefix_hash: None,
        weight_table_hash: None,
    }));

    result
}

/// Return the final leader block for a wave, if one exists.
///
/// This first resolves the unique leader block for the wave, then checks
/// whether that block is final under Definition 24.
pub fn final_leader_for_wave<F>(
    blocklace: &Blocklace,
    wave: u64,
    wavelength: u64,
    n: usize,
    f: usize,
    leader_selection: F,
) -> Option<BlockIdentity>
where
    F: Fn(u64) -> Option<NodeId> + Copy,
{
    let leader = leader_block_for_wave(blocklace, wave, wavelength, leader_selection)?;
    if is_final_leader(blocklace, &leader, wavelength, n, f, leader_selection) {
        Some(leader)
    } else {
        None
    }
}

/// Return the latest final leader currently known in the blocklace.
///
/// This scans backward from the highest known round, returning the newest wave
/// whose unique leader block is final.
pub fn latest_final_leader<F>(
    blocklace: &Blocklace,
    wavelength: u64,
    n: usize,
    f: usize,
    leader_selection: F,
) -> Option<BlockIdentity>
where
    F: Fn(u64) -> Option<NodeId> + Copy,
{
    if wavelength == 0 || blocklace.dom().is_empty() {
        return None;
    }

    let depths = compute_all_depths(blocklace);
    let max_round = depths.values().copied().max()?;
    let rounds = build_round_index(blocklace, &depths);
    let latest_wave = wave_of_round(max_round, wavelength)?;

    for wave in (0..=latest_wave).rev() {
        let Some(leader) =
            unique_leader_block_from_index(&rounds, wave, wavelength, leader_selection)
        else {
            continue;
        };
        // Issue #170 & #287: the checkpoint records a leader already proven final.
        // After pruning, `observe()` stops at the checkpoint boundary, so
        // re-deriving via `super_ratifies` undercounts approving creators and
        // can regress finality. Trust the checkpoint only if its origin matches
        // the paper finality rule.
        if blocklace.trusted_checkpoint(FinalityRule::Paper) == Some(&leader.identity) {
            return Some(leader.identity);
        }

        let Some(candidate_round) = depths.get(&leader.identity).copied() else {
            continue;
        };
        let Some(last_round) = last_round_of_wave(wave, wavelength) else {
            continue;
        };

        let witness_blocks = witness_blocks_from_index(&rounds, candidate_round, last_round);
        if super_ratifies(blocklace, &witness_blocks, &leader, n, f) {
            return Some(leader.identity);
        }
    }

    None
}

/// Check whether a leader block has achieved weighted finality within its wave.
///
/// This is the stake-weighted parallel to `is_final_leader`. It uses
/// `weighted_super_ratifies` instead of `super_ratifies`, meaning the
/// supermajority threshold is measured over bonded stake rather than
/// distinct creator count.
///
/// Use `is_final_leader` for paper-native unweighted verification.
/// Use `is_weighted_final_leader` for PoS stake-based consensus.
///
/// Returns `false` if:
/// - the candidate block is not in the blocklace
/// - the candidate is not one of the actual leader blocks for its wave
/// - the wave boundaries cannot be computed
/// - weighted super-ratification is not achieved
pub fn is_weighted_final_leader<F>(
    blocklace: &Blocklace,
    candidate: &BlockIdentity,
    wavelength: u64,
    bonds: &HashMap<NodeId, u64>,
    leader_selection: F,
) -> bool
where
    F: Fn(u64) -> Option<NodeId>,
{
    weighted_final_leader_certificate(blocklace, candidate, wavelength, bonds, leader_selection)
        .is_some()
}

/// Weighted finality with the certificate that justifies it.
///
/// Returns `None` when the candidate is not a finalized leader — whether
/// because it fails the structural checks below or because super-ratification
/// was not reached. On success the returned certificate carries the evidence,
/// so the decision can be re-checked without re-deriving it from the DAG.
pub fn weighted_final_leader_certificate<F>(
    blocklace: &Blocklace,
    candidate: &BlockIdentity,
    wavelength: u64,
    bonds: &HashMap<NodeId, u64>,
    leader_selection: F,
) -> Option<ThresholdCertificate>
where
    F: Fn(u64) -> Option<NodeId>,
{
    let candidate_block = blocklace.get(candidate)?;
    let candidate_round = depth(blocklace, candidate)?;
    let wave = wave_of_round(candidate_round, wavelength)?;

    // Candidate must be one of the actual leader blocks for its wave
    let leader_blocks = leader_blocks_of_wave(blocklace, wave, wavelength, &leader_selection);
    if !leader_blocks
        .iter()
        .any(|leader_block| leader_block.identity == *candidate)
    {
        return None;
    }

    let last_round = last_round_of_wave(wave, wavelength)?;

    // PERF/PAPER NOTE:
    // Same optimization as is_final_leader — blocks before candidate_round
    // cannot observe the candidate and therefore cannot ratify it.
    // Collecting from candidate_round..=last_round is mathematically
    // equivalent to B(r + w - 1) per Definition 24.
    let witness_blocks: HashSet<Block> = (candidate_round..=last_round)
        .flat_map(|round| blocks_at_depth(blocklace, round))
        .collect();

    let weights = WeightSnapshot::from_bonds(bonds);
    let certificate = weighted_super_ratifies_certificate_with_snapshot(
        blocklace,
        &witness_blocks,
        &candidate_block,
        &weights,
    );

    #[cfg(feature = "trace")]
    trace::emit(TraceEvent::ComputeFinality(ComputeFinalityEvent {
        node_id: trace::hex(&candidate.creator.0),
        wave,
        wavelength,
        block_hash: trace::hex(&candidate.content_hash),
        decision: if certificate.is_some() {
            "finalized".into()
        } else {
            "not_finalized".into()
        },
        // The id of the certificate this decision actually rests on, rather
        // than a second derivation of the same formula.
        certificate_id: certificate
            .as_ref()
            .map(|certificate| certificate.certificate_id.clone()),
        output_prefix_hash: None,
        weight_table_hash: Some(weights.id().to_string()),
    }));

    certificate
}

/// Return the weighted final leader block for a wave, if one exists.
///
/// Resolves the unique leader block for the wave then checks whether
/// that block is weighted-final under bonded stake.
pub fn weighted_final_leader_for_wave<F>(
    blocklace: &Blocklace,
    wave: u64,
    wavelength: u64,
    bonds: &HashMap<NodeId, u64>,
    leader_selection: F,
) -> Option<BlockIdentity>
where
    F: Fn(u64) -> Option<NodeId> + Copy,
{
    let leader = leader_block_for_wave(blocklace, wave, wavelength, leader_selection)?;
    if is_weighted_final_leader(blocklace, &leader, wavelength, bonds, leader_selection) {
        Some(leader)
    } else {
        None
    }
}

/// Return the latest weighted final leader currently known in the blocklace.
///
/// Scans backward from the highest known wave, returning the newest wave
/// whose unique leader block achieves weighted finality.
///
/// # Epoch Boundary Invariant
/// `latest_weighted_final_leader` and `Blocklace` checkpoints are scoped to a single
/// active weight epoch. `trusted_checkpoint(FinalityRule::Weighted)` assumes the
/// checkpoint was proven final under the active epoch's weights. When validator weights
/// change across epochs, callers must use `weighted_tau_after_epoch_boundary` with
/// a `WeightedEpochBoundary` to validate finality across epoch boundaries, or re-initialize
/// the DAG store.
pub fn latest_weighted_final_leader<F>(
    blocklace: &Blocklace,
    wavelength: u64,
    bonds: &HashMap<NodeId, u64>,
    leader_selection: F,
) -> Option<BlockIdentity>
where
    F: Fn(u64) -> Option<NodeId> + Copy,
{
    latest_weighted_final_leader_from(blocklace, wavelength, bonds, 0, leader_selection)
}

/// Only evaluate waves governed by this snapshot. In particular, a pending
/// cutover must not emit new-weight finality decisions for sealed waves.
pub(super) fn latest_weighted_final_leader_from<F>(
    blocklace: &Blocklace,
    wavelength: u64,
    bonds: &HashMap<NodeId, u64>,
    first_wave: u64,
    leader_selection: F,
) -> Option<BlockIdentity>
where
    F: Fn(u64) -> Option<NodeId> + Copy,
{
    if wavelength == 0 || blocklace.dom().is_empty() {
        return None;
    }

    let depths = compute_all_depths(blocklace);
    let max_round = depths.values().copied().max()?;
    let rounds = build_round_index(blocklace, &depths);
    let latest_wave = wave_of_round(max_round, wavelength)?;
    // One capture governs the whole scan: every wave below is judged against
    // the same table, so a weight change mid-scan cannot split the decision.
    let weights = WeightSnapshot::from_bonds(bonds);

    // A single memo is shared across all wave iterations.  The observe_cache,
    // approves_cache, and creator_blocks_cache entries are keyed on block
    // identity alone and are valid for any immutable blocklace snapshot, so
    // they remain correct regardless of which wave's leader is the current
    // target.  weighted_ratifies_cache is keyed on (ratifier, target) so it
    // never carries results from one wave's leader into another's.
    let mut memo = WeightedRatificationMemo::default();

    for wave in (first_wave..=latest_wave).rev() {
        let Some(leader) =
            unique_leader_block_from_index(&rounds, wave, wavelength, leader_selection)
        else {
            continue;
        };
        // Issue #170 & #287: same checkpoint-trust reasoning as latest_final_leader —
        // re-deriving against post-pruning collapsed evidence can regress the
        // weighted final leader below its own checkpoint. Trust the checkpoint
        // only if its origin matches the weighted finality rule.
        if blocklace.trusted_checkpoint(FinalityRule::Weighted) == Some(&leader.identity) {
            return Some(leader.identity);
        }

        let Some(candidate_round) = depths.get(&leader.identity).copied() else {
            continue;
        };
        let Some(last_round) = last_round_of_wave(wave, wavelength) else {
            continue;
        };

        let witness_blocks = witness_blocks_from_index(&rounds, candidate_round, last_round);
        let certificate = weighted_super_ratification_certificate_with_memo(
            blocklace,
            &witness_blocks,
            &leader,
            &weights,
            &mut memo,
        );
        #[cfg(feature = "trace")]
        trace::emit(TraceEvent::ComputeFinality(ComputeFinalityEvent {
            node_id: trace::hex(&leader.identity.creator.0),
            wave,
            wavelength,
            block_hash: trace::hex(&leader.identity.content_hash),
            decision: if certificate.is_some() {
                "finalized".into()
            } else {
                "not_finalized".into()
            },
            certificate_id: certificate
                .as_ref()
                .map(|certificate| certificate.certificate_id.clone()),
            output_prefix_hash: None,
            weight_table_hash: Some(weights.id().to_string()),
        }));
        if certificate.is_some() {
            return Some(leader.identity);
        }
    }

    None
}

fn build_round_index(blocklace: &Blocklace, depths: &HashMap<BlockIdentity, u64>) -> RoundIndex {
    let mut rounds = HashMap::new();

    for (id, round) in depths {
        if let Some(block) = blocklace.get(id) {
            rounds.entry(*round).or_insert_with(Vec::new).push(block);
        }
    }

    rounds
}

fn unique_leader_block_from_index<F>(
    rounds: &RoundIndex,
    wave: u64,
    wavelength: u64,
    leader_selection: F,
) -> Option<Block>
where
    F: Fn(u64) -> Option<NodeId>,
{
    let leader = leader_selection(wave)?;
    let leader_round = wave.checked_mul(wavelength)?;
    let mut leaders = rounds
        .get(&leader_round)?
        .iter()
        .filter(|block| block.identity.creator == leader)
        .cloned();

    let first = leaders.next()?;
    if leaders.next().is_some() {
        return None;
    }

    Some(first)
}

fn witness_blocks_from_index(
    rounds: &RoundIndex,
    start_round: u64,
    end_round: u64,
) -> HashSet<Block> {
    let mut witness_blocks = HashSet::new();

    for round in start_round..=end_round {
        if let Some(blocks) = rounds.get(&round) {
            witness_blocks.extend(blocks.iter().cloned());
        }
    }

    witness_blocks
}
