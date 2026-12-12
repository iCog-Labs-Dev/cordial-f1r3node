//! Live PoR shadow host. Cordial remains the source of membership and finality.
//! Optional local rating exchange writes signed envelopes to a shared directory.
//!
//! The entire blocklace is replayed on startup because ingress is process-local.
//! A retained finalized prefix is checked before a recovered view is published.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use casper::rust::util::bonds_parser::BondsParser;
use cordial_miners_core::{Block, NodeId, types::BlockIdentity};
use cordial_por::{
    CHECKPOINT_REPUTATION_BLOCK_VERSION, PorConfig, ReputationState, authorized_validator_weights,
};
use serde::{Deserialize, Serialize};

use crate::{
    grpc_ingest::BlocklaceAdapter,
    live_grpc::{
        LiveGrpcBlockClient, reconcile_trusted_predecessor_creators,
        trusted_block_from_light_block_info_with_options,
    },
    live_ingress::{LiveIngress, PorWeightActivationError},
    ordered_output::OrderedFinalizedOutput,
    shard_conf::CasperShardConf,
    snapshot::CORDIAL_WAVELENGTH,
};

use super::{
    activation::PorWeightActivationRecord,
    checkpoint_ratings::{
        close_checkpoint_rating_exchange_if_complete, stage_local_checkpoint_rating_batch,
    },
    epoch_policy::PorWeightEpochPolicy,
    finality::{
        finalized_output_for_wave, finalized_prefix_checkpoint, finalized_wave_from_output,
    },
    leader_schedule::ReputationThreshold,
    local_ratings::{
        RatingExchangeProgress, close_rating_exchange_if_complete, observe_rating_exchange,
        stage_local_rating_batch,
    },
    rating_key::load_bonded_rating_key,
    runtime::{PorRuntime, PorRuntimeError},
    transition::{apply_completed_reputation_round, stage_completed_checkpoint_round},
    transport::{file_exchange::FileRatingExchange, outbox::RatingOutbox},
};

const REPLAY_PROGRESS_LOG_INTERVAL: Duration = Duration::from_secs(30);
const STATUS_FILE: &str = "shadow-status.json";

struct PassthroughAdapter;

impl BlocklaceAdapter<BlockIdentity> for PassthroughAdapter {
    fn on_block(&mut self, _block: Block) -> Result<()> {
        Ok(())
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ShadowLeaderComparisonPolicy {
    pub schedule_length: usize,
    pub candidate_threshold: ReputationThreshold,
}

/// Configuration for one observer. The bonds file is the node's authorized set.
#[derive(Debug, Clone)]
pub struct ShadowConfig {
    pub grpc_url: String,
    pub bonds_file: PathBuf,
    pub validator_rating_key_file: Option<PathBuf>,
    pub stage_local_ratings: bool,
    pub rating_exchange_dir: Option<PathBuf>,
    pub commit_complete_ratings: bool,
    pub checkpoint_ratings: bool,
    /// Fixed number of waves from the rating source to the weight cutover.
    pub checkpoint_epoch_delay_waves: Option<u64>,
    /// Compare the active round-robin leader with a bounded PoR weighted-fair
    /// candidate policy without changing consensus behavior.
    pub leader_comparison_policy: Option<ShadowLeaderComparisonPolicy>,
    pub data_dir: PathBuf,
    pub shard_id: String,
    pub height_batch_size: i64,
    pub poll_interval: Duration,
}

/// Machine-readable local status, atomically replaced after every successful poll.
/// The finalized hashes are retained to prove the complete prefix after restart.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShadowSourceCheckpoint {
    pub por_round: u64,
    pub finalized_prefix_len: u64,
    pub prefix_hash: String,
    pub terminal_block_hash: String,
}

/// A complete, replay-audited PoR result before local weight activation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShadowCandidate {
    pub por_round: u64,
    pub source: ShadowSourceCheckpoint,
    pub checkpoint_hash: String,
    pub weight_commitment: String,
    pub weights: BTreeMap<String, u64>,
}

/// One ranked PoR leader candidate published for comparison.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShadowLeaderCandidate {
    pub node_id: String,
    pub reputation: u64,
}

