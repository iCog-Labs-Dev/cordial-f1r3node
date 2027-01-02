//! Fixtures shared by `benches/weight_epoch.rs` and `tests/test_weight_epoch_path.rs`,
//! so the tests check exactly the inputs that get timed.
//!
//! Real: block signing, rating signing and exchange, equivocation authorization,
//! reputation transition, epoch record, durable files, installation, finality, tau.
//! Simulated: blocks are fed in process (no network, no f1r3node host), ratings
//! are exchanged through a local directory, and execution is not run.
use cordial_f1r3node_adapter::{
    grpc_ingest::BlocklaceAdapter,
    live_ingress::LiveIngress,
    ordered_output::OrderedFinalizedOutput,
    por::{
        CompletedCheckpointRatingRound, DurablePorState, PorRuntime, PorWeightEpochPolicy,
        close_checkpoint_rating_exchange_if_complete, finalized_prefix_checkpoint,
        rating_key::load_bonded_rating_key,
        stage_local_checkpoint_rating_batch,
        transport::{file_exchange::FileRatingExchange, outbox::RatingOutbox},
    },
    shard_conf::CasperShardConf,
    snapshot::CORDIAL_WAVELENGTH,
};
use cordial_miners_core::{
    Block, BlockContent, BlockIdentity, Blocklace, NodeId,
    consensus::{CordialEquivocationEvidence, depth, verify_equivocation_evidence, wave_of_round},
    crypto,
    execution::{CordialBlockPayload, PorEquivocationAuthorization},
};
use cordial_por::{
    PorConfig, RatingRecord, ReputationState, ReputationVector,
    checkpoint_equivocation_authorization_payload,
};
use k256::ecdsa::SigningKey;
use std::collections::{HashMap, HashSet};
use tempfile::TempDir;

pub const WAVELENGTH: u64 = CORDIAL_WAVELENGTH;
pub const SHARD: &[u8] = b"root";
pub const INITIAL_REPUTATION: u64 = 1_000;
pub const MINIMUM_RATING: u64 = 200;
pub const SKEWED_REPUTATION_SPAN: u64 = 600;
pub const HISTORY_WAVES: u64 = 4;

