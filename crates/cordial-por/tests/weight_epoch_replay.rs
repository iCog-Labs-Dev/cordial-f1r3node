//! Inputs and observations for the independent Lean epoch replay.
//! Run with "just weight-epoch-conformance" to capture actual finality events.
use std::{collections::HashMap, fs, path::Path};

use cordial_miners_core::{
    Block, BlockContent, BlockIdentity, Blocklace, NodeId,
    consensus::{
        WeightedEpochBoundary, WeightedEpochError, depth, weighted_final_leader_for_wave,
        weighted_tau_after_epoch_boundary, weighted_tau_at_leader,
    },
    crypto::CryptoVerifier,
    trace::{self, TraceEvent},
};
use cordial_por::{
    ReputationState, authorized_validator_weights, decode_reputation_state_snapshot,
    encode_reputation_state_snapshot,
};
use serde_json::{Value, json};

struct FixtureVerifier;

impl CryptoVerifier for FixtureVerifier {
    type Error = String;

    fn verify_block(&self, _: &BlockContent, _: &[u8], _: &NodeId) -> Result<(), String> {
        Ok(())
    }
}

fn node(n: u8) -> NodeId {
    NodeId(vec![n])
}

fn hash(id: &BlockIdentity) -> String {
    trace::hex(&id.content_hash)
}

type Weights = HashMap<NodeId, u64>;

fn table(weights: &Weights) -> Vec<(u8, u64)> {
    let mut rows: Vec<_> = weights.iter().map(|(id, w)| (id.0[0], *w)).collect();
    rows.sort();
    rows
}

struct Case<'a> {
    // Each parent index points into the preceding rows.
    dag: &'a [(u8, &'a [usize])],
    leaders: &'a [u8],
    wavelength: u64,
    sealed: usize,
    effective: u64,
    old: &'a Weights,
    next: &'a Weights,
    ejected: &'a [u8],
}

fn finality_events(path: &Path, offset: usize) -> Vec<Value> {
    let bytes = fs::read(path).unwrap();
    std::str::from_utf8(&bytes[offset..])
        .unwrap()
        .lines()
        .filter_map(
            |line| match serde_json::from_str::<TraceEvent>(line).unwrap() {
                TraceEvent::ComputeFinality(event) => Some(json!({
                    "wave": event.wave, "wavelength": event.wavelength, "hash": event.block_hash,
                    "decision": event.decision, "snapshot": event.weight_table_hash.unwrap(),
                })),
                _ => None,
            },
        )
        .collect()
}

impl Case<'_> {
    fn run(&self, name: &str, expected: Result<usize, WeightedEpochError>) -> Value {
        let mut lace = Blocklace::new();
        let mut blocks = Vec::new();
        let mut ids: Vec<BlockIdentity> = Vec::new();
        for &(creator, parents) in self.dag {
            let id = BlockIdentity {
                content_hash: [(ids.len() + 1) as u8; 32],
                creator: node(creator),
                signature: vec![],
            };
            let block = Block {
                identity: id.clone(),
                content: BlockContent {
                    payload: vec![],
                    predecessors: parents.iter().map(|&i| ids[i].clone()).collect(),
                },
            };
            lace.insert(block, &FixtureVerifier).unwrap();
            blocks.push(json!({
                "creator": creator, "hash": hash(&id), "round": depth(&lace, &id).unwrap(),
                "parents": parents.iter().map(|&i| hash(&ids[i])).collect::<Vec<_>>(),
            }));
            ids.push(id);
        }
        let leader = |wave: u64| self.leaders.get(wave as usize).copied().map(node);
        let anchor = &ids[self.sealed];
        let mut sealed =
            weighted_tau_at_leader(&lace, anchor, self.wavelength, self.old, leader).unwrap();
        if expected == Err(WeightedEpochError::PrefixMismatch) {
            sealed.swap(0, 1);
        }
        // Exclude setup and counterfactual decisions from this invocation's trace.
        let trace_path = std::env::var_os("CORDIAL_EPOCH_CASES")
            .map(|_| std::env::var_os("CORDIAL_TRACE_FILE").unwrap());
        let offset = trace_path
            .as_ref()
            .map_or(0, |p| fs::metadata(p).map_or(0, |m| m.len() as usize));
        let actual = weighted_tau_after_epoch_boundary(
            &lace,
            self.wavelength,
            self.old,
            self.next,
            WeightedEpochBoundary {
                final_leader: anchor,
                ordered_prefix: &sealed,
                effective_wave: self.effective,
            },
            leader,
        );
        let events = trace_path
            .map(|p| finality_events(Path::new(&p), offset))
            .unwrap_or_default();
        assert_eq!(
            actual.as_ref().map(|(_, id)| id),
            expected.as_ref().map(|&i| &ids[i]),
            "{name}"
        );
        let result = match actual {
            Ok((order, id)) => {
                assert!(order.starts_with(&sealed));
                if let Some(path) = std::env::var_os("CORDIAL_EPOCH_CASES") {
                    assert!(
                        !events.is_empty(),
                        "missing finality trace for {name} in {path:?}"
                    );
                }
                json!({"anchor": hash(&id), "blocks": order.iter().map(hash).collect::<Vec<_>>()})
            }
            Err(error) => json!({"error": format!("{error:?}")}),
        };
        if name == "activation" {
            for (wave, right, wrong) in [(1, self.old, self.next), (2, self.next, self.old)] {
                assert!(
                    weighted_final_leader_for_wave(&lace, wave, self.wavelength, right, leader)
                        .is_some()
                );
                assert!(
                    weighted_final_leader_for_wave(&lace, wave, self.wavelength, wrong, leader)
                        .is_none()
                );
            }
        }
        json!({
            "name": name, "dag": blocks, "leaders": self.leaders, "wavelength": self.wavelength,
            "old": table(self.old), "next": table(self.next), "ejected": self.ejected,
            "effective": self.effective, "leader": hash(anchor),
            "sealedOrder": sealed.iter().map(hash).collect::<Vec<_>>(),
            "events": events, "result": result,
        })
    }
}