/// Non-authoritative leader comparison for one finalized wave.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShadowLeaderComparison {
    pub wave: u64,
    pub schedule_length: usize,
    #[serde(default)]
    pub candidate_threshold_numerator: Option<u64>,
    #[serde(default)]
    pub candidate_threshold_denominator: Option<u64>,
    #[serde(default)]
    pub candidates: Vec<ShadowLeaderCandidate>,
    pub round_robin_leader: Option<String>,
    pub por_weighted_fair_leader: Option<String>,
    pub differs: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShadowStatus {
    pub schema_version: u16,
    pub shadow_mode: bool,
    /// Bonded validator identity validated for future local rating production.
    #[serde(default)]
    pub configured_rating_rater: Option<String>,
    pub active_por_round: u64,
    /// Audited reputation checkpoint for the active round; absent at genesis.
    #[serde(default)]
    pub active_por_checkpoint: Option<String>,
    /// Deterministic next source window, reported for inspection only.
    #[serde(default)]
    pub next_por_source_checkpoint: Option<ShadowSourceCheckpoint>,
    /// Complete checkpoint result, reported even when activation is deferred.
    #[serde(default)]
    pub candidate: Option<ShadowCandidate>,
    pub weight_commitment: String,
    pub weights: BTreeMap<String, u64>,
    pub finalized_anchor: Option<String>,
    /// Latest Cordial wave observed as finalized; this is not a committed PoR round.
    #[serde(default)]
    pub observed_finalized_wave: Option<u64>,
    /// Optional comparison only; neither value changes consensus behavior.
    #[serde(default)]
    pub leader_comparison: Option<ShadowLeaderComparison>,
    pub finalized_hashes: Vec<String>,
    pub mirrored_blocks: usize,
    pub source_height: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct StatusSummary {
    active_por_round: u64,
    weight_commitment: String,
    weight_count: usize,
    finalized_anchor: Option<String>,
    finalized_count: usize,
    mirrored_blocks: usize,
    source_height: i64,
}

impl From<&ShadowStatus> for StatusSummary {
    fn from(status: &ShadowStatus) -> Self {
        Self {
            active_por_round: status.active_por_round,
            weight_commitment: status.weight_commitment.clone(),
            weight_count: status.weights.len(),
            finalized_anchor: status.finalized_anchor.clone(),
            finalized_count: status.finalized_hashes.len(),
            mirrored_blocks: status.mirrored_blocks,
            source_height: status.source_height,
        }
    }
}

fn log_status_if_changed(status: &ShadowStatus, previous: &mut Option<StatusSummary>) {
    let summary = StatusSummary::from(status);
    if previous.as_ref() == Some(&summary) {
        return;
    }
    tracing::info!(
        active_por_round = summary.active_por_round,
        weight_commitment = %summary.weight_commitment,
        weight_count = summary.weight_count,
        finalized_count = summary.finalized_count,
        finalized_anchor = summary.finalized_anchor.as_deref().unwrap_or("none"),
        mirrored_blocks = summary.mirrored_blocks,
        source_height = summary.source_height,
        "PoR shadow status"
    );
    *previous = Some(summary);
}

fn poll_has_replay_progress(scanned_height: Option<i64>, head: i64) -> bool {
    scanned_height.map_or(true, |height| head > height)
}

fn replay_progress_due(
    last_logged: std::time::Instant,
    now: std::time::Instant,
    scanned_height: i64,
    head: i64,
) -> bool {
    scanned_height < head && now.duration_since(last_logged) >= REPLAY_PROGRESS_LOG_INTERVAL
}

impl ShadowStatus {
    fn from_runtime(
        runtime: &PorRuntime<PassthroughAdapter>,
        output: &OrderedFinalizedOutput,
        rating_rater: Option<&str>,
        source_height: i64,
        leader_comparison_policy: Option<ShadowLeaderComparisonPolicy>,
    ) -> Result<Self> {
        let legacy_record = runtime
            .state()
            .activated_weight_record()?
            .context("PoR genesis projection was not activated")?;
        let active_epoch = runtime.active_future_epoch();
        let active_weights = active_epoch.map(|record| record.new_weights());
        let prior_weights = active_epoch.map(|record| record.old_weights());
        let selected_weights = active_weights
            .as_ref()
            .unwrap_or_else(|| legacy_record.weights());
        let weights = selected_weights
            .iter()
            .map(|(node, weight)| (hex::encode(&node.0), *weight))
            .collect();
        let observed_finalized_wave =
            finalized_wave_from_output(runtime.ingress().blocklace(), output)?;
        let leader_comparison = match (leader_comparison_policy, observed_finalized_wave) {
            (Some(policy), Some(wave)) => {
                let current_weights = prior_weights
                    .as_ref()
                    .unwrap_or_else(|| legacy_record.weights());
                let future_weights = active_epoch
                    .zip(active_weights.as_ref())
                    .map(|(record, weights)| (weights, record.effective_wave()));
                let (comparison_weights, effective_wave) =
                    leader_comparison_snapshot(current_weights, future_weights, wave);
                let comparison = super::leader_schedule::compare_leader_selection(
                    comparison_weights,
                    effective_wave,
                    wave,
                    policy.schedule_length,
                    policy.candidate_threshold,
                )?;
                let differs = comparison.differs();
                Some(ShadowLeaderComparison {
                    wave,
                    schedule_length: policy.schedule_length,
                    candidate_threshold_numerator: Some(policy.candidate_threshold.numerator()),
                    candidate_threshold_denominator: Some(policy.candidate_threshold.denominator()),
                    candidates: comparison
                        .por_leader_candidates
                        .into_iter()
                        .map(|candidate| ShadowLeaderCandidate {
                            node_id: hex::encode(candidate.node_id.0),
                            reputation: candidate.reputation,
                        })
                        .collect(),
                    round_robin_leader: comparison
                        .round_robin_leader
                        .map(|leader| hex::encode(leader.0)),
                    por_weighted_fair_leader: comparison
                        .por_weighted_fair_leader
                        .map(|leader| hex::encode(leader.0)),
                    differs,
                })
            }
            _ => None,
        };
        let next_round = runtime
            .state()
            .state()?
            .round()
            .checked_add(1)
            .context("PoR round overflow")?;
        let next_por_source_checkpoint =
            finalized_prefix_checkpoint(output, next_round)?.map(|checkpoint| {
                ShadowSourceCheckpoint {
                    por_round: checkpoint.por_round,
                    finalized_prefix_len: checkpoint.finalized_prefix_len,
                    prefix_hash: hex::encode(checkpoint.prefix_hash),
                    terminal_block_hash: hex::encode(checkpoint.terminal_block.content_hash),
                }
            });
        Ok(Self {
            schema_version: 1,
            shadow_mode: true,
            configured_rating_rater: rating_rater.map(str::to_owned),
            active_por_round: active_epoch.map_or(legacy_record.reputation_round(), |record| {
                record.por_round()
            }),
            active_por_checkpoint: active_epoch
                .map(|record| hex::encode(record.reputation_checkpoint_hash()))
                .or_else(|| legacy_record.checkpoint_hash().map(hex::encode)),
            next_por_source_checkpoint,
            candidate: None,
            weight_commitment: hex::encode(
                active_epoch.map_or(legacy_record.weights_commitment(), |record| {
                    record.new_weights_commitment()
                }),
            ),
            weights,
            finalized_anchor: output.anchor_hash().map(hex::encode),
            observed_finalized_wave,
            leader_comparison,
            finalized_hashes: output.block_hashes().into_iter().map(hex::encode).collect(),
            mirrored_blocks: output.total_mirrored_blocks,
            source_height,
        })
    }

    fn validate_recovered(&self, recovered: &Self) -> Result<()> {
        ensure!(
            self.schema_version == 1 && self.shadow_mode,
            "unsupported shadow status"
        );
        self.validate_configured_rater(recovered.configured_rating_rater.as_deref())?;
        ensure!(
            recovered
                .finalized_hashes
                .starts_with(&self.finalized_hashes),
            "replayed Cordial finalized output changed or lost its durable prefix"
        );
        if let Some(previous_wave) = self.observed_finalized_wave {
            let recovered_wave = recovered
                .observed_finalized_wave
                .context("replayed Cordial final leader disappeared")?;
            ensure!(
                recovered_wave >= previous_wave,
                "replayed Cordial finalized wave regressed"
            );
            if recovered_wave == previous_wave {
                ensure!(
                    recovered.finalized_anchor == self.finalized_anchor,
                    "replayed Cordial final leader changed within the same wave"
                );
            }
        }
        ensure!(
            recovered.active_por_round >= self.active_por_round,
            "recovered PoR activation regressed"
        );
        if recovered.active_por_round == self.active_por_round {
            ensure!(
                recovered.weight_commitment == self.weight_commitment
                    && recovered.weights == self.weights,
                "recovered PoR projection differs from the previous publication"
            );
            if let Some(checkpoint) = &self.active_por_checkpoint {
                ensure!(
                    recovered.active_por_checkpoint.as_ref() == Some(checkpoint),
                    "recovered PoR checkpoint differs from the previous publication"
                );
            }
            if let (Some(previous), Some(current)) = (&self.candidate, &recovered.candidate)
                && previous.por_round == current.por_round
            {
                ensure!(
                    previous == current,
                    "recovered PoR checkpoint candidate differs from the previous publication"
                );
            }
            if recovered.observed_finalized_wave == self.observed_finalized_wave
                && let Some(previous) = &self.leader_comparison
                && (previous.candidate_threshold_numerator.is_some()
                    || previous.candidate_threshold_denominator.is_some())
            {
                ensure!(
                    previous.candidate_threshold_numerator.is_some()
                        && previous.candidate_threshold_denominator.is_some(),
                    "retained PoR leader comparison has an incomplete candidate threshold"
                );
                ensure!(
                    recovered.leader_comparison.as_ref() == Some(previous),
                    "recovered PoR leader comparison differs from the previous publication"
                );
            }
        }
        Ok(())
    }

    fn validate_configured_rater(&self, rater: Option<&str>) -> Result<()> {
        if let Some(previous_rater) = &self.configured_rating_rater {
            ensure!(
                rater == Some(previous_rater.as_str()),
                "configured PoR rating rater changed for this data directory"
            );
        }
        Ok(())
    }
}

fn leader_comparison_snapshot<'a>(
    current_weights: &'a HashMap<NodeId, u64>,
    future_epoch: Option<(&'a HashMap<NodeId, u64>, u64)>,
    observed_wave: u64,
) -> (&'a HashMap<NodeId, u64>, u64) {
    match future_epoch {
        Some((future_weights, effective_wave)) if observed_wave >= effective_wave => {
            (future_weights, effective_wave)
        }
        _ => (current_weights, 0),
    }
}

fn load_bonds(path: &Path) -> Result<HashMap<NodeId, u64>> {
    let parsed = BondsParser::parse(path)
        .with_context(|| format!("failed to parse bonds file {}", path.display()))?;
    let mut bonds = HashMap::new();
    for (key, stake) in parsed {
        if stake > 0 {
            let previous = bonds.insert(NodeId(key.bytes.to_vec()), stake as u64);
            ensure!(
                previous.is_none(),
                "duplicate active validator in bonds file"
            );
        }
    }
    ensure!(!bonds.is_empty(), "bonds file has no active validators");
    Ok(bonds)
}

fn initial_state(bonds: &HashMap<NodeId, u64>, config: &PorConfig) -> ReputationState {
    let mut state = ReputationState::new(0);
    for node in bonds.keys() {
        state.set_reputation(node.clone(), config.initial_reputation);
    }
    state
}

fn status_path(data_dir: &Path) -> PathBuf {
    data_dir.join("por").join(STATUS_FILE)
}

fn read_status(path: &Path) -> Result<Option<ShadowStatus>> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .context("invalid retained shadow status")
            .map(Some),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("reading {}", path.display())),
    }
}