pub struct Accept;
impl BlocklaceAdapter<BlockIdentity> for Accept {
    fn on_block(&mut self, _: Block) -> anyhow::Result<()> {
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scenario {
    /// Reputation starts at its fixed point, so the epoch installs identical weights.
    NoChange,
    /// Last validator in leader order produces nothing. It is not rated, so it
    /// keeps its reputation while the rated validators' reputations change.
    Update,
    /// This many finalized, authorized equivocators (the last in leader order).
    Exclusion(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Distribution {
    Equal,
    /// Starting reputation falls linearly from 1000 towards 400 in leader order.
    Skewed,
}

#[derive(Debug, Clone, Copy)]
pub struct Spec {
    pub validators: usize,
    pub scenario: Scenario,
    pub distribution: Distribution,
    /// False leaves history block identities without signature bytes. Only the
    /// immediate activation path needs this, see `Fixture::awaiting_activation`.
    pub signed_blocks: bool,
}

impl Spec {
    pub fn new(validators: usize, scenario: Scenario) -> Self {
        Self {
            validators,
            scenario,
            distribution: Distribution::Equal,
            signed_blocks: true,
        }
    }
    pub fn unsigned(mut self) -> Self {
        self.signed_blocks = false;
        self
    }
    pub fn skewed(mut self) -> Self {
        self.distribution = Distribution::Skewed;
        self
    }
    pub fn label(&self) -> String {
        let scenario = match self.scenario {
            Scenario::NoChange => "no_change".to_owned(),
            Scenario::Update => "update".to_owned(),
            Scenario::Exclusion(n) => format!("exclude_{n}"),
        };
        let skew = if self.distribution == Distribution::Skewed {
            "_skewed"
        } else {
            ""
        };
        format!("v{}_{scenario}{skew}", self.validators)
    }
}

pub fn config() -> PorConfig {
    PorConfig::new(INITIAL_REPUTATION, MINIMUM_RATING)
}

// This shared module is compiled by tests, but only the benchmark uses this metadata.
#[allow(dead_code)]
pub fn manifest_configuration(specs: &[Spec]) -> serde_json::Value {
    serde_json::json!({
        "wavelength": WAVELENGTH,
        "shard": String::from_utf8_lossy(SHARD),
        "history_waves": HISTORY_WAVES,
        "initial_reputation": INITIAL_REPUTATION,
        "skewed_reputation_span": SKEWED_REPUTATION_SPAN,
        "por_config": {
            "scale": INITIAL_REPUTATION,
            "minimum_rating": MINIMUM_RATING,
        },
        "workloads": specs.iter().map(|spec| serde_json::json!({
            "validators": spec.validators,
            "scenario": spec.label(),
            "distribution": format!("{:?}", spec.distribution),
            "signed_blocks": spec.signed_blocks,
        })).collect::<Vec<_>>(),
    })
}

fn node(seed: u8) -> NodeId {
    let key = SigningKey::from_slice(&[seed; 32]).expect("fixture key");
    NodeId(
        key.verifying_key()
            .to_encoded_point(true)
            .as_bytes()
            .to_vec(),
    )
}

fn history_block(
    spec: Spec,
    seed: u8,
    payload: Vec<u8>,
    predecessors: HashSet<BlockIdentity>,
) -> Block {
    let mut block = signed(seed, payload, predecessors);
    if !spec.signed_blocks {
        block.identity.signature.clear();
    }
    block
}

fn signed(seed: u8, payload: Vec<u8>, predecessors: HashSet<BlockIdentity>) -> Block {
    let content = BlockContent {
        payload,
        predecessors,
    };
    let creator = node(seed);
    let content_hash = crypto::block_hash(&creator, &content);
    Block {
        identity: BlockIdentity {
            content_hash,
            creator,
            signature: crypto::sign(&content_hash, &[seed; 32]),
        },
        content,
    }
}

// Not every field is read by both the tests and the benchmark.
#[allow(dead_code)]
pub struct Fixture {
    pub spec: Spec,
    /// Seeds in the order consensus sorts validators (round-robin leader order).
    pub seeds: Vec<u8>,
    pub offenders: Vec<u8>,
    pub blocks: Vec<Block>,
    pub initial: ReputationState,
    /// Completed rating round before penalty admission.
    pub unpenalized: CompletedCheckpointRatingRound,
    /// What gets committed: `unpenalized` plus any authorized penalties.
    pub completed: CompletedCheckpointRatingRound,
    pub policy: PorWeightEpochPolicy,
    /// Published output before any weight change.
    pub before: OrderedFinalizedOutput,
    rounds: u64,
}

impl Fixture {
    pub fn node(&self, seed: u8) -> NodeId {
        node(seed)
    }

    /// Consensus bonds before the change: exactly the starting reputation.
    pub fn old_weights(&self) -> HashMap<NodeId, u64> {
        weights_of(&self.initial)
    }

    pub fn ingress(&self) -> LiveIngress<Accept> {
        LiveIngress::with_consensus_view(
            Accept,
            self.old_weights(),
            CasperShardConf::default(),
            "root",
        )
    }

    /// Ingress holding the history with its old-weight output published.
    pub fn published_ingress(&self) -> LiveIngress<Accept> {
        let mut ingress = self.ingress();
        for block in &self.blocks {
            ingress
                .ingest_trusted_block(block.clone())
                .expect("history block");
        }
        ingress
            .latest_finalized_ordered_output(WAVELENGTH)
            .expect("old finality");
        ingress
    }

    /// Validators that are not being excluded, in leader order.
    pub fn honest(&self) -> Vec<u8> {
        self.seeds
            .iter()
            .copied()
            .filter(|s| !self.offenders.contains(s))
            .collect()
    }

    /// A fresh durable runtime holding the old-weight history. One runtime
    /// accepts only one future epoch, so every timed commit needs a new one.
    pub fn runtime(&self) -> (TempDir, PorRuntime<Accept>) {
        let dir = tempfile::tempdir().expect("state directory");
        let mut runtime = PorRuntime::open(
            dir.path(),
            self.initial.clone(),
            self.ingress(),
            config(),
            SHARD,
            WAVELENGTH,
        )
        .expect("runtime");
        for block in &self.blocks {
            runtime
                .ingress_mut()
                .ingest_trusted_block(block.clone())
                .expect("history block");
        }
        runtime.publish_finalized_output().expect("old finality");
        (dir, runtime)
    }

    pub fn committed(&self) -> (TempDir, PorRuntime<Accept>) {
        let (dir, mut runtime) = self.runtime();
        runtime
            .commit_completed_checkpoint_round_with_epoch(&self.completed, self.policy)
            .expect("epoch commit");
        (dir, runtime)
    }

    /// The immediate activation path, stopped just before activation: the
    /// ordering cache is warm under the old weights and the round is durable.
    ///
    /// Activation compares the published anchor, which has no signature bytes,
    /// with the full leader identity, so with two or more validators it rejects
    /// signed history. Use `Spec::unsigned` to get past that comparison.
    pub fn awaiting_activation(&self) -> (TempDir, DurablePorState, LiveIngress<Accept>) {
        let ingress = self.published_ingress();
        let dir = tempfile::tempdir().expect("state directory");
        let mut state = DurablePorState::open(dir.path(), self.initial.clone()).expect("state");
        state
            .apply_completed_checkpoint_round(&self.completed, &config(), SHARD)
            .expect("apply round");
        (dir, state, ingress)
    }

    /// `waves` further waves in which only `participants` produce blocks.
    pub fn extension(&self, participants: &[u8], waves: u64) -> Vec<Block> {
        let referenced: HashSet<_> = self
            .blocks
            .iter()
            .flat_map(|b| b.content.predecessors.iter().cloned())
            .collect();
        let mut tips: HashSet<BlockIdentity> = self
            .blocks
            .iter()
            .filter(|b| !referenced.contains(&b.identity))
            .map(|b| b.identity.clone())
            .collect();
        let mut out = Vec::new();
        for round in self.rounds..self.rounds + waves * WAVELENGTH {
            let layer: Vec<_> = participants
                .iter()
                .map(|&seed| {
                    let mut payload = CordialBlockPayload::genesis(vec![]);
                    payload.state.block_number = round;
                    history_block(self.spec, seed, payload.to_bytes(), tips.clone())
                })
                .collect();
            tips = layer.iter().map(|b| b.identity.clone()).collect();
            out.extend(layer);
        }
        out
    }

    pub fn new(spec: Spec) -> Self {
        if spec.scenario != Scenario::NoChange {
            return Self::build(spec, None);
        }
        assert_eq!(spec.distribution, Distribution::Equal);
        // The sigmoid clamp moves equal reputations towards a fixed point. Find
        // it, so that the committed round really leaves every weight unchanged.
        let mut start = INITIAL_REPUTATION;
        for _ in 0..40 {
            let fixture = Self::build(spec, Some(start));
            let (_dir, runtime) = fixture.committed();
            let next = runtime.ingress().bonds()[&node(fixture.seeds[0])];
            if next == start {
                return fixture;
            }
            start = next;
        }
        panic!("no fixed point reached");
    }

    fn build(spec: Spec, start: Option<u64>) -> Self {
        let validators = spec.validators;
        assert!((4..=64).contains(&validators));
        let mut seeds: Vec<u8> = (1..=validators as u8).collect();
        seeds.sort_by_key(|&s| node(s));
        let excluded = match spec.scenario {
            Scenario::Exclusion(n) => n,
            _ => 0,
        };
        let offenders: Vec<u8> = seeds[validators - excluded..].to_vec();
        let absent = (spec.scenario == Scenario::Update).then(|| seeds[validators - 1]);

        let carriers: Vec<_> = offenders
            .iter()
            .map(|&seed| {
                let claim = CordialEquivocationEvidence::new(
                    node(seed),
                    0,
                    [0, 1]
                        .map(|branch| signed(seed, vec![branch], HashSet::new()))
                        .to_vec(),
                );
                let proof = verify_equivocation_evidence(&claim, &Blocklace::new())
                    .expect("conflicting blocks");
                PorEquivocationAuthorization {
                    shard_id: SHARD.to_vec(),
                    source_finalized_wave: 0,
                    round: 1,
                    message: checkpoint_equivocation_authorization_payload(SHARD, 1, &proof)
                        .expect("authorization"),
                }
            })
            .collect();

        let rounds = HISTORY_WAVES * WAVELENGTH;
        let mut blocks = Vec::new();
        let mut tips = HashSet::new();
        for round in 0..rounds {
            let mut next = HashSet::new();
            for &seed in &seeds {
                if Some(seed) == absent {
                    continue;
                }
                let mut payload = CordialBlockPayload::genesis(vec![]);
                payload.state.block_number = round;
                // The first leader block is always inside the rated prefix.
                if round == 0 && seed == seeds[0] {
                    payload.por_authorizations = carriers.clone();
                }
                let block = history_block(spec, seed, payload.to_bytes(), tips.clone());
                next.insert(block.identity.clone());
                blocks.push(block);
            }
            tips = next;
        }

        let mut initial = ReputationState::new(0);
        for (index, &seed) in seeds.iter().enumerate() {
            let reputation = start.unwrap_or(match spec.distribution {
                Distribution::Equal => INITIAL_REPUTATION,
                Distribution::Skewed => {
                    INITIAL_REPUTATION - (index as u64 * SKEWED_REPUTATION_SPAN / validators as u64)
                }
            });
            initial.set_reputation(node(seed), reputation);
        }
        let membership = weights_of(&initial);

        let mut ingress = LiveIngress::with_consensus_view(
            Accept,
            membership.clone(),
            CasperShardConf::default(),
            "root",
        );
        for block in &blocks {
            ingress
                .ingest_trusted_block(block.clone())
                .expect("history block");
        }
        let before = ingress
            .latest_finalized_ordered_output(WAVELENGTH)
            .expect("finality");
        let checkpoint = finalized_prefix_checkpoint(&before, 1)
            .expect("checkpoint")
            .expect("enough finalized blocks");

        let dir = tempfile::tempdir().expect("exchange directory");
        let authorized: HashSet<_> = membership.keys().cloned().collect();
        let outbox = RatingOutbox::open(&dir.path().join("outbox")).expect("outbox");
        let exchange =
            FileRatingExchange::open(&dir.path().join("exchange"), SHARD).expect("exchange");
        let keys: Vec<_> = seeds
            .iter()
            .map(|&seed| {
                let path = dir.path().join(format!("key-{seed}"));
                std::fs::write(&path, hex::encode([seed; 32])).expect("key file");
                load_bonded_rating_key(&path, &membership).expect("bonded key")
            })
            .collect();
        let lace = ingress.blocklace();
        for key in &keys {
            stage_local_checkpoint_rating_batch(
                lace,
                &before,
                &checkpoint,
                &initial,
                &config(),
                key,
                &outbox,
            )
            .expect("stage ratings");
        }
        let mut completed = None;
        // Two passes: every rater publishes, then the round can close.
        for key in keys.iter().chain(keys.iter()) {
            completed = close_checkpoint_rating_exchange_if_complete(
                lace,
                &before,
                &checkpoint,
                &initial,
                &config(),
                key,
                &authorized,
                &outbox,
                &exchange,
            )
            .expect("close exchange")
            .or(completed);
        }
        let unpenalized = completed.expect("all raters complete");
        let completed = if offenders.is_empty() {
            unpenalized.clone()
        } else {
            unpenalized
                .clone()
                .with_finalized_equivocations(lace, &before, &membership, SHARD)
                .expect("authorized penalty")
        };

        let wave_of = |id: &BlockIdentity| {
            wave_of_round(depth(lace, id).expect("depth"), WAVELENGTH).expect("wave")
        };
        let anchor_wave = wave_of(before.anchor.as_ref().expect("anchor"));
        let source_wave = wave_of(&checkpoint.terminal_block);
        // Smallest delay that puts the change right after the published wave.
        let policy =
            PorWeightEpochPolicy::new(anchor_wave + 1 - source_wave).expect("positive delay");

        Fixture {
            spec,
            seeds,
            offenders,
            blocks,
            initial,
            unpenalized,
            completed,
            policy,
            before,
            rounds,
        }
    }
}

fn weights_of(state: &ReputationState) -> HashMap<NodeId, u64> {
    state
        .reputation_list()
        .entries
        .iter()
        .map(|entry| (entry.node_id.clone(), entry.reputation))
        .collect()
}

/// At most `per_rater` of each rater's ratings, to vary rating volume while the
/// validator set stays fixed. Production collects complete rounds, so a batch
/// thinned like this is a simulated input to the transition only.
pub fn thinned(ratings: &[RatingRecord], per_rater: usize) -> Vec<RatingRecord> {
    let mut kept: HashMap<NodeId, usize> = HashMap::new();
    ratings
        .iter()
        .filter(|rating| {
            let count = kept.entry(rating.rater.clone()).or_default();
            *count += 1;
            *count <= per_rater
        })
        .cloned()
        .collect()
}

/// The transition input, as the production replay function takes it.
pub fn previous_vector(state: &ReputationState) -> ReputationVector {
    let list = state.reputation_list();
    ReputationVector {
        round: list.round,
        values: list.entries.clone(),
    }
}