#[test]
fn replay_weight_epochs() {
    use WeightedEpochError::*;
    let authorized = [node(1), node(2), node(3)];
    let mut state = ReputationState::new(0);
    for (id, weight) in authorized.iter().zip([9, 1, 2]) {
        state.set_reputation(id.clone(), weight);
    }
    let old = authorized_validator_weights(&state, &authorized).unwrap();
    state.set_reputation(node(1), 1);
    state.set_reputation(node(2), 9);
    state.eject_validator(&node(3)).unwrap();
    let next = authorized_validator_weights(&state, &authorized).unwrap();
    let bytes = encode_reputation_state_snapshot(&state).unwrap();
    let mut restored = decode_reputation_state_snapshot(&bytes).unwrap();
    restored.set_reputation(node(3), 100);
    let recovered = authorized_validator_weights(&restored, &authorized).unwrap();
    assert_eq!(next, recovered);
    assert_eq!(recovered[&node(3)], 0);
    let ejected: Vec<_> = restored.excluded_keys().iter().map(|id| id.0[0]).collect();

    // Two roots, then a nontrivial old seal and two new final leaders.
    let dag: &[(u8, &[usize])] = &[(1, &[]), (3, &[]), (1, &[0, 1]), (2, &[2]), (2, &[3])];
    let base = Case {
        dag,
        leaders: &[1, 1, 2, 2],
        wavelength: 1,
        sealed: 2,
        effective: 2,
        old: &old,
        next: &next,
        ejected: &ejected,
    };
    let changed = authorized_validator_weights(&restored, &authorized[..2]).unwrap();
    let cases = vec![
        Case {
            dag: &dag[..3],
            ..base
        }
        .run("before", Ok(2)),
        Case {
            dag: &dag[..4],
            ..base
        }
        .run("activation", Ok(3)),
        base.run("after", Ok(4)),
        Case {
            next: &recovered,
            ..base
        }
        .run("restart", Ok(4)),
        Case {
            dag: &[(1, &[]), (3, &[]), (1, &[0, 1]), (1, &[2])],
            leaders: &[1, 1, 1],
            next: &old,
            ejected: &[],
            ..base
        }
        .run("unchanged", Ok(3)),
        // The scheduled validator remains authorized, but its self-vote has zero weight.
        Case {
            dag: &[(1, &[]), (3, &[]), (1, &[0, 1]), (3, &[2])],
            leaders: &[1, 1, 3],
            ..base
        }
        .run("pending", Ok(2)),
        Case {
            effective: 4,
            ..base
        }
        .run("delayed", Ok(2)),
        Case {
            dag: &[(1, &[]), (3, &[0]), (2, &[1]), (2, &[2])],
            wavelength: 3,
            leaders: &[1, 2],
            sealed: 0,
            effective: 1,
            ..base
        }
        .run("three-round", Ok(3)),
        base.run("reordered", Err(PrefixMismatch)),
        Case {
            effective: 1,
            ..base
        }
        .run("past", Err(InvalidBoundary)),
        Case {
            next: &changed,
            ejected: &[],
            ..base
        }
        .run("membership", Err(ValidatorSetMismatch)),
        Case { old: &next, ..base }.run("not-final", Err(BoundaryNotFinal)),
        Case {
            dag: &[(1, &[]), (3, &[]), (2, &[1])],
            leaders: &[1, 2],
            sealed: 0,
            effective: 1,
            ..base
        }
        .run("fork", Err(LeaderOutsideBoundary)),
    ];
    if let Some(path) = std::env::var_os("CORDIAL_EPOCH_CASES") {
        fs::write(path, serde_json::to_vec_pretty(&cases).unwrap()).unwrap();
    }
}