fn write_status(path: &Path, status: &ShadowStatus) -> Result<()> {
    let temporary = path.with_extension("json.tmp");
    let bytes = serde_json::to_vec_pretty(status)?;
    let mut file = File::create(&temporary)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    fs::rename(&temporary, path)?;
    File::open(path.parent().context("status path has no parent")?)?.sync_all()?;
    Ok(())
}

fn validate_config(config: &ShadowConfig) -> Result<()> {
    ensure!(!config.grpc_url.is_empty(), "gRPC URL must not be empty");
    ensure!(!config.shard_id.is_empty(), "shard ID must not be empty");
    ensure!(
        config.height_batch_size > 0,
        "height batch size must be positive"
    );
    ensure!(
        !config.poll_interval.is_zero(),
        "poll interval must be positive"
    );
    ensure!(
        !config.stage_local_ratings || config.validator_rating_key_file.is_some(),
        "staging local PoR ratings requires a validator rating key file"
    );
    ensure!(
        config.rating_exchange_dir.is_none() || config.stage_local_ratings,
        "PoR rating exchange requires local rating staging"
    );
    ensure!(
        !config.commit_complete_ratings || config.rating_exchange_dir.is_some(),
        "committing complete PoR ratings requires a rating exchange directory"
    );
    ensure!(
        !config.checkpoint_ratings || config.rating_exchange_dir.is_some(),
        "checkpoint ratings require a rating exchange directory and a validator key"
    );
    ensure!(
        config.checkpoint_epoch_delay_waves.is_none()
            || (config.checkpoint_ratings && config.commit_complete_ratings),
        "checkpoint epoch delay requires committed checkpoint ratings"
    );
    if let Some(delay) = config.checkpoint_epoch_delay_waves {
        PorWeightEpochPolicy::new(delay)?;
    }
    if let Some(policy) = config.leader_comparison_policy {
        ensure!(
            policy.schedule_length > 0,
            "leader comparison schedule must not be empty"
        );
        ensure!(
            policy.schedule_length <= super::leader_schedule::MAX_POR_LEADER_SCHEDULE_LENGTH,
            "leader comparison schedule exceeds the maximum of {}",
            super::leader_schedule::MAX_POR_LEADER_SCHEDULE_LENGTH
        );
    }
    Ok(())
}

/// Resident set size in MiB (Linux only; 0 where `/proc` is unavailable).
fn rss_mib() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmRSS:"))
                .and_then(|l| l.split_whitespace().nth(1)?.parse::<u64>().ok())
        })
        .map_or(0, |kib| kib / 1024)
}

