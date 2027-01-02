use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};

use cordial_miners_core::Block;
use cordial_miners_core::blocklace::Blocklace;
use cordial_miners_core::consensus::dissemination::select_predecessors_through_depth;
use cordial_miners_core::consensus::round::{depth, latest_authorized_cordial_round};
use cordial_miners_core::consensus::{
    CordialEquivocationEvidence, EvidencePool, ProposalError as CoreProposalError,
    select_predecessors, select_predecessors_strict,
};
use cordial_miners_core::crypto::{SignatureScheme, block_hash};
use cordial_miners_core::execution::{
    BlockState, Bond, CordialBlockPayload, DeployPool, DeployPoolConfig, ExecutionRequest,
    ExecutionResult, RuntimeError, RuntimeManager, SystemDeployRequest, compute_deploys_in_scope,
};
use cordial_miners_core::types::{BlockContent, BlockIdentity, NodeId};
use models::casper::{ProcessedSystemDeployProto, system_deploy_data_proto::SystemDeploy};
use prost::Message;

use crate::slashing::SlashDeployFormatter;
use crate::tiered_slashing::{ExecutionBatchItem, PreparedExecutionRequest, TieredSlashPolicy};

#[derive(Debug, Clone, PartialEq)]
pub enum ProposeError {
    NoTips,
    IncompatibleProposalPath,
    Execution(RuntimeError),
    Sign(String),
    Broadcast(String),
    PayloadDecode(String),
    SlashFormat(String),
    Clock(String),
}

impl std::fmt::Display for ProposeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoTips => write!(f, "no honest tips available for proposal"),
            Self::IncompatibleProposalPath => {
                write!(f, "completed-round proposal path is active")
            }
            Self::Execution(e) => write!(f, "execution failed: {e:?}"),
            Self::Sign(msg) => write!(f, "signing failed: {msg}"),
            Self::Broadcast(msg) => write!(f, "broadcast failed: {msg}"),
            Self::PayloadDecode(msg) => write!(f, "payload decode failed: {msg}"),
            Self::SlashFormat(msg) => write!(f, "slash deploy formatting failed: {msg}"),
            Self::Clock(msg) => write!(f, "failed to read proposal time: {msg}"),
        }
    }
}

impl std::error::Error for ProposeError {}

/// Errors specific to the opt-in completed-round proposal path.
#[derive(Debug, Clone, PartialEq)]
pub enum CompletedRoundProposeError {
    NoCompletedRound,
    AlreadyProposedRound(u64),
    InvalidRoundConfig,
    IncompatibleProposalPath,
    PredecessorSelection(CoreProposalError),
    Proposal(ProposeError),
}

impl std::fmt::Display for CompletedRoundProposeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoCompletedRound => write!(f, "no completed round available for proposal"),
            Self::AlreadyProposedRound(round) => {
                write!(f, "already proposed a block at depth {round}")
            }
            Self::InvalidRoundConfig => write!(f, "invalid completed-round n/f configuration"),
            Self::IncompatibleProposalPath => write!(f, "whole-view proposal path is active"),
            Self::PredecessorSelection(error) => {
                write!(f, "completed-round predecessor selection failed: {error:?}")
            }
            Self::Proposal(error) => write!(f, "proposal failed: {error}"),
        }
    }
}

impl std::error::Error for CompletedRoundProposeError {}

/// Authoritative validator parameters used to identify completed rounds.
///
/// Callers must supply these values from consensus configuration. They are not
/// inferred from the bond map or the floating-point shard threshold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoundCompletionConfig {
    pub n: usize,
    pub f: usize,
}

struct PendingCompletedProposal {
    depth: u64,
    block: Block,
    next_bonds: HashMap<NodeId, u64>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ProposalPath {
    WholeView,
    CompletedRound,
}

pub trait TipSelector {
    fn select_tips(
        &self,
        blocklace: &Blocklace,
        bonds: &HashMap<NodeId, u64>,
    ) -> HashSet<BlockIdentity>;
}

/// Exposes equivocation evidence retained by the pure Cordial core.
pub trait EvidenceSource {
    fn pending_evidence(&mut self) -> Vec<CordialEquivocationEvidence>;

