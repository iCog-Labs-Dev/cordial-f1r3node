use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::hash::Hash;
use std::sync::Arc;

use crate::block::Block;
use crate::blocklace::{Blocklace, CheckpointOrigin};
use crate::consensus::approval::{ApprovalMemo, approves_with_memo};
use crate::consensus::cordiality::{ratifies, weighted_ratifies};
use crate::consensus::finality::{
    FinalityRule, final_leader_for_wave, latest_final_leader, latest_weighted_final_leader,
    leader_block_for_wave, weighted_final_leader_for_wave,
};
use crate::consensus::round::depth;
use crate::consensus::wave::wave_of_round;
use crate::consensus::weight_snapshot::WeightSnapshot;
#[cfg(feature = "trace")]
use crate::trace::{self, EmitOutputEvent, TauOrderEvent, TraceEvent};
use crate::types::{BlockIdentity, NodeId};

#[derive(Debug, Clone, Default)]
pub struct OrderingCache {
    /// Identity of the mirror used to populate this cache. Generation values
    /// are only comparable within one Blocklace instance.
    cache_blocklace_identity: Option<Arc<()>>,
    /// Blocklace generation the cached entries were computed against, paired
    /// with the DAG size at that time.
    ///
    /// The generation alone is the correct signal. The size is retained as a
    /// secondary guard: if a future mutation path ever forgets to bump the
    /// generation, a size change still invalidates the cache, so this can only
    /// be stricter than the size-based check it replaces — never looser.
    cache_generation: (u64, usize),
    previous_final_by_leader: HashMap<PreviousLeaderCacheKey, Option<BlockIdentity>>,
    weighted_previous_final_by_leader:
        HashMap<WeightedPreviousLeaderCacheKey, Option<BlockIdentity>>,
    tau_output_by_latest_leader:
        HashMap<TauOutputCacheKey, Result<Vec<BlockIdentity>, OrderingError>>,
    weighted_tau_output_by_latest_leader:
        HashMap<WeightedTauOutputCacheKey, Result<Vec<BlockIdentity>, OrderingError>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct PreviousLeaderCacheKey {
    current_leader: BlockIdentity,
    wavelength: u64,
    n: usize,
    f: usize,
    leader_selection_id: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct WeightedPreviousLeaderCacheKey {
    current_leader: BlockIdentity,
    wavelength: u64,
    /// The snapshot, not just its id: the id is a 64-bit hash, so `Eq` must
    /// compare the real table or a collision returns another table's
    /// ordering. Cloning is a pointer bump.
    weight_snapshot: WeightSnapshot,
    leader_selection_id: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct TauOutputCacheKey {
    latest_leader: BlockIdentity,
    wavelength: u64,
    n: usize,
    f: usize,
    leader_selection_id: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct WeightedTauOutputCacheKey {
    latest_leader: BlockIdentity,
    wavelength: u64,
    /// See [`WeightedPreviousLeaderCacheKey::weight_snapshot`].
    weight_snapshot: WeightSnapshot,
    leader_selection_id: u64,
}

struct TauState {
    emitted: BTreeSet<BlockIdentity>,
    ordered: Vec<BlockIdentity>,
}

struct TauConfig<F>
where
    F: Fn(u64) -> Option<NodeId> + Copy,
{
    wavelength: u64,
    n: usize,
    f: usize,
    leader_selection_id: u64,
    leader_selection: F,
}

struct WeightedTauConfig<'a, F>
where
    F: Fn(u64) -> Option<NodeId> + Copy,
{
    wavelength: u64,
    bonds: &'a HashMap<NodeId, u64>,
    /// Captured once per run; rebuilding it per cache lookup would copy the
    /// whole bond table each time.
    weights: &'a WeightSnapshot,
    leader_selection_id: u64,
    leader_selection: F,
}

/// Inputs shared by a cached weighted-tau suffix calculation.
pub struct WeightedTauSuffixContext<'a, F>
where
    F: Fn(u64) -> Option<NodeId> + Copy,
{
    pub wavelength: u64,
    pub bonds: &'a HashMap<NodeId, u64>,
    pub leader_selection_id: u64,
    pub leader_selection: F,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OrderingError {
    CycleDetected,
    IncompatibleCheckpointRule {
        checkpoint_origin: CheckpointOrigin,
        requested_rule: FinalityRule,
    },
    ExplicitCheckpointCannotProveFinality,
}

/// A previously finalized weighted output that a new weight epoch must retain.
///
/// The boundary is independent of the blocklace pruning checkpoint. Its full
/// history stays in the blocklace so later reputation evidence remains
/// replayable. The caller must also ensure no already-published output extends
/// past this boundary when installing an epoch.
pub struct WeightedEpochBoundary<'a> {
    pub final_leader: &'a BlockIdentity,
    pub ordered_prefix: &'a [BlockIdentity],
    pub effective_wave: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WeightedEpochError {
    InvalidBoundary,
    ValidatorSetMismatch,
    BoundaryNotFinal,
    PrefixMismatch,
    LeaderOutsideBoundary,
    Ordering(OrderingError),
}

impl From<OrderingError> for WeightedEpochError {
    fn from(error: OrderingError) -> Self {
        Self::Ordering(error)
    }
}

pub fn approved_blocks_for_leader(blocklace: &Blocklace, leader: &BlockIdentity) -> HashSet<Block> {
    if blocklace.get(leader).is_none() {
        return HashSet::new();
    }

    let ids = blocklace.dom();
    #[cfg(feature = "trace")]
    let ids = {
        let mut ids: Vec<_> = ids.into_iter().collect();
        ids.sort();
        ids
    };

    let mut memo = ApprovalMemo::default();
    ids.into_iter()
        .filter_map(|id| blocklace.get(id))
        .filter(|block| approves_with_memo(blocklace, leader, &block.identity, &mut memo))
        .collect()
}

/// Return a deterministic topological order of `blocks`.
///
/// The order respects predecessor edges within the supplied block set. When
/// multiple blocks are ready at the same time, ties are broken by the natural
/// ordering of their signature-independent consensus identities, yielding a
/// stable result even if nodes retained different valid signature proofs. The
/// returned identities are also projected to that consensus form, so raw core
/// ordering output does not expose whichever proof happened to arrive first.
///
/// Returns [`OrderingError::CycleDetected`] if the supplied subset contains a
/// cycle, instead of silently returning a partial order.
pub fn xsort(blocks: &HashSet<Block>) -> Result<Vec<BlockIdentity>, OrderingError> {
    let block_ids: HashSet<BlockIdentity> =
        blocks.iter().map(|block| block.identity.clone()).collect();
    let mut unsigned_identity_index: HashMap<([u8; 32], NodeId), Option<BlockIdentity>> =
        HashMap::new();
    for id in &block_ids {
        unsigned_identity_index
            .entry((id.content_hash, id.creator.clone()))
            .and_modify(|resolved| *resolved = None)
            .or_insert_with(|| Some(id.clone()));
    }
    let mut dependents: HashMap<BlockIdentity, Vec<BlockIdentity>> = HashMap::new();
    let mut indegree: HashMap<BlockIdentity, usize> = HashMap::new();

    for block in blocks {
        let id = block.identity.clone();
        indegree.entry(id.clone()).or_insert(0);

        for predecessor_reference in &block.content.predecessors {
            let predecessor = if block_ids.contains(predecessor_reference) {
                predecessor_reference.clone()
            } else if predecessor_reference.signature.is_empty() {
                let key = (
                    predecessor_reference.content_hash,
                    predecessor_reference.creator.clone(),
                );
                let Some(Some(resolved)) = unsigned_identity_index.get(&key) else {
                    continue;
                };
                resolved.clone()
            } else {
                continue;
            };

            dependents.entry(predecessor).or_default().push(id.clone());
            *indegree.entry(id.clone()).or_insert(0) += 1;
        }
    }

    let mut ready: BTreeMap<BlockIdentity, BlockIdentity> = indegree
        .iter()
        .filter_map(|(id, degree)| {
            if *degree == 0 {
                Some((id.consensus_identity(), id.clone()))
            } else {
                None
            }
        })
        .collect();
    let mut ordered = Vec::with_capacity(blocks.len());

    while let Some((_, next)) = ready.pop_first() {
        ordered.push(next.consensus_identity());

        if let Some(children) = dependents.get(&next) {
            for child in children {
                if let Some(degree) = indegree.get_mut(child) {
                    *degree -= 1;
                    if *degree == 0 {
                        ready.insert(child.consensus_identity(), child.clone());
                    }
                }
            }
        }
    }

    if ordered.len() != blocks.len() {
        return Err(OrderingError::CycleDetected);
    }

    Ok(ordered)
}

impl OrderingCache {
    /// Number of memoised entries currently held, across all inner caches.
    ///
    /// Exposed for observability: it lets a caller confirm the cache is being
    /// populated at all, and lets tests distinguish "invalidation works" from
    /// "caching was silently disabled".
    pub fn cached_entries(&self) -> usize {
        self.previous_final_by_leader.len()
            + self.weighted_previous_final_by_leader.len()
            + self.tau_output_by_latest_leader.len()
            + self.weighted_tau_output_by_latest_leader.len()
    }

    /// Blocklace generation these entries were computed against.
    pub fn generation(&self) -> u64 {
        self.cache_generation.0
    }
}

fn sync_cache_generation(blocklace: &Blocklace, cache: &mut OrderingCache) {
    let generation = (blocklace.generation(), blocklace.dom().len());
    let same_blocklace = cache
        .cache_blocklace_identity
        .as_ref()
        .is_some_and(|identity| Arc::ptr_eq(identity, blocklace.cache_identity()));
    if !same_blocklace || cache.cache_generation != generation {
        cache.cache_blocklace_identity = Some(Arc::clone(blocklace.cache_identity()));
        cache.cache_generation = generation;
        cache.previous_final_by_leader.clear();
        cache.weighted_previous_final_by_leader.clear();
        cache.tau_output_by_latest_leader.clear();
        cache.weighted_tau_output_by_latest_leader.clear();
    }
}

fn sorted_approved_fragment(
    blocklace: &Blocklace,
    leader: &BlockIdentity,
    cache: &mut OrderingCache,
) -> Result<Vec<BlockIdentity>, OrderingError> {
    sync_cache_generation(blocklace, cache);

    // Nothing is retained per leader (#263). Each leader's fragment is
    // requested once per ordering call, and the cache is cleared whenever the
    // blocklace changes, so a stored sorted list was never read back. Keeping
    // one per leader cost O(leaders x blocks) identities (about 570 MiB of the
    // 590 MiB heap peak at 12,800 blocks) and the approved set it is built from
    // holds full `Block` clones, so both are dropped as soon as the sort is done.
    let approved = approved_blocks_for_leader(blocklace, leader);
    xsort(&approved)
}

fn previous_final_leader_cached<F>(
    blocklace: &Blocklace,
    current_leader: &BlockIdentity,
    config: &TauConfig<F>,
    cache: &mut OrderingCache,
) -> Option<BlockIdentity>
where
    F: Fn(u64) -> Option<NodeId> + Copy,
{
    sync_cache_generation(blocklace, cache);

    let key = PreviousLeaderCacheKey {
        current_leader: current_leader.clone(),
        wavelength: config.wavelength,
        n: config.n,
        f: config.f,
        leader_selection_id: config.leader_selection_id,
    };

    if let Some(previous) = cache.previous_final_by_leader.get(&key) {
        return previous.clone();
    }

    let previous = previous_final_leader(
        blocklace,
        current_leader,
        config.wavelength,
        config.n,
        config.f,
        config.leader_selection,
    );
    cache.previous_final_by_leader.insert(key, previous.clone());
    previous
}

fn weighted_previous_final_leader_cached<F>(
    blocklace: &Blocklace,
    current_leader: &BlockIdentity,
    config: &WeightedTauConfig<'_, F>,
    cache: &mut OrderingCache,
) -> Option<BlockIdentity>
where
    F: Fn(u64) -> Option<NodeId> + Copy,
{
    sync_cache_generation(blocklace, cache);

    let key = WeightedPreviousLeaderCacheKey {
        current_leader: current_leader.clone(),
        wavelength: config.wavelength,
        weight_snapshot: config.weights.clone(),
        leader_selection_id: config.leader_selection_id,
    };

    if let Some(previous) = cache.weighted_previous_final_by_leader.get(&key) {
        return previous.clone();
    }

    let previous = weighted_previous_final_leader(
        blocklace,
        current_leader,
        config.wavelength,
        config.bonds,
        config.leader_selection,
    );
    cache
        .weighted_previous_final_by_leader
        .insert(key, previous.clone());
    previous
}

/// Return the checkpoint and its wave when it lies strictly below `current_leader`
/// and is the unique leader block of its wave (`leader_block_for_wave`).
///
/// A checkpoint is a leader already proven final, and its stored prefix stands
/// in for the pruned history beneath it. After pruning, `observe()` stops at
/// the checkpoint boundary, so re-checking ratification of the checkpoint can
/// fail (see #170). Previous-leader searches therefore stop at the checkpoint
/// instead of re-verifying it or walking below it. A checkpoint that is not
/// the unique leader block of its wave (a non-leader or equivocating explicit
/// checkpoint) is not used as a floor.
fn checkpoint_floor<F>(
    blocklace: &Blocklace,
    rule: FinalityRule,
    current_leader: &BlockIdentity,
    wavelength: u64,
    leader_selection: F,
) -> Option<(BlockIdentity, u64)>
where
    F: Fn(u64) -> Option<NodeId>,
{
    let checkpoint = blocklace.trusted_checkpoint(rule)?;
    if checkpoint == current_leader || !blocklace.precedes(checkpoint, current_leader) {
        return None;
    }
    let round = depth(blocklace, checkpoint)?;
    let wave = wave_of_round(round, wavelength)?;
    // Only the unique leader block of its wave may stand in for the previous
    // final leader (same definition as finality; an equivocating or
    // non-leader explicit checkpoint is ignored here).
    if leader_block_for_wave(blocklace, wave, wavelength, leader_selection).as_ref()
        != Some(checkpoint)
    {
        return None;
    }
    Some((checkpoint.clone(), wave))
}

/// Return the newest earlier final leader ratified by `current_leader`.
///
/// This is the recursion edge used by `tau`: given a current leader block,
/// walk backward through earlier waves and return the most recent final leader
/// that the current block ratifies. The caller is responsible for passing the
/// paper-native consensus parameters used to determine finality.
pub fn previous_final_leader<F>(
    blocklace: &Blocklace,
    current_leader: &BlockIdentity,
    wavelength: u64,
    n: usize,
    f: usize,
    leader_selection: F,
) -> Option<BlockIdentity>
where
    F: Fn(u64) -> Option<NodeId> + Copy,
{
    let current_block = blocklace.get(current_leader)?;
    let current_round = depth(blocklace, current_leader)?;
    let current_wave = wave_of_round(current_round, wavelength)?;

    if current_wave == 0 {
        return None;
    }

    let checkpoint_floor = checkpoint_floor(
        blocklace,
        FinalityRule::Paper,
        current_leader,
        wavelength,
        leader_selection,
    );
    for wave in (0..current_wave).rev() {
        if let Some((checkpoint, checkpoint_wave)) = &checkpoint_floor
            && wave <= *checkpoint_wave
        {
            return Some(checkpoint.clone());
        }
        let Some(previous_leader) =
            final_leader_for_wave(blocklace, wave, wavelength, n, f, leader_selection)
        else {
            continue;
        };
        let Some(previous_block) = blocklace.get(&previous_leader) else {
            continue;
        };

        if ratifies(blocklace, &current_block, &previous_block, n, f) {
            return Some(previous_leader);
        }
    }

    None
}

/// Return the newest earlier weighted-final leader ratified by `current_leader`.
///
/// This is the stake-weighted recursion edge for a future `weighted_tau`.
/// It mirrors [`previous_final_leader`] but uses weighted finality and
/// weighted ratification over the supplied bonded validator set.
pub fn weighted_previous_final_leader<F>(
    blocklace: &Blocklace,
    current_leader: &BlockIdentity,
    wavelength: u64,
    bonds: &HashMap<NodeId, u64>,
    leader_selection: F,
) -> Option<BlockIdentity>
where
    F: Fn(u64) -> Option<NodeId> + Copy,
{
    let current_block = blocklace.get(current_leader)?;
    let current_round = depth(blocklace, current_leader)?;
    let current_wave = wave_of_round(current_round, wavelength)?;

    if current_wave == 0 {
        return None;
    }

    let checkpoint_floor = checkpoint_floor(
        blocklace,
        FinalityRule::Weighted,
        current_leader,
        wavelength,
        leader_selection,
    );
    for wave in (0..current_wave).rev() {
        if let Some((checkpoint, checkpoint_wave)) = &checkpoint_floor
            && wave <= *checkpoint_wave
        {
            return Some(checkpoint.clone());
        }
        let Some(previous_leader) =
            weighted_final_leader_for_wave(blocklace, wave, wavelength, bonds, leader_selection)
        else {
            continue;
        };
        let Some(previous_block) = blocklace.get(&previous_leader) else {
            continue;
        };

        if weighted_ratifies(blocklace, &current_block, &previous_block, bonds) {
            return Some(previous_leader);
        }
    }

    None
}

/// Return the paper-native ordered output sequence of the blocklace.
///
/// `tau` anchors on the latest final leader, recursively emits the output
/// induced by earlier final leaders, then appends the current leader's
/// approved blocks in deterministic topological order, excluding any block
/// already emitted by earlier recursion.
pub fn tau<F>(
    blocklace: &Blocklace,
    wavelength: u64,
    n: usize,
    f: usize,
    leader_selection: F,
) -> Result<Vec<BlockIdentity>, OrderingError>
where
    F: Fn(u64) -> Option<NodeId> + Copy,
{
    match blocklace.checkpoint_origin() {
        Some(CheckpointOrigin::WeightedFinal) => {
            return Err(OrderingError::IncompatibleCheckpointRule {
                checkpoint_origin: CheckpointOrigin::WeightedFinal,
                requested_rule: FinalityRule::Paper,
            });
        }
        Some(CheckpointOrigin::Explicit) => {
            return Err(OrderingError::ExplicitCheckpointCannotProveFinality);
        }
        _ => {}
    }

    let Some(latest_leader) = latest_final_leader(blocklace, wavelength, n, f, leader_selection)
    else {
        return Ok(Vec::new());
    };

    let config = TauConfig {
        wavelength,
        n,
        f,
        leader_selection_id: 0,
        leader_selection,
    };
    let mut state = TauState {
        emitted: BTreeSet::new(),
        ordered: Vec::new(),
    };
    tau_from_leader(blocklace, &latest_leader, &config, &mut state)?;

    #[cfg(feature = "trace")]
    {
        let wave = depth(blocklace, &latest_leader)
            .and_then(|r| wave_of_round(r, wavelength))
            .unwrap_or(0);

        trace::emit(TraceEvent::RunTauOrder(TauOrderEvent {
            node_id: trace::hex(&latest_leader.creator.0),
            wave,
            wavelength,
            latest_leader_hash: trace::hex(&latest_leader.content_hash),
            ordered_block_hashes: state
                .ordered
                .iter()
                .map(|id| trace::hex(&id.content_hash))
                .collect(),
            output_len: state.ordered.len(),
        }));

        // Emit one EmitOutput per block, with a Lean-recomputable prefix hash.
        let mut prefix_hashes: Vec<String> = Vec::new();
        for (idx, id) in state.ordered.iter().enumerate() {
            prefix_hashes.push(trace::hex(&id.content_hash));
            let prefix_hash = trace::output_prefix_hash(&prefix_hashes);

            trace::emit(TraceEvent::EmitOutput(EmitOutputEvent {
                node_id: trace::hex(&id.creator.0),
                wave,
                block_hash: trace::hex(&id.content_hash),
                output_index: idx,
                output_prefix_hash: prefix_hash,
            }));
        }
    }

    Ok(state.ordered)
}

/// Cached variant of [`tau`].
///
/// Reuses previous-final-leader lookups and full ordered outputs across
/// repeated calls. Per-leader approved sets and sorted fragments are recomputed
/// rather than retained, which keeps memory linear in the history. Cache
/// entries are invalidated automatically when the blocklace changes.
pub fn tau_with_cache<F>(
    blocklace: &Blocklace,
    wavelength: u64,
    n: usize,
    f: usize,
    leader_selection_id: u64,
    leader_selection: F,
    cache: &mut OrderingCache,
) -> Result<Vec<BlockIdentity>, OrderingError>
where
    F: Fn(u64) -> Option<NodeId> + Copy,
{
    match blocklace.checkpoint_origin() {
        Some(CheckpointOrigin::WeightedFinal) => {
            return Err(OrderingError::IncompatibleCheckpointRule {
                checkpoint_origin: CheckpointOrigin::WeightedFinal,
                requested_rule: FinalityRule::Paper,
            });
        }
        Some(CheckpointOrigin::Explicit) => {
            return Err(OrderingError::ExplicitCheckpointCannotProveFinality);
        }
        _ => {}
    }

    sync_cache_generation(blocklace, cache);

    let Some(latest_leader) = latest_final_leader(blocklace, wavelength, n, f, leader_selection)
    else {
        return Ok(Vec::new());
    };

    let key = TauOutputCacheKey {
        latest_leader: latest_leader.clone(),
        wavelength,
        n,
        f,
        leader_selection_id,
    };
    if let Some(ordered) = cache.tau_output_by_latest_leader.get(&key) {
        return ordered.clone();
    }

    let config = TauConfig {
        wavelength,
        n,
        f,
        leader_selection_id,
        leader_selection,
    };
    let mut state = TauState {
        emitted: BTreeSet::new(),
        ordered: Vec::new(),
    };
    let ordered =
        match tau_from_leader_cached(blocklace, &latest_leader, &config, cache, &mut state) {
            Ok(()) => Ok(state.ordered),
            Err(err) => Err(err),
        };
    cache
        .tau_output_by_latest_leader
        .insert(key, ordered.clone());
    ordered
}

/// Return the stake-weighted ordered output sequence of the blocklace.
///
/// `weighted_tau` mirrors [`tau`] but anchors on the latest weighted final
/// leader and walks the weighted-final leader chain via
/// [`weighted_previous_final_leader`]. This is the PoS / f1r3node-oriented
/// parallel to the paper-native unweighted output function.
pub fn weighted_tau<F>(
    blocklace: &Blocklace,
    wavelength: u64,
    bonds: &HashMap<NodeId, u64>,
    leader_selection: F,
) -> Result<Vec<BlockIdentity>, OrderingError>
where
    F: Fn(u64) -> Option<NodeId> + Copy,
{
    match blocklace.checkpoint_origin() {
        Some(CheckpointOrigin::PaperFinal) => {
            return Err(OrderingError::IncompatibleCheckpointRule {
                checkpoint_origin: CheckpointOrigin::PaperFinal,
                requested_rule: FinalityRule::Weighted,
            });
        }
        Some(CheckpointOrigin::Explicit) => {
            return Err(OrderingError::ExplicitCheckpointCannotProveFinality);
        }
        _ => {}
    }

    let Some(latest_leader) =
        latest_weighted_final_leader(blocklace, wavelength, bonds, leader_selection)
    else {
        return Ok(Vec::new());
    };

    weighted_tau_at_leader(
        blocklace,
        &latest_leader,
        wavelength,
        bonds,
        leader_selection,
    )
}

/// Return the weighted ordered prefix anchored by a specified final leader.
///
/// The caller must establish that `leader` is a final leader under `bonds`.
/// This uses the same recursion as [`weighted_tau`], allowing a consumer to
/// replay an earlier finalized prefix after a newer leader has appeared.
pub fn weighted_tau_at_leader<F>(
    blocklace: &Blocklace,
    leader: &BlockIdentity,
    wavelength: u64,
    bonds: &HashMap<NodeId, u64>,
    leader_selection: F,
) -> Result<Vec<BlockIdentity>, OrderingError>
where
    F: Fn(u64) -> Option<NodeId> + Copy,
{
    match blocklace.checkpoint_origin() {
        Some(CheckpointOrigin::PaperFinal) => {
            return Err(OrderingError::IncompatibleCheckpointRule {
                checkpoint_origin: CheckpointOrigin::PaperFinal,
                requested_rule: FinalityRule::Weighted,
            });
        }
        Some(CheckpointOrigin::Explicit) => {
            return Err(OrderingError::ExplicitCheckpointCannotProveFinality);
        }
        _ => {}
    }

    let weights = WeightSnapshot::from_bonds(bonds);
    let config = WeightedTauConfig {
        wavelength,
        bonds,
        weights: &weights,
        leader_selection_id: 0,
        leader_selection,
    };
    let mut state = TauState {
        emitted: BTreeSet::new(),
        ordered: Vec::new(),
    };
    weighted_tau_from_leader(blocklace, leader, &config, &mut state)?;

    #[cfg(feature = "trace")]
    {
        let wave = depth(blocklace, leader)
            .and_then(|round| wave_of_round(round, wavelength))
            .unwrap_or(0);
        let ordered_block_hashes: Vec<String> = state
            .ordered
            .iter()
            .map(|id| trace::hex(&id.content_hash))
            .collect();
        trace::emit(TraceEvent::RunTauOrder(TauOrderEvent {
            node_id: trace::hex(&leader.creator.0),
            wave,
            wavelength,
            latest_leader_hash: trace::hex(&leader.content_hash),
            ordered_block_hashes: ordered_block_hashes.clone(),
            output_len: state.ordered.len(),
        }));
        for (idx, id) in state.ordered.iter().enumerate() {
            trace::emit(TraceEvent::EmitOutput(EmitOutputEvent {
                node_id: trace::hex(&id.creator.0),
                wave,
                block_hash: trace::hex(&id.content_hash),
                output_index: idx,
                output_prefix_hash: trace::output_prefix_hash(&ordered_block_hashes[..=idx]),
            }));
        }
    }
    Ok(state.ordered)
}

/// Return weighted tau across one future-only weight epoch.
///
/// The old table must still finalize `boundary.final_leader` and reproduce its
/// exact sealed prefix. The new table is used only for leaders in waves at or
/// after `effective_wave`. If none is final yet, the old prefix is returned.
/// A new final leader must descend from the sealed leader; a conflicting fork
/// fails closed. This function does not install an epoch or persist its record.
pub fn weighted_tau_after_epoch_boundary<F>(
    blocklace: &Blocklace,
    wavelength: u64,
    old_bonds: &HashMap<NodeId, u64>,
    new_bonds: &HashMap<NodeId, u64>,
    boundary: WeightedEpochBoundary<'_>,
    leader_selection: F,
) -> Result<(Vec<BlockIdentity>, BlockIdentity), WeightedEpochError>
where
    F: Fn(u64) -> Option<NodeId> + Copy,
{
    if old_bonds.len() != new_bonds.len()
        || !old_bonds
            .keys()
            .all(|validator| new_bonds.contains_key(validator))
    {
        return Err(WeightedEpochError::ValidatorSetMismatch);
    }
    let boundary_wave = depth(blocklace, boundary.final_leader)
        .and_then(|round| wave_of_round(round, wavelength))
        .ok_or(WeightedEpochError::InvalidBoundary)?;
    if boundary.effective_wave <= boundary_wave {
        return Err(WeightedEpochError::InvalidBoundary);
    }
    if !weighted_final_leader_for_wave(
        blocklace,
        boundary_wave,
        wavelength,
        old_bonds,
        leader_selection,
    )
    .is_some_and(|leader| leader.same_consensus_identity(boundary.final_leader))
    {
        return Err(WeightedEpochError::BoundaryNotFinal);
    }
    let old_prefix = weighted_tau_at_leader(
        blocklace,
        boundary.final_leader,
        wavelength,
        old_bonds,
        leader_selection,
    )?;
    if old_prefix != boundary.ordered_prefix {
        return Err(WeightedEpochError::PrefixMismatch);
    }

    let Some(latest_leader) =
        latest_weighted_final_leader(blocklace, wavelength, new_bonds, leader_selection)
    else {
        return Ok((old_prefix, boundary.final_leader.clone()));
    };
    let latest_wave = depth(blocklace, &latest_leader)
        .and_then(|round| wave_of_round(round, wavelength))
        .ok_or(WeightedEpochError::LeaderOutsideBoundary)?;
    if latest_wave < boundary.effective_wave {
        return Ok((old_prefix, boundary.final_leader.clone()));
    }

    let mut state = TauState {
        emitted: old_prefix.iter().cloned().collect(),
        ordered: old_prefix,
    };
    weighted_tau_from_epoch_leader(
        blocklace,
        &latest_leader,
        wavelength,
        new_bonds,
        &boundary,
        leader_selection,
        &mut state,
    )?;
    Ok((state.ordered, latest_leader))
}

fn weighted_tau_from_epoch_leader<F>(
    blocklace: &Blocklace,
    leader: &BlockIdentity,
    wavelength: u64,
    bonds: &HashMap<NodeId, u64>,
    boundary: &WeightedEpochBoundary<'_>,
    leader_selection: F,
    state: &mut TauState,
) -> Result<(), WeightedEpochError>
where
    F: Fn(u64) -> Option<NodeId> + Copy,
{
    let current_wave = depth(blocklace, leader)
        .and_then(|round| wave_of_round(round, wavelength))
        .ok_or(WeightedEpochError::LeaderOutsideBoundary)?;
    if current_wave < boundary.effective_wave || !blocklace.precedes(boundary.final_leader, leader)
    {
        return Err(WeightedEpochError::LeaderOutsideBoundary);
    }
    let current_block = blocklace
        .get(leader)
        .ok_or(WeightedEpochError::LeaderOutsideBoundary)?;

    for wave in (boundary.effective_wave..current_wave).rev() {
        let Some(previous) =
            weighted_final_leader_for_wave(blocklace, wave, wavelength, bonds, leader_selection)
        else {
            continue;
        };
        let Some(previous_block) = blocklace.get(&previous) else {
            continue;
        };
        if weighted_ratifies(blocklace, &current_block, &previous_block, bonds) {
            weighted_tau_from_epoch_leader(
                blocklace,
                &previous,
                wavelength,
                bonds,
                boundary,
                leader_selection,
                state,
            )?;
            break;
        }
    }

    let newly_approved: HashSet<Block> = approved_blocks_for_leader(blocklace, leader)
        .into_iter()
        .filter(|block| !state.emitted.contains(&block.identity.consensus_identity()))
        .collect();
    for id in xsort(&newly_approved)? {
        if state.emitted.insert(id.clone()) {
            state.ordered.push(id);
        }
    }
    Ok(())
}

/// Cached variant of [`weighted_tau`].
///
/// Reuses previous-final-leader lookups and full ordered outputs across
/// repeated calls. Per-leader approved sets and sorted fragments are recomputed
/// rather than retained, which keeps memory linear in the history. Cache
/// entries are invalidated automatically when the blocklace changes.
pub fn weighted_tau_with_cache<F>(
    blocklace: &Blocklace,
    wavelength: u64,
    bonds: &HashMap<NodeId, u64>,
    leader_selection_id: u64,
    leader_selection: F,
    cache: &mut OrderingCache,
) -> Result<Vec<BlockIdentity>, OrderingError>
where
    F: Fn(u64) -> Option<NodeId> + Copy,
{
    match blocklace.checkpoint_origin() {
        Some(CheckpointOrigin::PaperFinal) => {
            return Err(OrderingError::IncompatibleCheckpointRule {
                checkpoint_origin: CheckpointOrigin::PaperFinal,
                requested_rule: FinalityRule::Weighted,
            });
        }
        Some(CheckpointOrigin::Explicit) => {
            return Err(OrderingError::ExplicitCheckpointCannotProveFinality);
        }
        _ => {}
    }

    sync_cache_generation(blocklace, cache);

    let Some(latest_leader) =
        latest_weighted_final_leader(blocklace, wavelength, bonds, leader_selection)
    else {
        return Ok(Vec::new());
    };

    let weights = WeightSnapshot::from_bonds(bonds);
    let key = WeightedTauOutputCacheKey {
        latest_leader: latest_leader.clone(),
        wavelength,
        weight_snapshot: weights.clone(),
        leader_selection_id,
    };
    if let Some(ordered) = cache.weighted_tau_output_by_latest_leader.get(&key) {
        return ordered.clone();
    }

    let config = WeightedTauConfig {
        wavelength,
        bonds,
        weights: &weights,
        leader_selection_id,
        leader_selection,
    };
    let mut state = TauState {
        emitted: BTreeSet::new(),
        ordered: Vec::new(),
    };
    let ordered = match weighted_tau_from_leader_cached(
        blocklace,
        &latest_leader,
        &config,
        cache,
        &mut state,
    ) {
        Ok(()) => Ok(state.ordered),
        Err(err) => Err(err),
    };
    cache
        .weighted_tau_output_by_latest_leader
        .insert(key, ordered.clone());
    ordered
}

/// Extend a previously computed weighted-tau prefix when its final leader is
/// still on the current weighted-final leader chain.
///
/// `None` means that the prefix cannot be verified as a prefix of the current
/// leader chain and the caller must use [`weighted_tau_with_cache`].
pub fn weighted_tau_suffix_with_cache<F>(
    blocklace: &Blocklace,
    context: WeightedTauSuffixContext<'_, F>,
    previous_anchor: &BlockIdentity,
    previous_prefix: &[BlockIdentity],
    cache: &mut OrderingCache,
) -> Result<Option<(Vec<BlockIdentity>, BlockIdentity)>, OrderingError>
where
    F: Fn(u64) -> Option<NodeId> + Copy,
{
    sync_cache_generation(blocklace, cache);

    if !previous_prefix
        .last()
        .is_some_and(|last| last.same_consensus_identity(previous_anchor))
    {
        return Ok(None);
    }

    let WeightedTauSuffixContext {
        wavelength,
        bonds,
        leader_selection_id,
        leader_selection,
    } = context;

    let Some(anchor_round) = depth(blocklace, previous_anchor) else {
        return Ok(None);
    };
    let Some(anchor_wave) = wave_of_round(anchor_round, wavelength) else {
        return Ok(None);
    };
    if weighted_final_leader_for_wave(blocklace, anchor_wave, wavelength, bonds, leader_selection)
        .is_none_or(|leader| !leader.same_consensus_identity(previous_anchor))
    {
        return Ok(None);
    }

    let Some(latest_leader) =
        latest_weighted_final_leader(blocklace, wavelength, bonds, leader_selection)
    else {
        return Ok(None);
    };

    let weights = WeightSnapshot::from_bonds(bonds);
    let config = WeightedTauConfig {
        wavelength,
        bonds,
        weights: &weights,
        leader_selection_id,
        leader_selection,
    };
    let mut state = TauState {
        emitted: previous_prefix
            .iter()
            .map(BlockIdentity::consensus_identity)
            .collect(),
        ordered: previous_prefix
            .iter()
            .map(BlockIdentity::consensus_identity)
            .collect(),
    };

    if !weighted_tau_suffix_from_leader_cached(
        blocklace,
        &latest_leader,
        &config,
        cache,
        previous_anchor,
        &mut state,
    )? {
        return Ok(None);
    }

    Ok(Some((state.ordered, latest_leader)))
}

fn tau_from_leader<F>(
    blocklace: &Blocklace,
    leader: &BlockIdentity,
    config: &TauConfig<F>,
    state: &mut TauState,
) -> Result<(), OrderingError>
where
    F: Fn(u64) -> Option<NodeId> + Copy,
{
    if emit_checkpoint_prefix(blocklace, leader, state) {
        return Ok(());
    }

    if let Some(previous) = previous_final_leader(
        blocklace,
        leader,
        config.wavelength,
        config.n,
        config.f,
        config.leader_selection,
    ) {
        tau_from_leader(blocklace, &previous, config, state)?;
    } else if let Some(checkpoint) = checkpoint_predecessor(blocklace, FinalityRule::Paper, leader)
    {
        emit_checkpoint_prefix(blocklace, checkpoint, state);
    }

    let newly_approved: HashSet<Block> = approved_blocks_for_leader(blocklace, leader)
        .into_iter()
        .filter(|block| !state.emitted.contains(&block.identity.consensus_identity()))
        .collect();

    for id in xsort(&newly_approved)? {
        if state.emitted.insert(id.clone()) {
            state.ordered.push(id);
        }
    }

    Ok(())
}

fn tau_from_leader_cached<F>(
    blocklace: &Blocklace,
    leader: &BlockIdentity,
    config: &TauConfig<F>,
    cache: &mut OrderingCache,
    state: &mut TauState,
) -> Result<(), OrderingError>
where
    F: Fn(u64) -> Option<NodeId> + Copy,
{
    if emit_checkpoint_prefix(blocklace, leader, state) {
        return Ok(());
    }

    if let Some(previous) = previous_final_leader_cached(blocklace, leader, config, cache) {
        tau_from_leader_cached(blocklace, &previous, config, cache, state)?;
    } else if let Some(checkpoint) = checkpoint_predecessor(blocklace, FinalityRule::Paper, leader)
    {
        emit_checkpoint_prefix(blocklace, checkpoint, state);
    }

    for id in sorted_approved_fragment(blocklace, leader, cache)? {
        if state.emitted.insert(id.clone()) {
            state.ordered.push(id);
        }
    }

    Ok(())
}

fn weighted_tau_from_leader<'a, F>(
    blocklace: &Blocklace,
    leader: &BlockIdentity,
    config: &WeightedTauConfig<'a, F>,
    state: &mut TauState,
) -> Result<(), OrderingError>
where
    F: Fn(u64) -> Option<NodeId> + Copy,
{
    if emit_weighted_checkpoint_prefix(blocklace, leader, state) {
        return Ok(());
    }

    if let Some(previous) = weighted_previous_final_leader(
        blocklace,
        leader,
        config.wavelength,
        config.bonds,
        config.leader_selection,
    ) {
        weighted_tau_from_leader(blocklace, &previous, config, state)?;
    } else if let Some(checkpoint) =
        checkpoint_predecessor(blocklace, FinalityRule::Weighted, leader)
    {
        emit_weighted_checkpoint_prefix(blocklace, checkpoint, state);
    }

    let newly_approved: HashSet<Block> = approved_blocks_for_leader(blocklace, leader)
        .into_iter()
        .filter(|block| !state.emitted.contains(&block.identity.consensus_identity()))
        .collect();

    for id in xsort(&newly_approved)? {
        if state.emitted.insert(id.clone()) {
            state.ordered.push(id);
        }
    }

    Ok(())
}

fn weighted_tau_from_leader_cached<'a, F>(
    blocklace: &Blocklace,
    leader: &BlockIdentity,
    config: &WeightedTauConfig<'a, F>,
    cache: &mut OrderingCache,
    state: &mut TauState,
) -> Result<(), OrderingError>
where
    F: Fn(u64) -> Option<NodeId> + Copy,
{
    if emit_weighted_checkpoint_prefix(blocklace, leader, state) {
        return Ok(());
    }

    if let Some(previous) = weighted_previous_final_leader_cached(blocklace, leader, config, cache)
    {
        weighted_tau_from_leader_cached(blocklace, &previous, config, cache, state)?;
    } else if let Some(checkpoint) =
        checkpoint_predecessor(blocklace, FinalityRule::Weighted, leader)
    {
        emit_weighted_checkpoint_prefix(blocklace, checkpoint, state);
    }

    for id in sorted_approved_fragment(blocklace, leader, cache)? {
        if state.emitted.insert(id.clone()) {
            state.ordered.push(id);
        }
    }

    Ok(())
}

fn weighted_tau_suffix_from_leader_cached<'a, F>(
    blocklace: &Blocklace,
    leader: &BlockIdentity,
    config: &WeightedTauConfig<'a, F>,
    cache: &mut OrderingCache,
    previous_anchor: &BlockIdentity,
    state: &mut TauState,
) -> Result<bool, OrderingError>
where
    F: Fn(u64) -> Option<NodeId> + Copy,
{
    if leader.same_consensus_identity(previous_anchor) {
        return Ok(true);
    }

    if emit_weighted_checkpoint_prefix(blocklace, leader, state) {
        return Ok(false);
    }

    let reaches_previous_anchor = if let Some(previous) =
        weighted_previous_final_leader_cached(blocklace, leader, config, cache)
    {
        weighted_tau_suffix_from_leader_cached(
            blocklace,
            &previous,
            config,
            cache,
            previous_anchor,
            state,
        )?
    } else {
        false
    };
    if !reaches_previous_anchor {
        return Ok(false);
    }

    for id in sorted_approved_fragment(blocklace, leader, cache)? {
        if state.emitted.insert(id.clone()) {
            state.ordered.push(id);
        }
    }

    Ok(true)
}

fn emit_checkpoint_prefix(
    blocklace: &Blocklace,
    leader: &BlockIdentity,
    state: &mut TauState,
) -> bool {
    if blocklace.trusted_checkpoint(FinalityRule::Paper) != Some(leader)
        || blocklace.checkpoint_order_prefix().is_empty()
    {
        return false;
    }

    for id in blocklace.checkpoint_order_prefix() {
        let id = id.consensus_identity();
        if state.emitted.insert(id.clone()) {
            state.ordered.push(id);
        }
    }

    true
}

fn emit_weighted_checkpoint_prefix(
    blocklace: &Blocklace,
    leader: &BlockIdentity,
    state: &mut TauState,
) -> bool {
    if blocklace.trusted_checkpoint(FinalityRule::Weighted) != Some(leader)
        || blocklace.checkpoint_weighted_order_prefix().is_empty()
    {
        return false;
    }

    for id in blocklace.checkpoint_weighted_order_prefix() {
        let id = id.consensus_identity();
        if state.emitted.insert(id.clone()) {
            state.ordered.push(id);
        }
    }

    true
}

fn checkpoint_predecessor<'a>(
    blocklace: &'a Blocklace,
    rule: FinalityRule,
    leader: &BlockIdentity,
) -> Option<&'a BlockIdentity> {
    let checkpoint = blocklace.trusted_checkpoint(rule)?;
    if checkpoint == leader || !blocklace.precedes(checkpoint, leader) {
        return None;
    }