/// Run until stopped. Transport errors retry; invalid evidence and prefix drift fail closed.
#[allow(clippy::collapsible_if)]
pub async fn run_shadow(config: ShadowConfig) -> Result<()> {
    validate_config(&config)?;
    let bonds = load_bonds(&config.bonds_file)?;
    let rating_key = config
        .validator_rating_key_file
        .as_ref()
        .map(|path| load_bonded_rating_key(path, &bonds))
        .transpose()?;
    let rating_outbox = config
        .stage_local_ratings
        .then(|| RatingOutbox::open(&config.data_dir))
        .transpose()?;
    let rating_exchange = config
        .rating_exchange_dir
        .as_ref()
        .map(|root| FileRatingExchange::open(root, config.shard_id.as_bytes()))
        .transpose()?;
    let authorized_raters: HashSet<NodeId> = bonds.keys().cloned().collect();
    let configured_rating_rater = rating_key
        .as_ref()
        .map(|signer| hex::encode(&signer.rater().0));
    let por_config = PorConfig::default();
    let ingress = LiveIngress::with_consensus_view(
        PassthroughAdapter,
        bonds.clone(),
        CasperShardConf {
            shard_name: config.shard_id.clone(),
            max_number_of_parents: 16,
            fault_tolerance_threshold: 0.333,
            deploy_lifespan: 50,
            min_phlo_price: 1,
            ..CasperShardConf::default()
        },
        &config.shard_id,
    );
    // This restores the durable projection before any live block or finality work.
    let mut runtime = PorRuntime::open(
        &config.data_dir,
        initial_state(&bonds, &por_config),
        ingress,
        por_config,
        config.shard_id.as_bytes(),
        CORDIAL_WAVELENGTH,
    )?;
    if let Some(block) = runtime.state().state()?.latest_block() {
        let is_checkpoint = block.header.version == CHECKPOINT_REPUTATION_BLOCK_VERSION;
        ensure!(
            is_checkpoint == config.checkpoint_ratings || !config.stage_local_ratings,
            "rating mode conflicts with the committed PoR history; use the matching mode or a fresh data directory"
        );
    }
    let path = status_path(&config.data_dir);
    let previous = read_status(&path)?;
    if let Some(previous) = &previous {
        previous.validate_configured_rater(configured_rating_rater.as_deref())?;
    }
    let mut scanned_height: Option<i64> = None;
    let mut last_replay_progress_log = std::time::Instant::now();
    let mut known_creators: HashMap<[u8; 32], NodeId> = HashMap::new();
    let mut client: Option<LiveGrpcBlockClient> = None;
    let mut last_logged_summary = None;
    let mut last_logged_rating_wave: Option<u64> = None;
    let mut last_logged_exchange_progress: Option<RatingExchangeProgress> = None;
    let mut last_logged_candidate_checkpoint: Option<[u8; 32]> = None;
    let mut last_logged_deferred_wave: Option<u64> = None;
    let mut last_logged_checkpoint_round: Option<u64> = None;
    let mut last_logged_deferred_checkpoint: Option<[u8; 32]> = None;
    let mut last_logged_waiting_checkpoint: Option<u64> = None;

    loop {
        if client.is_none() {
            match LiveGrpcBlockClient::connect(config.grpc_url.clone()).await {
                Ok(connected) => client = Some(connected),
                Err(error) => {
                    tracing::warn!(%error, "waiting for f1r3node gRPC");
                    tokio::time::sleep(config.poll_interval).await;
                    continue;
                }
            }
        }
        let grpc = client.as_mut().expect("client connected above");
        let head = match grpc.recent_light_blocks(1).await {
            Ok(blocks) => blocks.into_iter().map(|block| block.block_number).max(),
            Err(error) => {
                tracing::warn!(%error, "gRPC head query failed");
                client = None;
                tokio::time::sleep(config.poll_interval).await;
                continue;
            }
        };
        let Some(head) = head else {
            tokio::time::sleep(config.poll_interval).await;
            continue;
        };
        ensure!(head >= 0, "negative live block height");
        if let Some(previous_head) = scanned_height {
            ensure!(
                head >= previous_head,
                "live source height regressed from {previous_head} to {head}"
            );
        }
        let replay_progress = poll_has_replay_progress(scanned_height, head);
        // Revisit the last two heights to catch late forks at the chain tip.
        let mut start = scanned_height.map_or(0, |height| height.saturating_sub(2).max(0));
        let mut transport_failed = false;
        let mut fetch_time = std::time::Duration::ZERO;
        let mut ingest_time = std::time::Duration::ZERO;
        while start <= head {
            let end = start.saturating_add(config.height_batch_size - 1).min(head);
            let fetch_started = std::time::Instant::now();
            let fetched = grpc.light_blocks_by_heights(start, end).await;
            fetch_time += fetch_started.elapsed();
            let blocks = match fetched {
                Ok(blocks) => blocks,
                Err(error) => {
                    tracing::warn!(%error, start, end, "gRPC height query failed");
                    client = None;
                    transport_failed = true;
                    break;
                }
            };
            let block_count = blocks.len();
            let ingest_started = std::time::Instant::now();
            let mut translated = Vec::with_capacity(block_count);
            for info in blocks {
                let block = trusted_block_from_light_block_info_with_options(&info, true)
                    .with_context(|| format!("invalid live block {}", info.block_hash))?;
                if let Some(known) = known_creators.get(&block.identity.content_hash) {
                    ensure!(
                        known == &block.identity.creator,
                        "live block hash {} changed creator",
                        info.block_hash
                    );
                } else {
                    known_creators
                        .insert(block.identity.content_hash, block.identity.creator.clone());
                }
                translated.push((info.block_hash, block));
            }
            for (block_hash, mut block) in translated {
                reconcile_trusted_predecessor_creators(&mut block, &known_creators);
                runtime
                    .ingress_mut()
                    .ingest_trusted_block(block)
                    .with_context(|| format!("cannot mirror block {block_hash}"))?;
            }
            ingest_time += ingest_started.elapsed();
            scanned_height = Some(end);
            tracing::debug!(start, end, block_count, "PoR shadow replayed height batch");
            if replay_progress_due(
                last_replay_progress_log,
                std::time::Instant::now(),
                end,
                head,
            ) {
                tracing::info!(
                    shard_id = %config.shard_id,
                    scanned_height = end,
                    head,
                    "PoR shadow replay progress"
                );
                last_replay_progress_log = std::time::Instant::now();
            }
            if end == head {
                break;
            }
            start = end.checked_add(1).context("block height overflow")?;
        }
        if transport_failed {
            tokio::time::sleep(config.poll_interval).await;
            continue;
        }
        let publish_started = std::time::Instant::now();
        let mut output = match runtime.publish_finalized_output() {
            Ok(output) => output,
            Err(PorRuntimeError::CommittedCheckpointUnavailable { round }) => {
                if last_logged_waiting_checkpoint != Some(round) {
                    tracing::info!(round, "waiting for committed PoR checkpoint replay");
                    last_logged_waiting_checkpoint = Some(round);
                }
                tokio::time::sleep(config.poll_interval).await;
                continue;
            }
            Err(error) => return Err(error.into()),
        };
        if replay_progress {
            tracing::info!(
                fetch_ms = fetch_time.as_millis() as u64,
                ingest_ms = ingest_time.as_millis() as u64,
                publish_ms = publish_started.elapsed().as_millis() as u64,
                rss_mib = rss_mib(),
                "PoR shadow phase timing"
            );
        }
        last_logged_waiting_checkpoint = None;
        if runtime.has_unactivated_committed_round()? {
            let activation = runtime.retry_weight_activation()?;
            tracing::info!(
                ?activation,
                "restored pending PoR weight activation after replay"
            );
            output = runtime.publish_finalized_output()?;
        }
        let mut status = ShadowStatus::from_runtime(
            &runtime,
            &output,
            configured_rating_rater.as_deref(),
            head,
            config.leader_comparison_policy,
        )?;
        if let Some(previous) = &previous {
            previous.validate_recovered(&status)?;
        }
        // Also prevent regression within this process, including late forks.
        if let Some(published) = read_status(&path)? {
            published.validate_recovered(&status)?;
        }
        // This PoC store holds one epoch. Continue observing after round one;
        // a later checkpoint needs the append-only epoch journal.
        if config.checkpoint_ratings && runtime.active_future_epoch().is_none() {
            let key = rating_key
                .as_ref()
                .context("checkpoint rating key disappeared")?;
            let outbox = rating_outbox
                .as_ref()
                .context("checkpoint rating outbox disappeared")?;
            let exchange = rating_exchange
                .as_ref()
                .context("checkpoint rating exchange disappeared")?;
            let state = runtime.state().state()?;
            let next_round = state.round().checked_add(1).context("PoR round overflow")?;
            if let Some(checkpoint) = finalized_prefix_checkpoint(&output, next_round)? {
                let rating_count = stage_local_checkpoint_rating_batch(
                    runtime.ingress().blocklace(),
                    &output,
                    &checkpoint,
                    state,
                    runtime.config(),
                    key,
                    outbox,
                )?;
                if last_logged_checkpoint_round != Some(next_round) {
                    tracing::info!(
                        por_round = next_round,
                        finalized_prefix_len = checkpoint.finalized_prefix_len,
                        rating_count,
                        "staged local checkpoint PoR ratings"
                    );
                    last_logged_checkpoint_round = Some(next_round);
                }
                if let Some(completed) = close_checkpoint_rating_exchange_if_complete(
                    runtime.ingress().blocklace(),
                    &output,
                    &checkpoint,
                    state,
                    runtime.config(),
                    key,
                    &authorized_raters,
                    outbox,
                    exchange,
                )? {
                    let completed = runtime.authorize_checkpoint_equivocations(completed)?;
                    let (candidate_state, _) = stage_completed_checkpoint_round(
                        &completed,
                        state,
                        runtime.config(),
                        runtime.shard_id(),
                    )?;
                    let mut validators: Vec<_> =
                        runtime.ingress().bonds().keys().cloned().collect();
                    validators.sort();
                    let weights = authorized_validator_weights(&candidate_state, &validators)?;
                    let candidate = PorWeightActivationRecord::from_state_and_weights(
                        &candidate_state,
                        &weights,
                    )?;
                    let candidate_hash = candidate
                        .checkpoint_hash()
                        .context("complete checkpoint PoR candidate has no block hash")?;
                    let candidate_status = ShadowCandidate {
                        por_round: next_round,
                        source: ShadowSourceCheckpoint {
                            por_round: checkpoint.por_round,
                            finalized_prefix_len: checkpoint.finalized_prefix_len,
                            prefix_hash: hex::encode(checkpoint.prefix_hash),
                            terminal_block_hash: hex::encode(
                                checkpoint.terminal_block.content_hash,
                            ),
                        },
                        checkpoint_hash: hex::encode(candidate_hash),
                        weight_commitment: hex::encode(candidate.weights_commitment()),
                        weights: weights
                            .iter()
                            .map(|(node, weight)| (hex::encode(&node.0), *weight))
                            .collect(),
                    };
                    if last_logged_candidate_checkpoint != Some(candidate_hash) {
                        tracing::info!(
                            candidate_por_round = next_round,
                            source_prefix_len = checkpoint.finalized_prefix_len,
                            source_prefix_hash = %hex::encode(checkpoint.prefix_hash),
                            candidate_checkpoint = %hex::encode(candidate_hash),
                            candidate_weight_commitment = %hex::encode(candidate.weights_commitment()),
                            "derived complete checkpoint PoR candidate"
                        );
                        last_logged_candidate_checkpoint = Some(candidate_hash);
                    }
                    if config.commit_complete_ratings {
                        if let Some(delay) = config.checkpoint_epoch_delay_waves {
                            let policy = PorWeightEpochPolicy::new(delay)?;
                            match runtime
                                .commit_completed_checkpoint_round_with_epoch(&completed, policy)
                            {
                                Ok(_) => {
                                    tracing::info!(
                                        committed_por_round = next_round,
                                        delay_waves = delay,
                                        "committed future-only checkpoint PoR epoch"
                                    );
                                    let before_commit = status.clone();
                                    output = runtime.publish_finalized_output()?;
                                    status = ShadowStatus::from_runtime(
                                        &runtime,
                                        &output,
                                        configured_rating_rater.as_deref(),
                                        head,
                                        config.leader_comparison_policy,
                                    )?;
                                    before_commit.validate_recovered(&status)?;
                                }
                                Err(PorRuntimeError::FutureEpoch(
                                    super::epoch_record::PorWeightEpochRecordError::Preview(
                                        error
                                        @ PorWeightActivationError::EpochBoundaryWavePending {
                                            ..
                                        },
                                    ),
                                )) => {
                                    if last_logged_deferred_checkpoint != Some(candidate_hash) {
                                        tracing::warn!(por_round = next_round, %error, "checkpoint PoR epoch waits for its fixed Cordial boundary");
                                        last_logged_deferred_checkpoint = Some(candidate_hash);
                                    }
                                }
                                Err(error) => return Err(error.into()),
                            }
                        } else {
                            match runtime.commit_completed_checkpoint_round(&completed) {
                                Ok(committed) => {
                                    let activation = committed.activation.with_context(|| {
                                    format!("PoR checkpoint round {next_round} committed but activation is pending")
                                })?;
                                    tracing::info!(
                                        committed_por_round = next_round,
                                        ?activation,
                                        "committed and activated checkpoint PoR round"
                                    );
                                    let before_commit = status.clone();
                                    output = runtime.publish_finalized_output()?;
                                    status = ShadowStatus::from_runtime(
                                        &runtime,
                                        &output,
                                        configured_rating_rater.as_deref(),
                                        head,
                                        config.leader_comparison_policy,
                                    )?;
                                    before_commit.validate_recovered(&status)?;
                                }
                                Err(PorRuntimeError::CheckpointActivation(error)) => {
                                    if last_logged_deferred_checkpoint != Some(candidate_hash) {
                                        tracing::warn!(
                                            por_round = next_round,
                                            %error,
                                            "checkpoint PoR commit waits for a safe Cordial activation boundary"
                                        );
                                        last_logged_deferred_checkpoint = Some(candidate_hash);
                                    }
                                }
                                Err(error) => return Err(error.into()),
                            }
                        }
                    }
                    status.candidate = Some(candidate_status);
                }
            }
        } else if let (Some(key), Some(outbox)) = (&rating_key, &rating_outbox) {
            let state = runtime.state().state()?;
            let expected_wave = state.round();
            // This wave is replayed under the currently active weights. After
            // activation, only future waves may be committed by this host.
            if let Some(rating_output) = finalized_output_for_wave(
                runtime.ingress().blocklace(),
                &output,
                runtime.ingress().bonds(),
                expected_wave,
            )? {
                if let Some(staged) = stage_local_rating_batch(
                    runtime.ingress().blocklace(),
                    &rating_output,
                    state,
                    runtime.config(),
                    key,
                    outbox,
                )? {
                    if last_logged_rating_wave != Some(staged.finalized_wave) {
                        tracing::info!(
                            finalized_wave = staged.finalized_wave,
                            rating_round = staged.rating_round,
                            rating_count = staged.rating_count,
                            "staged local PoR ratings"
                        );
                        last_logged_rating_wave = Some(staged.finalized_wave);
                    }
                    if let Some(exchange) = &rating_exchange {
                        let progress = observe_rating_exchange(
                            runtime.ingress().blocklace(),
                            &rating_output,
                            state,
                            runtime.config(),
                            key,
                            &authorized_raters,
                            outbox,
                            exchange,
                        )?;
                        if last_logged_exchange_progress != Some(progress) {
                            tracing::info!(
                                finalized_wave = progress.finalized_wave,
                                rating_round = progress.rating_round,
                                local_envelopes = progress.local_envelopes,
                                peer_envelopes = progress.peer_envelopes,
                                completed_raters = progress.completed_raters,
                                eligible_raters = progress.eligible_raters,
                                quorum_reached = progress.quorum_reached,
                                all_raters_complete = progress.all_raters_complete,
                                "observed PoR rating exchange"
                            );
                            last_logged_exchange_progress = Some(progress);
                        }
                        if progress.all_raters_complete {
                            if let Some(completed) = close_rating_exchange_if_complete(
                                runtime.ingress().blocklace(),
                                &rating_output,
                                state,
                                runtime.config(),
                                key,
                                &authorized_raters,
                                outbox,
                                exchange,
                            )? {
                                let mut candidate_state = state.clone();
                                apply_completed_reputation_round(
                                    &completed,
                                    &mut candidate_state,
                                    runtime.config(),
                                    runtime.shard_id(),
                                )?;
                                let mut validators: Vec<_> =
                                    runtime.ingress().bonds().keys().cloned().collect();
                                validators.sort();
                                let weights =
                                    authorized_validator_weights(&candidate_state, &validators)?;
                                let candidate = PorWeightActivationRecord::from_state_and_weights(
                                    &candidate_state,
                                    &weights,
                                )?;
                                let commitment = candidate.weights_commitment();
                                let checkpoint = candidate
                                    .checkpoint_hash()
                                    .context("complete PoR candidate has no checkpoint")?;
                                if last_logged_candidate_checkpoint != Some(checkpoint) {
                                    tracing::info!(
                                        source_finalized_wave = completed.opened().finalized_wave,
                                        candidate_por_round = candidate.reputation_round(),
                                        candidate_checkpoint = %hex::encode(checkpoint),
                                        candidate_weight_commitment = %hex::encode(commitment),
                                        "derived complete PoR round candidate"
                                    );
                                    last_logged_candidate_checkpoint = Some(checkpoint);
                                }
                                if config.commit_complete_ratings {
                                    if status.observed_finalized_wave == Some(expected_wave) {
                                        runtime.ingress().validate_por_weights(&candidate_state)?;
                                        let before_commit = status.clone();
                                        // Wave mode retains the legacy single-observer commit path.
                                        #[allow(deprecated)]
                                        let committed =
                                            runtime.commit_completed_round(&completed)?;
                                        match committed.activation {
                                            Ok(activation) => tracing::info!(
                                                committed_por_round = candidate.reputation_round(),
                                                ?activation,
                                                "committed and activated complete PoR round"
                                            ),
                                            Err(error) => anyhow::bail!(
                                                "PoR round {} committed but activation is pending: {error}",
                                                candidate.reputation_round()
                                            ),
                                        }
                                        output = runtime.publish_finalized_output()?;
                                        status = ShadowStatus::from_runtime(
                                            &runtime,
                                            &output,
                                            configured_rating_rater.as_deref(),
                                            head,
                                            config.leader_comparison_policy,
                                        )?;
                                        before_commit.validate_recovered(&status)?;
                                    } else if last_logged_deferred_wave != Some(expected_wave) {
                                        tracing::warn!(
                                            source_finalized_wave = expected_wave,
                                            observed_finalized_wave = ?status.observed_finalized_wave,
                                            "PoR commit waits for the source wave to be the current finalized wave"
                                        );
                                        last_logged_deferred_wave = Some(expected_wave);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        // The complete candidate is derived above, after the initial replay
        // checks. Check it against the prior publication before writing it.
        if status.candidate.is_some() {
            if let Some(previous) = &previous {
                previous.validate_recovered(&status)?;
            }
            if let Some(published) = read_status(&path)? {
                published.validate_recovered(&status)?;
            }
        }
        write_status(&path, &status)?;
        log_status_if_changed(&status, &mut last_logged_summary);
        tokio::time::sleep(config.poll_interval).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    struct TestWriter(Arc<Mutex<Vec<u8>>>);

    impl std::io::Write for TestWriter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn status(hashes: &[&str]) -> ShadowStatus {
        ShadowStatus {
            schema_version: 1,
            shadow_mode: true,
            configured_rating_rater: None,
            active_por_round: 0,
            active_por_checkpoint: None,
            next_por_source_checkpoint: None,
            candidate: None,
            weight_commitment: "abc".into(),
            weights: BTreeMap::from([("key".into(), 1)]),
            finalized_anchor: hashes.last().map(|hash| hash.to_string()),
            observed_finalized_wave: None,
            leader_comparison: None,
            finalized_hashes: hashes.iter().map(|hash| hash.to_string()).collect(),
            mirrored_blocks: hashes.len(),
            source_height: 10,
        }
    }

    #[test]
    fn recovered_prefix_and_projection_are_checked() {
        let old = status(&["a", "b"]);
        old.validate_recovered(&status(&["a", "b", "c"])).unwrap();
        assert!(old.validate_recovered(&status(&["a", "x"])).is_err());
        assert!(old.validate_recovered(&status(&["a"])).is_err());
        let mut drifted = status(&["a", "b"]);
        drifted.weights.insert("key".into(), 2);
        assert!(old.validate_recovered(&drifted).is_err());
    }

    #[test]
    fn phase_timing_progress_detects_initial_and_advanced_heads_only() {
        assert!(poll_has_replay_progress(None, 0));
        assert!(poll_has_replay_progress(Some(10), 11));
        assert!(!poll_has_replay_progress(Some(10), 10));
    }

    #[test]
    fn replay_progress_interval_is_time_based() {
        let start = std::time::Instant::now();
        let before_interval = start + REPLAY_PROGRESS_LOG_INTERVAL - Duration::from_nanos(1);
        let at_interval = start + REPLAY_PROGRESS_LOG_INTERVAL;
        let after_reset = at_interval + Duration::from_secs(1);

        assert!(!replay_progress_due(start, before_interval, 1, 2));
        assert!(replay_progress_due(start, at_interval, 1, 2));
        assert!(!replay_progress_due(start, at_interval, 2, 2));
        assert!(!replay_progress_due(at_interval, after_reset, 1, 2));
    }

    #[test]
    fn status_summary_logs_first_and_changed_status_but_suppresses_repeats() {
        let output = Arc::new(Mutex::new(Vec::new()));
        let writer_output = Arc::clone(&output);
        let subscriber = tracing_subscriber::fmt()
            .without_time()
            .with_ansi(false)
            .with_writer(move || TestWriter(Arc::clone(&writer_output)))
            .finish();

        tracing::subscriber::with_default(subscriber, || {
            let first = status(&["a", "b"]);
            let mut last_logged = None;
            log_status_if_changed(&first, &mut last_logged);
            log_status_if_changed(&first, &mut last_logged);

            let mut changed = first;
            changed.source_height += 1;
            log_status_if_changed(&changed, &mut last_logged);
        });

        let output = String::from_utf8(output.lock().unwrap().clone()).unwrap();
        assert_eq!(output.matches("PoR shadow status").count(), 2);
        assert!(output.contains("source_height=10"));
        assert!(output.contains("source_height=11"));
    }

    #[test]
    fn status_summary_stays_bounded_for_long_finalized_history() {
        let output = Arc::new(Mutex::new(Vec::new()));
        let writer_output = Arc::clone(&output);
        let subscriber = tracing_subscriber::fmt()
            .without_time()
            .with_ansi(false)
            .with_writer(move || TestWriter(Arc::clone(&writer_output)))
            .finish();

        let mut long_history = status(&[]);
        long_history.finalized_hashes = (0..10_000).map(|index| format!("{index:064x}")).collect();
        long_history.finalized_anchor = long_history.finalized_hashes.last().cloned();
        long_history.mirrored_blocks = long_history.finalized_hashes.len();
        let first_hash = long_history.finalized_hashes[0].clone();

        tracing::subscriber::with_default(subscriber, || {
            log_status_if_changed(&long_history, &mut None);
        });

        let output = String::from_utf8(output.lock().unwrap().clone()).unwrap();
        assert!(output.len() < 512, "summary was {} bytes", output.len());
        assert!(!output.contains(&first_hash));
        assert!(!output.contains("finalized_hashes"));
        assert!(output.contains("active_por_round=0"));
        assert!(output.contains("weight_commitment=abc"));
        assert!(output.contains("weight_count=1"));
        assert!(output.contains("finalized_count=10000"));
        assert!(output.contains("finalized_anchor="));
        assert!(
            output.contains("000000000000000000000000000000000000000000000000000000000000270f")
        );
        assert!(output.contains("mirrored_blocks=10000"));
        assert!(output.contains("source_height=10"));
    }

    #[test]
    fn recovered_complete_checkpoint_candidate_cannot_change() {
        let mut old = status(&["a", "b"]);
        old.candidate = Some(ShadowCandidate {
            por_round: 1,
            source: ShadowSourceCheckpoint {
                por_round: 1,
                finalized_prefix_len: 16,
                prefix_hash: "source".into(),
                terminal_block_hash: "terminal".into(),
            },
            checkpoint_hash: "checkpoint".into(),
            weight_commitment: "candidate-weights".into(),
            weights: BTreeMap::from([("key".into(), 2)]),
        });
        let mut recovered = old.clone();
        recovered.finalized_hashes.push("c".into());
        old.validate_recovered(&recovered).unwrap();

        recovered.candidate.as_mut().unwrap().source.prefix_hash = "changed".into();
        assert!(old.validate_recovered(&recovered).is_err());
    }

    #[test]
    fn recovered_finalized_wave_cannot_regress_or_change_leader() {
        let mut old = status(&["a", "b"]);
        old.observed_finalized_wave = Some(2);
        let mut recovered = status(&["a", "b", "c"]);
        recovered.observed_finalized_wave = Some(3);
        old.validate_recovered(&recovered).unwrap();

        recovered.observed_finalized_wave = Some(1);
        assert!(old.validate_recovered(&recovered).is_err());
        recovered.observed_finalized_wave = None;
        assert!(old.validate_recovered(&recovered).is_err());
        recovered.observed_finalized_wave = Some(2);
        assert!(old.validate_recovered(&recovered).is_err());
    }

    #[test]
    fn recovered_leader_comparison_cannot_change_at_the_same_wave() {
        let mut old = status(&["a", "b"]);
        old.observed_finalized_wave = Some(2);
        old.leader_comparison = Some(ShadowLeaderComparison {
            wave: 2,
            schedule_length: 16,
            candidate_threshold_numerator: Some(1),
            candidate_threshold_denominator: Some(2),
            candidates: vec![ShadowLeaderCandidate {
                node_id: "01".into(),
                reputation: 10,
            }],
            round_robin_leader: Some("01".into()),
            por_weighted_fair_leader: Some("02".into()),
            differs: true,
        });
        let mut recovered = old.clone();
        old.validate_recovered(&recovered).unwrap();

        recovered
            .leader_comparison
            .as_mut()
            .unwrap()
            .por_weighted_fair_leader = Some("03".into());
        assert!(old.validate_recovered(&recovered).is_err());
    }

    #[test]
    fn legacy_leader_comparison_can_upgrade_candidate_policy() {
        let mut old = status(&["a", "b"]);
        old.observed_finalized_wave = Some(2);
        old.leader_comparison = Some(ShadowLeaderComparison {
            wave: 2,
            schedule_length: 16,
            candidate_threshold_numerator: None,
            candidate_threshold_denominator: None,
            candidates: Vec::new(),
            round_robin_leader: Some("01".into()),
            por_weighted_fair_leader: Some("02".into()),
            differs: true,
        });
        let mut recovered = old.clone();
        let comparison = recovered.leader_comparison.as_mut().unwrap();
        comparison.candidate_threshold_numerator = Some(1);
        comparison.candidate_threshold_denominator = Some(2);
        comparison.candidates.push(ShadowLeaderCandidate {
            node_id: "01".into(),
            reputation: 10,
        });

        old.validate_recovered(&recovered).unwrap();
    }

    #[test]
    fn leader_comparison_uses_the_snapshot_applicable_to_the_observed_wave() {
        let current = HashMap::from([(NodeId(vec![1]), 90), (NodeId(vec![2]), 10)]);
        let future = HashMap::from([(NodeId(vec![1]), 10), (NodeId(vec![2]), 90)]);
        let threshold = ReputationThreshold::default();

        let (before, before_effective_wave) =
            leader_comparison_snapshot(&current, Some((&future, 8)), 7);
        assert_eq!(before, &current);
        assert_eq!(before_effective_wave, 0);
        let before_comparison = super::super::leader_schedule::compare_leader_selection(
            before,
            before_effective_wave,
            7,
            2,
            threshold,
        )
        .unwrap();
        assert!(before_comparison.round_robin_leader.is_some());
        assert!(before_comparison.por_weighted_fair_leader.is_some());
        assert_eq!(
            before_comparison.por_leader_candidates[0].node_id,
            NodeId(vec![1])
        );

        let (active, active_effective_wave) =
            leader_comparison_snapshot(&current, Some((&future, 8)), 8);
        assert_eq!(active, &future);
        assert_eq!(active_effective_wave, 8);
        let active_comparison = super::super::leader_schedule::compare_leader_selection(
            active,
            active_effective_wave,
            8,
            2,
            threshold,
        )
        .unwrap();
        assert!(active_comparison.round_robin_leader.is_some());
        assert!(active_comparison.por_weighted_fair_leader.is_some());
        assert_eq!(
            active_comparison.por_leader_candidates[0].node_id,
            NodeId(vec![2])
        );
    }

    #[test]
    fn old_status_without_observed_wave_remains_readable() {
        let mut value = serde_json::to_value(status(&["a"])).unwrap();
        value
            .as_object_mut()
            .unwrap()
            .remove("observed_finalized_wave");
        value
            .as_object_mut()
            .unwrap()
            .remove("configured_rating_rater");
        value
            .as_object_mut()
            .unwrap()
            .remove("active_por_checkpoint");
        value
            .as_object_mut()
            .unwrap()
            .remove("next_por_source_checkpoint");
        value.as_object_mut().unwrap().remove("candidate");
        value.as_object_mut().unwrap().remove("leader_comparison");
        let previous: ShadowStatus = serde_json::from_value(value).unwrap();
        assert_eq!(previous.observed_finalized_wave, None);
        assert_eq!(previous.configured_rating_rater, None);
        assert_eq!(previous.active_por_checkpoint, None);
        assert_eq!(previous.next_por_source_checkpoint, None);
        assert_eq!(previous.candidate, None);
        assert_eq!(previous.leader_comparison, None);
        let mut recovered = status(&["a", "b"]);
        recovered.observed_finalized_wave = Some(1);
        previous.validate_recovered(&recovered).unwrap();
    }

    #[test]
    fn recovered_rating_identity_must_match_when_configured() {
        let mut old = status(&["a"]);
        old.configured_rating_rater = Some("validator-1".into());
        let mut recovered = status(&["a", "b"]);
        recovered.configured_rating_rater = Some("validator-1".into());
        old.validate_recovered(&recovered).unwrap();

        recovered.configured_rating_rater = Some("validator-2".into());
        assert!(old.validate_recovered(&recovered).is_err());
        recovered.configured_rating_rater = None;
        assert!(old.validate_recovered(&recovered).is_err());
    }

    #[test]
    fn recovered_active_checkpoint_must_match_at_the_same_round() {
        let mut old = status(&["a"]);
        old.active_por_round = 1;
        old.active_por_checkpoint = Some("checkpoint-a".into());
        let mut recovered = old.clone();
        recovered.finalized_hashes.push("b".into());
        old.validate_recovered(&recovered).unwrap();
        recovered.active_por_checkpoint = Some("checkpoint-b".into());
        assert!(old.validate_recovered(&recovered).is_err());
        recovered.active_por_checkpoint = None;
        assert!(old.validate_recovered(&recovered).is_err());
    }

    #[test]
    fn genesis_projection_and_status_survive_runtime_reopen() {
        let directory = tempfile::tempdir().unwrap();
        let bonds = HashMap::from([(NodeId(vec![1]), 10), (NodeId(vec![2]), 20)]);
        let config = PorConfig::default();
        let open = || {
            let ingress = LiveIngress::with_consensus_view(
                PassthroughAdapter,
                bonds.clone(),
                CasperShardConf::default(),
                "root",
            );
            PorRuntime::open(
                directory.path(),
                initial_state(&bonds, &config),
                ingress,
                config.clone(),
                b"root".to_vec(),
                CORDIAL_WAVELENGTH,
            )
            .unwrap()
        };
        let first = open();
        let first_status =
            ShadowStatus::from_runtime(&first, &OrderedFinalizedOutput::default(), None, 0, None)
                .unwrap();
        assert_eq!(first_status.active_por_round, 0);
        assert_eq!(first_status.weights.len(), 2);
        let path = status_path(directory.path());
        write_status(&path, &first_status).unwrap();
        drop(first);

        let restored = open();
        let restored_status = ShadowStatus::from_runtime(
            &restored,
            &OrderedFinalizedOutput::default(),
            None,
            0,
            None,
        )
        .unwrap();
        assert_eq!(restored_status, first_status);
        read_status(&path)
            .unwrap()
            .unwrap()
            .validate_recovered(&restored_status)
            .unwrap();
    }

    #[test]
    fn config_rejects_invalid_polling() {
        let mut config = ShadowConfig {
            grpc_url: "http://127.0.0.1:40401".into(),
            bonds_file: "bonds.txt".into(),
            validator_rating_key_file: None,
            stage_local_ratings: false,
            rating_exchange_dir: None,
            commit_complete_ratings: false,
            checkpoint_ratings: false,
            checkpoint_epoch_delay_waves: None,
            leader_comparison_policy: None,
            data_dir: "data".into(),
            shard_id: "root".into(),
            height_batch_size: 64,
            poll_interval: Duration::from_secs(1),
        };
        config.height_batch_size = 0;
        assert!(validate_config(&config).is_err());
        config.height_batch_size = 64;
        config.stage_local_ratings = true;
        assert!(validate_config(&config).is_err());
        config.stage_local_ratings = false;
        config.rating_exchange_dir = Some("exchange".into());
        assert!(validate_config(&config).is_err());
        config.stage_local_ratings = true;
        config.validator_rating_key_file = Some("validator.key".into());
        config.rating_exchange_dir = None;
        config.commit_complete_ratings = true;
        assert!(validate_config(&config).is_err());
        config.commit_complete_ratings = false;
        config.checkpoint_ratings = true;
        assert!(validate_config(&config).is_err());
        config.rating_exchange_dir = Some("exchange".into());
        assert!(validate_config(&config).is_ok());
        config.checkpoint_epoch_delay_waves = Some(1);
        assert!(validate_config(&config).is_err());
        config.commit_complete_ratings = true;
        assert!(validate_config(&config).is_ok());
        config.checkpoint_epoch_delay_waves = Some(0);
        assert!(validate_config(&config).is_err());
        config.checkpoint_epoch_delay_waves = Some(1);
        config.leader_comparison_policy = Some(ShadowLeaderComparisonPolicy {
            schedule_length: 0,
            candidate_threshold: ReputationThreshold::default(),
        });
        assert!(validate_config(&config).is_err());
        config.leader_comparison_policy = Some(ShadowLeaderComparisonPolicy {
            schedule_length: super::super::leader_schedule::MAX_POR_LEADER_SCHEDULE_LENGTH + 1,
            candidate_threshold: ReputationThreshold::default(),
        });
        assert!(validate_config(&config).is_err());
        config.leader_comparison_policy = Some(ShadowLeaderComparisonPolicy {
            schedule_length: 16,
            candidate_threshold: ReputationThreshold::default(),
        });
        assert!(validate_config(&config).is_ok());
    }

    // ---- long-history status publication (#263) --------------------------------
    //
    // These tests run the same sequence `run_shadow` runs after mirroring a node:
    // publish the finalized output, build the `ShadowStatus`, write
    // `shadow-status.json` atomically, and read it back. Only the gRPC fetch is
    // replaced by a synthetic history.

    use cordial_miners_core::BlockContent;

    fn synthetic_block(creator: u16, tag: u64, predecessors: HashSet<BlockIdentity>) -> Block {
        let creator = NodeId(creator.to_le_bytes().to_vec());
        let mut content_hash = [0u8; 32];
        content_hash[0..8].copy_from_slice(&tag.to_le_bytes());
        content_hash[8..10].copy_from_slice(&creator.0);
        Block {
            identity: BlockIdentity {
                content_hash,
                creator,
                signature: tag.to_le_bytes().to_vec(),
            },
            content: BlockContent {
                payload: tag.to_le_bytes().to_vec(),
                predecessors,
            },
        }
    }

    struct PublishedRun {
        status: ShadowStatus,
        mirrored: usize,
        ingest: Duration,
        publish: Duration,
        status_write: Duration,
        status_file_bytes: u64,
    }

    /// `fork_round` makes validator 0 equivocate once in that round.
    fn publish_status_for_history(waves: u64, fork_round: Option<u64>) -> PublishedRun {
        const VALIDATORS: u16 = 4;
        let directory = tempfile::tempdir().unwrap();
        let validators: Vec<u16> = (0..VALIDATORS).collect();
        let bonds: HashMap<NodeId, u64> = validators
            .iter()
            .map(|validator| (NodeId(validator.to_le_bytes().to_vec()), 100))
            .collect();
        let por_config = PorConfig::default();
        let ingress = LiveIngress::with_consensus_view(
            PassthroughAdapter,
            bonds.clone(),
            CasperShardConf::default(),
            "root",
        );
        let mut runtime = PorRuntime::open(
            directory.path(),
            initial_state(&bonds, &por_config),
            ingress,
            por_config,
            b"root".to_vec(),
            CORDIAL_WAVELENGTH,
        )
        .unwrap();

        let ingest_started = std::time::Instant::now();
        let mut previous_round: Vec<Block> = Vec::new();
        let mut tag = 1u64;
        let mut mirrored = 0usize;
        for round in 0..=(waves * CORDIAL_WAVELENGTH) {
            let predecessors: HashSet<BlockIdentity> = previous_round
                .iter()
                .map(|block| block.identity.clone())
                .collect();
            let mut creators = validators.clone();
            if fork_round == Some(round) {
                creators.push(0);
            }
            let mut this_round = Vec::with_capacity(creators.len());
            for creator in creators {
                let block = synthetic_block(creator, tag, predecessors.clone());
                tag += 1;
                runtime
                    .ingress_mut()
                    .ingest_trusted_block(block.clone())
                    .unwrap();
                mirrored += 1;
                this_round.push(block);
            }
            previous_round = this_round;
        }
        let ingest = ingest_started.elapsed();
        let head = (waves * CORDIAL_WAVELENGTH) as i64;

        let publish_started = std::time::Instant::now();
        let output = runtime.publish_finalized_output().unwrap();
        let publish = publish_started.elapsed();

        let status_started = std::time::Instant::now();
        let status = ShadowStatus::from_runtime(&runtime, &output, None, head, None).unwrap();
        let path = status_path(directory.path());
        write_status(&path, &status).unwrap();
        let published = read_status(&path).unwrap().expect("status file written");
        published.validate_recovered(&status).unwrap();
        assert_eq!(published, status);
        let status_write = status_started.elapsed();
        let status_file_bytes = std::fs::metadata(&path).unwrap().len();

        PublishedRun {
            status,
            mirrored,
            ingest,
            publish,
            status_write,
            status_file_bytes,
        }
    }

    fn assert_published(run: &PublishedRun) {
        assert!(
            run.status.finalized_anchor.is_some(),
            "an anchor is expected"
        );
        assert!(
            !run.status.finalized_hashes.is_empty(),
            "finalized hashes expected"
        );
        assert!(run.status.observed_finalized_wave.is_some());
        assert_eq!(run.status.mirrored_blocks, run.mirrored);
        assert!(run.status_file_bytes > 0);
    }

    fn peak_rss_mib() -> u64 {
        std::fs::read_to_string("/proc/self/status")
            .ok()
            .and_then(|status| {
                status
                    .lines()
                    .find(|line| line.starts_with("VmHWM:"))
                    .and_then(|line| line.split_whitespace().nth(1)?.parse::<u64>().ok())
            })
            .map_or(0, |kib| kib / 1024)
    }

    #[test]
    fn status_is_published_on_a_short_history() {
        assert_published(&publish_status_for_history(20, None));
    }

    #[test]
    fn status_is_published_on_a_short_history_with_a_fork() {
        assert_published(&publish_status_for_history(20, Some(5)));
    }

    /// Failed-run scale: about 3,200 heights and 12,800 blocks. Set
    /// `LONG_HISTORY_WAVES` to change the size and `LONG_HISTORY_FORK_ROUND` to
    /// make validator 0 equivocate once.
    #[test]
    #[ignore = "large history; run with --ignored --nocapture"]
    fn status_is_published_at_failed_run_scale() {
        let waves: u64 = std::env::var("LONG_HISTORY_WAVES")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(1067);
        let fork_round: Option<u64> = std::env::var("LONG_HISTORY_FORK_ROUND")
            .ok()
            .and_then(|value| value.parse().ok());

        let run = publish_status_for_history(waves, fork_round);

        println!(
            "waves={waves} fork_round={fork_round:?} heights={} mirrored_blocks={} \
             finalized_hashes={} ingest_ms={} publish_ms={} status_write_ms={} \
             status_file_bytes={} rss_hwm_mib={}",
            waves * CORDIAL_WAVELENGTH,
            run.mirrored,
            run.status.finalized_hashes.len(),
            run.ingest.as_millis(),
            run.publish.as_millis(),
            run.status_write.as_millis(),
            run.status_file_bytes,
            peak_rss_mib(),
        );
        assert_published(&run);
    }
}