    /// All known offenders in the round, including those whose proof was not
    /// selected for this proposal. Legacy sources can leave this unsupported.
    fn equivocating_validators_in_round(&self, _round: u64) -> Option<Vec<NodeId>> {
        None
    }
}

pub trait ExecutionEngine {
    fn execute(&mut self, request: ExecutionRequest) -> Result<ExecutionResult, RuntimeError>;

    /// Adapter preparation boundary. Existing engines use the legacy request;
    /// a future host integration can override this to consume tiered metadata.
    /// The default does not apply the ratio or enforce host execution order.
    fn execute_prepared(
        &mut self,
        request: PreparedExecutionRequest,
    ) -> Result<ExecutionResult, RuntimeError> {
        self.execute(request.into_legacy_request())
    }
}

pub trait BlockSigner {
    fn sign_block(&self, content: &BlockContent, creator: &NodeId)
    -> Result<BlockIdentity, String>;
}

pub trait BlockBroadcaster {
    fn broadcast(&self, block: &Block) -> Result<(), String>;
}

/// Tip selector that uses compatibility-mode predecessor selection.
///
/// This is the default selector. It includes all honest validator tips and, in addition,
/// re-adds any known equivocator branch not yet transitively visible through those tips.
/// Use this for adapter / snapshot paths that need full DAG coverage and inter-node
/// compatibility.
///
/// For paper-native strict excommunication, use [`StrictTipSelector`] instead.
#[derive(Debug, Clone, Copy, Default)]
pub struct DisseminationTipSelector;

impl TipSelector for DisseminationTipSelector {
    fn select_tips(
        &self,
        blocklace: &Blocklace,
        bonds: &HashMap<NodeId, u64>,
    ) -> HashSet<BlockIdentity> {
        select_predecessors(blocklace, bonds)
    }
}

/// Tip selector that uses strict (paper-native) excommunication mode.
///
/// In strict mode no equivocator branch ever appears as a direct predecessor of a
/// newly proposed block. Only honest validator tips are selected. The proposer relies
/// on transitive observation through those tips for equivocation visibility, which is
/// the behaviour described in Cordial Miners §6.1.
///
/// Use this for proposer paths operating in fully protocol-faithful configuration.
/// For adapter / snapshot paths that need full DAG coverage, use
/// [`DisseminationTipSelector`] instead.
#[derive(Debug, Clone, Copy, Default)]
pub struct StrictTipSelector;

impl TipSelector for StrictTipSelector {
    fn select_tips(
        &self,
        blocklace: &Blocklace,
        bonds: &HashMap<NodeId, u64>,
    ) -> HashSet<BlockIdentity> {
        select_predecessors_strict(blocklace, bonds)
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct NoEvidenceSource;

impl EvidenceSource for NoEvidenceSource {
    fn pending_evidence(&mut self) -> Vec<CordialEquivocationEvidence> {
        Vec::new()
    }
}

/// Evidence source backed by a core [`EvidencePool`].
///
/// The adapter supplies the validator set it wants to query; the pool remains a
/// pure core data structure and never sees f1r3node protobuf or RSpace types.
pub struct EvidencePoolSource<'a, P> {
    pool: &'a P,
    validators: Vec<NodeId>,
}

impl<'a, P> EvidencePoolSource<'a, P> {
    pub fn new<I>(pool: &'a P, validators: I) -> Self
    where
        I: IntoIterator<Item = NodeId>,
    {
        let validators = validators.into_iter().collect::<BTreeSet<_>>();
        Self {
            pool,
            validators: validators.into_iter().collect(),
        }
    }
}

impl<P> EvidenceSource for EvidencePoolSource<'_, P>
where
    P: EvidencePool<NodeId, Block, BlockIdentity>,
{
    fn pending_evidence(&mut self) -> Vec<CordialEquivocationEvidence> {
        self.validators
            .iter()
            .flat_map(|validator| self.pool.evidence_for(validator))
            .collect()
    }

    fn equivocating_validators_in_round(&self, round: u64) -> Option<Vec<NodeId>> {
        Some(
            self.pool
                .equivocating_validators_in_round(round)
                .into_iter()
                .cloned()
                .collect(),
        )
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct NoopSlashFormatter;

impl SlashDeployFormatter<NodeId, Block, BlockIdentity> for NoopSlashFormatter {
    fn to_slash_system_deploys(
        &self,
        _evidence: &[CordialEquivocationEvidence],
    ) -> anyhow::Result<Vec<Vec<u8>>> {
        Ok(Vec::new())
    }
}

pub struct RuntimeExecutionEngine<R> {
    runtime: R,
}

impl<R> RuntimeExecutionEngine<R> {
    pub fn new(runtime: R) -> Self {
        Self { runtime }
    }

    pub fn into_inner(self) -> R {
        self.runtime
    }
}

impl<R: RuntimeManager> ExecutionEngine for RuntimeExecutionEngine<R> {
    fn execute(&mut self, request: ExecutionRequest) -> Result<ExecutionResult, RuntimeError> {
        self.runtime.execute_block(request)
    }
}

pub struct Secp256k1BlockSigner {
    private_key: Vec<u8>,
}

impl Secp256k1BlockSigner {
    pub fn new(private_key: Vec<u8>) -> Self {
        Self { private_key }
    }
}

impl BlockSigner for Secp256k1BlockSigner {
    fn sign_block(
        &self,
        content: &BlockContent,
        creator: &NodeId,
    ) -> Result<BlockIdentity, String> {
        use cordial_miners_core::crypto::Secp256k1Scheme;

        let content_hash = block_hash(creator, content);
        let signature = Secp256k1Scheme.sign(&content_hash, &self.private_key)?;
        Ok(BlockIdentity {
            content_hash,
            creator: creator.clone(),
            signature,
        })
    }
}

pub struct FnBroadcaster<F>
where
    F: Fn(&Block) -> Result<(), String>,
{
    f: F,
}

impl<F> FnBroadcaster<F>
where
    F: Fn(&Block) -> Result<(), String>,
{
    pub fn new(f: F) -> Self {
        Self { f }
    }
}

impl<F> BlockBroadcaster for FnBroadcaster<F>
where
    F: Fn(&Block) -> Result<(), String>,
{
    fn broadcast(&self, block: &Block) -> Result<(), String> {
        (self.f)(block)
    }
}

pub struct RecordingBroadcaster {
    pub blocks: std::sync::Arc<std::sync::Mutex<Vec<Block>>>,
}

impl RecordingBroadcaster {
    pub fn new() -> Self {
        Self {
            blocks: std::sync::Arc::new(std::sync::Mutex::new(Vec::new())),
        }
    }
}

impl Default for RecordingBroadcaster {
    fn default() -> Self {
        Self::new()
    }
}

impl BlockBroadcaster for RecordingBroadcaster {
    fn broadcast(&self, block: &Block) -> Result<(), String> {
        self.blocks
            .lock()
            .map_err(|e| format!("lock poisoned: {e}"))?
            .push(block.clone());
        Ok(())
    }
}

fn derive_chain_head(
    blocklace: &Blocklace,
    predecessors: &HashSet<BlockIdentity>,
) -> Result<(Vec<u8>, u64, Vec<Bond>), ProposeError> {
    let mut best_number: Option<u64> = None;
    let mut best_id: Option<BlockIdentity> = None;
    let mut pre_state_hash = Vec::new();
    let mut bonds = Vec::new();

    for pred_id in predecessors {
        let block = blocklace.get(pred_id).ok_or_else(|| {
            ProposeError::PayloadDecode(format!("missing predecessor {pred_id:?}"))
        })?;
        let payload = CordialBlockPayload::from_bytes(&block.content.payload)
            .map_err(ProposeError::PayloadDecode)?;
        let n = payload.state.block_number;
        let should_update = match best_number {
            None => true,
            Some(best) => {
                if n > best {
                    true
                } else if n < best {
                    false
                } else {
                    match best_id.as_ref() {
                        Some(current) => {
                            compare_identity(pred_id, current) == std::cmp::Ordering::Greater
                        }
                        None => true,
                    }
                }
            }
        };

        if should_update {
            best_number = Some(n);
            best_id = Some(pred_id.clone());
            pre_state_hash = payload.state.post_state_hash.clone();
            bonds = payload.state.bonds.clone();
        }
    }

    let block_number = best_number.map(|n| n + 1).unwrap_or(0);
    Ok((pre_state_hash, block_number, bonds))
}

fn bonds_map_to_vec(bonds: &HashMap<NodeId, u64>) -> Vec<Bond> {
    let mut out: Vec<Bond> = bonds
        .iter()
        .map(|(validator, stake)| Bond {
            validator: validator.clone(),
            stake: *stake,
        })
        .collect();
    out.sort_by(|a, b| a.validator.0.cmp(&b.validator.0));
    out
}

fn active_bonds_to_map(bonds: &[Bond]) -> HashMap<NodeId, u64> {
    bonds
        .iter()
        .filter(|bond| bond.stake > 0)
        .map(|bond| (bond.validator.clone(), bond.stake))
        .collect()
}

fn compare_identity(a: &BlockIdentity, b: &BlockIdentity) -> std::cmp::Ordering {
    a.content_hash
        .cmp(&b.content_hash)
        .then_with(|| a.creator.0.cmp(&b.creator.0))
        .then_with(|| a.signature.cmp(&b.signature))
}

fn slash_system_deploys<ES, SF>(
    evidence_source: &mut ES,
    slash_formatter: &SF,
) -> Result<Vec<SystemDeployRequest>, ProposeError>
where
    ES: EvidenceSource,
    SF: SlashDeployFormatter<NodeId, Block, BlockIdentity>,
{
    let evidence = evidence_source.pending_evidence();
    if evidence.is_empty() {
        return Ok(Vec::new());
    }

    let formatted = slash_formatter
        .to_slash_system_deploys(&evidence)
        .map_err(|err| ProposeError::SlashFormat(err.to_string()))?;

    if formatted.len() != evidence.len() {
        return Err(ProposeError::SlashFormat(format!(
            "formatter returned {} slash deploys for {} evidence records",
            formatted.len(),
            evidence.len()
        )));
    }

    evidence
        .iter()
        .zip(formatted.iter())
        .map(|(record, bytes)| decode_slash_system_deploy(record, bytes))
        .collect()
}

fn decode_slash_system_deploy(
    record: &CordialEquivocationEvidence,
    bytes: &[u8],
) -> Result<SystemDeployRequest, ProposeError> {
    let proto = ProcessedSystemDeployProto::decode(bytes)
        .map_err(|err| ProposeError::SlashFormat(err.to_string()))?;
    let system_deploy = proto
        .system_deploy
        .and_then(|data| data.system_deploy)
        .ok_or_else(|| ProposeError::SlashFormat("missing slash system deploy".to_string()))?;

    let SystemDeploy::SlashSystemDeploy(slash) = system_deploy else {
        return Err(ProposeError::SlashFormat(
            "formatted system deploy is not a slash deploy".to_string(),
        ));
    };

    let invalid_block_hash = slash.invalid_block_hash.to_vec();
    SystemDeployRequest::validate_invalid_block_hash(&invalid_block_hash)
        .map_err(ProposeError::SlashFormat)?;

    Ok(SystemDeployRequest::Slash {
        validator: record.validator.clone(),
        invalid_block_hash,
    })
}

fn tiered_slash_system_deploys<ES, SF>(
    evidence_source: &mut ES,
    slash_formatter: &SF,
    policy: &TieredSlashPolicy,
) -> Result<(Vec<SystemDeployRequest>, Vec<ExecutionBatchItem>), ProposeError>
where
    ES: EvidenceSource,
    SF: SlashDeployFormatter<NodeId, Block, BlockIdentity>,
{
    let mut rounds = BTreeMap::<u64, Vec<CordialEquivocationEvidence>>::new();
    for record in evidence_source.pending_evidence() {
        rounds.entry(record.round).or_default().push(record);
    }
    let mut requests = Vec::new();
    let mut batch = Vec::new();
    for (round, mut records) in rounds {
        let offenders = evidence_source
            .equivocating_validators_in_round(round)
            .ok_or_else(|| {
                ProposeError::SlashFormat("tiered slashing requires round-grouped evidence".into())
            })?;
        if records
            .iter()
            .any(|record| !offenders.contains(&record.validator))
        {
            return Err(ProposeError::SlashFormat(
                "selected slash evidence is absent from the round's offender set".into(),
            ));
        }
        let ratio = policy
            .penalty_ratio_bps(round, &offenders)
            .map_err(|error| ProposeError::SlashFormat(error.to_string()))?;
        records.sort_by_cached_key(|record| {
            let mut identities = record
                .blocks
                .iter()
                .map(|block| block.identity.clone())
                .collect::<Vec<_>>();
            identities.sort();
            (record.validator.clone(), identities)
        });
        let formatted = slash_formatter
            .to_tiered_slash_deploys(&records, ratio)
            .map_err(|error| ProposeError::SlashFormat(error.to_string()))?;
        if formatted.len() != records.len() {
            return Err(ProposeError::SlashFormat(format!(
                "formatter returned {} slash deploys for {} evidence records",
                formatted.len(),
                records.len()
            )));
        }
        // Preserve one request per proof, including multiple proofs for the same
        // (validator, round). Before applying percentages, host integration must
        // consolidate punishment by that pair or make it idempotent so repeated
        // evidence or replay cannot cause repeated deductions.
        for (record, evidence) in records.iter().zip(formatted) {
            if evidence.penalty_ratio_bps != ratio {
                return Err(ProposeError::SlashFormat(
                    "formatter changed the computed slash penalty".into(),
                ));
            }
            let request = decode_slash_system_deploy(record, &evidence.slash_system_deploy)?;
            if let SystemDeployRequest::Slash {
                invalid_block_hash, ..
            } = &request
                && !record
                    .blocks
                    .iter()
                    .any(|block| block.identity.content_hash.as_slice() == invalid_block_hash)
            {
                return Err(ProposeError::SlashFormat(
                    "formatted slash hash is not present in the selected evidence".into(),
                ));
            }
            requests.push(request);
            batch.push(ExecutionBatchItem::SlashSystemDeploy {
                validator: record.validator.clone(),
                round,
                evidence,
            });
        }
    }
    Ok((requests, batch))
}

pub struct CordialProposer<TS, EE, BS, BC, ES = NoEvidenceSource, SF = NoopSlashFormatter> {
    tip_selector: TS,
    execution: EE,
    signer: BS,
    broadcaster: BC,
    evidence_source: ES,
    slash_formatter: SF,
    slash_policy: Option<TieredSlashPolicy>,
    creator: NodeId,
    bonds: HashMap<NodeId, u64>,
    deploy_pool_config: DeployPoolConfig,
    include_close_block: bool,
    por_authorizations: Vec<cordial_miners_core::execution::PorEquivocationAuthorization>,
    last_completed_proposal_depth: Option<u64>,
    pending_completed_proposal: Option<PendingCompletedProposal>,
    proposal_path: Option<ProposalPath>,
}

impl<TS, EE, BS, BC> CordialProposer<TS, EE, BS, BC, NoEvidenceSource, NoopSlashFormatter> {
    pub fn new(
        tip_selector: TS,
        execution: EE,
        signer: BS,
        broadcaster: BC,
        creator: NodeId,
        bonds: HashMap<NodeId, u64>,
        deploy_pool_config: DeployPoolConfig,
    ) -> Self {
        Self {
            tip_selector,
            execution,
            signer,
            broadcaster,
            evidence_source: NoEvidenceSource,
            slash_formatter: NoopSlashFormatter,
            slash_policy: None,
            creator,
            bonds,
            deploy_pool_config,
            include_close_block: true,
            por_authorizations: vec![],
            last_completed_proposal_depth: None,
            pending_completed_proposal: None,
            proposal_path: None,
        }
    }
}

impl<TS, EE, BS, BC, ES, SF> CordialProposer<TS, EE, BS, BC, ES, SF> {
    pub fn with_slashing<NES, NSF>(
        self,
        evidence_source: NES,
        slash_formatter: NSF,
    ) -> CordialProposer<TS, EE, BS, BC, NES, NSF> {
        CordialProposer {
            tip_selector: self.tip_selector,
            execution: self.execution,
            signer: self.signer,
            broadcaster: self.broadcaster,
            evidence_source,
            slash_formatter,
            slash_policy: self.slash_policy,
            creator: self.creator,
            bonds: self.bonds,
            deploy_pool_config: self.deploy_pool_config,
            include_close_block: self.include_close_block,
            por_authorizations: self.por_authorizations,
            last_completed_proposal_depth: self.last_completed_proposal_depth,
            pending_completed_proposal: self.pending_completed_proposal,
            proposal_path: self.proposal_path,
        }
    }

    /// Queue a verified proof's authorization for the next successful proposal.
    /// The signed carrier only becomes authoritative after Cordial finalization.
    /// The host supplies the source wave in which it intends to propose.
    pub fn queue_por_equivocation_authorization(
        &mut self,
        context: cordial_por::EquivocationAuthorizationContext,
        proof: &cordial_miners_core::consensus::VerifiedEquivocationEvidence,
    ) -> Result<(), cordial_por::PorError> {
        let message = cordial_por::equivocation_authorization_payload(&context, proof)?;
        let authorization = cordial_miners_core::execution::PorEquivocationAuthorization {
            shard_id: context.shard_id,
            source_finalized_wave: context.source_finalized_wave,
            round: context.round,
            message,
        };
        if !self.por_authorizations.contains(&authorization) {
            self.por_authorizations.push(authorization);
            self.por_authorizations.sort();
        }
        Ok(())
    }

    /// Queue a v2 intent for exactly one finalized 16-block checkpoint window.
    /// The source-wave slot is reserved zero; the message domain selects v2.
    pub fn queue_por_checkpoint_equivocation_authorization(
        &mut self,
        shard_id: &[u8],
        round: u64,
        proof: &cordial_miners_core::consensus::VerifiedEquivocationEvidence,
    ) -> Result<(), cordial_por::PorError> {
        let message =
            cordial_por::checkpoint_equivocation_authorization_payload(shard_id, round, proof)?;
        let authorization = cordial_miners_core::execution::PorEquivocationAuthorization {
            shard_id: shard_id.to_vec(),
            source_finalized_wave: 0,
            round,
            message,
        };
        if !self.por_authorizations.contains(&authorization) {
            self.por_authorizations.push(authorization);
            self.por_authorizations.sort();
        }
        Ok(())
    }

    pub fn with_close_block(mut self, include: bool) -> Self {
        self.include_close_block = include;
        self
    }

    /// Enable adapter-only tiered preparation using explicit round snapshots.
    /// The host payload and runtime punishment semantics remain unchanged.
    pub fn with_slash_policy(mut self, policy: TieredSlashPolicy) -> Self {
        self.slash_policy = Some(policy);
        self
    }

    /// Bond table used for tip selection by the next proposal.
    pub fn bonds(&self) -> &HashMap<NodeId, u64> {
        &self.bonds
    }
}

impl<TS, EE, BS, BC, ES, SF> CordialProposer<TS, EE, BS, BC, ES, SF>
where
    TS: TipSelector,
    EE: ExecutionEngine,
    BS: BlockSigner,
    BC: BlockBroadcaster,
    ES: EvidenceSource,
    SF: SlashDeployFormatter<NodeId, Block, BlockIdentity>,
{
    pub fn propose(
        &mut self,
        blocklace: &Blocklace,
        deploy_pool: &DeployPool,
    ) -> Result<Block, ProposeError> {
        let current_time_millis = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|err| ProposeError::Clock(err.to_string()))?
            .as_millis()
            .try_into()
            .map_err(|_| {
                ProposeError::Clock("Unix time does not fit in u64 milliseconds".into())
            })?;

        self.propose_at_time(blocklace, deploy_pool, current_time_millis)
    }

    /// Propose using an explicit Unix timestamp in milliseconds.
    ///
    /// Production callers should use [`Self::propose`]. This entry point keeps
    /// expiration filtering deterministic in tests and replayable runtimes.
    pub fn propose_at_time(
        &mut self,
        blocklace: &Blocklace,
        deploy_pool: &DeployPool,
        current_time_millis: u64,
    ) -> Result<Block, ProposeError> {
        let predecessors = self.tip_selector.select_tips(blocklace, &self.bonds);
        self.propose_at_time_with_predecessors(
            blocklace,
            deploy_pool,
            current_time_millis,
            predecessors,
        )
    }

    /// Propose using tips selected from the latest completed-round prefix.
    ///
    /// The empty blocklace keeps the existing genesis bootstrap behavior. For
    /// a nonempty blocklace, the caller must supply authoritative n and f
    /// through config; this method never falls back to whole-view selection.
    pub fn propose_at_completed_round(
        &mut self,
        blocklace: &Blocklace,
        deploy_pool: &DeployPool,
        config: RoundCompletionConfig,
    ) -> Result<Block, CompletedRoundProposeError> {
        let current_time_millis = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|err| {
                CompletedRoundProposeError::Proposal(ProposeError::Clock(err.to_string()))
            })?
            .as_millis()
            .try_into()
            .map_err(|_| {
                CompletedRoundProposeError::Proposal(ProposeError::Clock(
                    "Unix time does not fit in u64 milliseconds".into(),
                ))
            })?;

        self.propose_at_completed_round_at_time(blocklace, deploy_pool, current_time_millis, config)
    }

    /// Deterministic-time variant of propose_at_completed_round.
    pub fn propose_at_completed_round_at_time(
        &mut self,
        blocklace: &Blocklace,
        deploy_pool: &DeployPool,
        current_time_millis: u64,
        config: RoundCompletionConfig,
    ) -> Result<Block, CompletedRoundProposeError> {
        if self.proposal_path == Some(ProposalPath::WholeView) {
            return Err(CompletedRoundProposeError::IncompatibleProposalPath);
        }
        if config.n < 3
            || config.f > (config.n - 1) / 3
            || config.n != self.bonds.len()
            || config.n.checked_add(config.f).is_none()
        {
            return Err(CompletedRoundProposeError::InvalidRoundConfig);
        }
        if self.pending_completed_proposal.is_some() {
            return self.publish_pending_completed_proposal();
        }

        let completed_depth = if blocklace.dom().is_empty() {
            None
        } else {
            Some(
                latest_authorized_cordial_round(
                    blocklace,
                    &self.bonds.keys().cloned().collect(),
                    config.f,
                )
                .ok_or(CompletedRoundProposeError::NoCompletedRound)?,
            )
        };
        let proposal_depth = completed_depth
            .map(|depth| {
                depth
                    .checked_add(1)
                    .ok_or(CompletedRoundProposeError::InvalidRoundConfig)
            })
            .transpose()?
            .unwrap_or(0);

        if self
            .last_completed_proposal_depth
            .is_some_and(|last| last >= proposal_depth)
            || blocklace.dom().into_iter().any(|id| {
                id.creator == self.creator
                    && depth(blocklace, id).is_some_and(|own_depth| own_depth >= proposal_depth)
            })
        {
            return Err(CompletedRoundProposeError::AlreadyProposedRound(
                proposal_depth,
            ));
        }

        let predecessors = match completed_depth {
            Some(depth) => select_predecessors_through_depth(blocklace, &self.bonds, depth),
            None => HashSet::new(),
        };

        if completed_depth.is_some() {
            // Algorithm 1's correct_block predicate requires direct pointers
            // from more than (n + f) / 2 distinct miners.
            let required = config
                .n
                .checked_add(config.f)
                .ok_or(CompletedRoundProposeError::InvalidRoundConfig)?
                / 2
                + 1;
            let observed = predecessors
                .iter()
                .map(|predecessor| &predecessor.creator)
                .collect::<HashSet<_>>()
                .len();
            if observed < required {
                return Err(CompletedRoundProposeError::PredecessorSelection(
                    CoreProposalError::InsufficientAcknowledgements { observed, required },
                ));
            }
        }

        let (block, next_bonds) = self
            .build_proposal(blocklace, deploy_pool, current_time_millis, predecessors)
            .map_err(CompletedRoundProposeError::Proposal)?;
        self.proposal_path = Some(ProposalPath::CompletedRound);
        self.pending_completed_proposal = Some(PendingCompletedProposal {
            depth: proposal_depth,
            block,
            next_bonds,
        });
        self.publish_pending_completed_proposal()
    }

    fn publish_pending_completed_proposal(&mut self) -> Result<Block, CompletedRoundProposeError> {
        let pending = self
            .pending_completed_proposal
            .as_ref()
            .expect("completed-round proposal is pending");
        self.broadcaster
            .broadcast(&pending.block)
            .map_err(|error| {
                CompletedRoundProposeError::Proposal(ProposeError::Broadcast(error))
            })?;
        let pending = self.pending_completed_proposal.take().unwrap();
        self.bonds = pending.next_bonds;
        self.por_authorizations.clear();
        self.last_completed_proposal_depth = Some(pending.depth);
        Ok(pending.block)
    }

    fn propose_at_time_with_predecessors(
        &mut self,
        blocklace: &Blocklace,
        deploy_pool: &DeployPool,
        current_time_millis: u64,
        predecessors: HashSet<BlockIdentity>,
    ) -> Result<Block, ProposeError> {
        if self.proposal_path == Some(ProposalPath::CompletedRound) {
            return Err(ProposeError::IncompatibleProposalPath);
        }
        let (block, next_bonds) =
            self.build_proposal(blocklace, deploy_pool, current_time_millis, predecessors)?;
        self.proposal_path = Some(ProposalPath::WholeView);
        self.broadcaster
            .broadcast(&block)
            .map_err(ProposeError::Broadcast)?;
        self.bonds = next_bonds;
        self.por_authorizations.clear();
        Ok(block)
    }

    fn build_proposal(
        &mut self,
        blocklace: &Blocklace,
        deploy_pool: &DeployPool,
        current_time_millis: u64,
        predecessors: HashSet<BlockIdentity>,
    ) -> Result<(Block, HashMap<NodeId, u64>), ProposeError> {
        let (pre_state_hash, block_number, bonds) = if predecessors.is_empty() {
            if blocklace.dom().is_empty() {
                (vec![], 0u64, bonds_map_to_vec(&self.bonds))
            } else {
                return Err(ProposeError::NoTips);
            }
        } else {
            derive_chain_head(blocklace, &predecessors)?
        };

        let (mut system_deploys, prepared_batch) = if let Some(policy) = &self.slash_policy {
            let (requests, batch) = tiered_slash_system_deploys(
                &mut self.evidence_source,
                &self.slash_formatter,
                policy,
            )?;
            (requests, Some(batch))
        } else {
            (
                slash_system_deploys(&mut self.evidence_source, &self.slash_formatter)?,
                None,
            )
        };
        if self.include_close_block {
            system_deploys.push(SystemDeployRequest::CloseBlock);
        }

        let deploys_in_scope = compute_deploys_in_scope(
            blocklace,
            &predecessors,
            block_number,
            self.deploy_pool_config.deploy_lifespan,
        );

        let selected =
            deploy_pool.select_for_block(block_number, current_time_millis, &deploys_in_scope);

        let request = ExecutionRequest {
            pre_state_hash: pre_state_hash.clone(),
            deploys: selected.deploys,
            system_deploys,
            bonds: bonds.clone(),
            block_number,
        };

        let result = if let Some(mut batch) = prepared_batch {
            batch.extend(
                request
                    .deploys
                    .iter()
                    .cloned()
                    .map(ExecutionBatchItem::UserDeploy),
            );
            if self.include_close_block {
                batch.push(ExecutionBatchItem::CloseBlock);
            }
            self.execution
                .execute_prepared(PreparedExecutionRequest::new(request, batch))
        } else {
            self.execution.execute(request)
        }
        .map_err(ProposeError::Execution)?;

        let next_bonds = active_bonds_to_map(&result.new_bonds);
        let payload = CordialBlockPayload {
            por_authorizations: self.por_authorizations.clone(),
            state: BlockState {
                pre_state_hash,
                post_state_hash: result.post_state_hash,
                bonds: result.new_bonds,
                block_number,
            },
            deploys: result.processed_deploys,
            rejected_deploys: result.rejected_deploys,
            system_deploys: result.system_deploys,
        };

        // Predecessor signatures authenticate the referenced blocks, but are
        // not part of their stable consensus names. Embedding the local proof
        // would make this child unresolvable on a peer that retained a
        // different valid proof for the same (content_hash, creator) pair.
        let content_predecessors = predecessors
            .iter()
            .map(BlockIdentity::consensus_identity)
            .collect();
        let content = BlockContent {
            payload: payload.to_bytes(),
            predecessors: content_predecessors,
        };

        let identity = self
            .signer
            .sign_block(&content, &self.creator)
            .map_err(ProposeError::Sign)?;

        let block = Block { identity, content };

        // Keep the signed block and its resulting bonds together. The caller
        // activates the bonds only after a successful broadcast.
        Ok((block, next_bonds))
    }
}