    Some(checkpoint)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: u8) -> NodeId {
        NodeId(vec![id])
    }

    fn block(seed: u8) -> BlockIdentity {
        let mut content_hash = [0u8; 32];
        content_hash[0] = seed;
        BlockIdentity {
            content_hash,
            creator: node(seed),
            signature: vec![],
        }
    }

    fn table(entries: &[(u8, u64)]) -> HashMap<NodeId, u64> {
        entries
            .iter()
            .map(|(id, weight)| (node(*id), *weight))
            .collect()
    }

    #[test]
    fn cache_invalidates_when_switching_between_same_generation_mirrors() {
        let mut first = Blocklace::new();
        first
            .commit_validated(
                block(1),
                crate::types::BlockContent {
                    payload: vec![1],
                    predecessors: HashSet::new(),
                },
            )
            .expect("first mirror block should commit");

        let mut second = Blocklace::new();
        second
            .commit_validated(
                block(2),
                crate::types::BlockContent {
                    payload: vec![2],
                    predecessors: HashSet::new(),
                },
            )
            .expect("second mirror block should commit");

        assert_eq!(first.generation(), second.generation());
        assert_eq!(first.dom().len(), second.dom().len());

        let mut cache = OrderingCache::default();
        sync_cache_generation(&first, &mut cache);
        cache.tau_output_by_latest_leader.insert(
            TauOutputCacheKey {
                latest_leader: block(1),
                wavelength: 3,
                n: 4,
                f: 1,
                leader_selection_id: 0,
            },
            Ok(vec![block(1)]),
        );

        sync_cache_generation(&second, &mut cache);

        assert!(
            cache.tau_output_by_latest_leader.is_empty(),
            "entries computed against another same-generation mirror must be discarded"
        );
        assert_eq!(cache.generation(), second.generation());
    }

    /// Two different weight tables forced to share a fingerprint, since a
    /// real collision is impractical to find by search.
    fn colliding_pair() -> (WeightSnapshot, WeightSnapshot) {
        // Same total, different distribution: these can finalize different
        // leaders and so order differently.
        let even = WeightSnapshot::from_bonds(&table(&[(1, 100), (2, 100), (3, 100)]));
        let skewed = WeightSnapshot::from_bonds_with_id(
            &table(&[(1, 150), (2, 75), (3, 75)]),
            even.id().clone(),
        );

        assert_eq!(even.id(), skewed.id(), "collision was not forced");
        assert_ne!(even, skewed, "the two tables must still differ");
        (even, skewed)
    }

    #[test]
    fn colliding_snapshots_keep_separate_weighted_tau_entries() {
        let (even, skewed) = colliding_pair();

        let key_even = WeightedTauOutputCacheKey {
            latest_leader: block(1),
            wavelength: 3,
            weight_snapshot: even,
            leader_selection_id: 0,
        };
        let key_skewed = WeightedTauOutputCacheKey {
            weight_snapshot: skewed,
            ..key_even.clone()
        };

        assert_ne!(
            key_even, key_skewed,
            "equal ids must not make the keys equal"
        );

        let mut cache: HashMap<
            WeightedTauOutputCacheKey,
            Result<Vec<BlockIdentity>, OrderingError>,
        > = HashMap::new();

        cache.insert(key_even.clone(), Ok(vec![block(1)]));
        assert!(
            !cache.contains_key(&key_skewed),
            "the skewed table must not read the even table's ordering"
        );

        cache.insert(key_skewed.clone(), Ok(vec![block(2)]));
        assert_eq!(cache.get(&key_even), Some(&Ok(vec![block(1)])));
        assert_eq!(cache.get(&key_skewed), Some(&Ok(vec![block(2)])));
        assert_eq!(cache.len(), 2, "both entries must coexist");
    }

    #[test]
    fn colliding_snapshots_keep_separate_previous_leader_entries() {
        let (even, skewed) = colliding_pair();

        let key_even = WeightedPreviousLeaderCacheKey {
            current_leader: block(1),
            wavelength: 3,
            weight_snapshot: even,
            leader_selection_id: 0,
        };
        let key_skewed = WeightedPreviousLeaderCacheKey {
            weight_snapshot: skewed,
            ..key_even.clone()
        };

        assert_ne!(key_even, key_skewed);

        let mut cache: HashMap<WeightedPreviousLeaderCacheKey, Option<BlockIdentity>> =
            HashMap::new();

        cache.insert(key_even.clone(), Some(block(1)));
        assert!(
            !cache.contains_key(&key_skewed),
            "the skewed table must not read the even table's previous leader"
        );

        cache.insert(key_skewed.clone(), Some(block(2)));
        assert_eq!(cache.get(&key_even), Some(&Some(block(1))));
        assert_eq!(cache.get(&key_skewed), Some(&Some(block(2))));
        assert_eq!(cache.len(), 2);
    }
}
