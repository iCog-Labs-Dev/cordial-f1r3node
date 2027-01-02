//! Deploy-pool bookkeeping only. Synthetic signature IDs are not cryptographic
//! proofs; real execution/signature cost is measured by the adapter suite.
use cordial_miners_core::bench_support as support;
use cordial_miners_core::execution::{
    Deploy, DeployPool, DeployPoolConfig, DeploySignatureAlgorithm, SignedDeploy,
};
use criterion::{BatchSize, BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use std::collections::HashSet;
use std::time::Duration;

const DEPLOY_TERM_BYTES: usize = 256;

fn deploy(index: usize) -> SignedDeploy {
    SignedDeploy {
        deploy: Deploy {
            term: vec![b'x'; DEPLOY_TERM_BYTES],
            timestamp: index as u64,
            phlo_price: 1,
            phlo_limit: 100_000,
            valid_after_block_number: 1,
            shard_id: "root".into(),
            expiration_timestamp: None,
        },
        deployer: vec![1; 33],
        signature: (index as u64).to_le_bytes().to_vec(),
        signature_algorithm: DeploySignatureAlgorithm::Secp256k1,
    }
}
fn pool(values: &[SignedDeploy], config: &DeployPoolConfig) -> DeployPool {
    let mut pool = DeployPool::new(config.clone());
    for value in values {
        pool.add(value.clone()).expect("unique fixture");
    }
    pool
}
fn bench_pool(c: &mut Criterion) {
    let sizes = support::sizes(&[100, 1_000], &[100, 1_000, 10_000]);
    let group_id = "deploy_pool";
    let mut group = c.benchmark_group(group_id);
    cordial_miners_core::configure_benchmark_group!(
        &mut group,
        group_id,
        serde_json::json!({
            "deploy_counts": sizes,
            "term_bytes": DEPLOY_TERM_BYTES,
        }),
        Some(20),
        None,
        Some(Duration::from_secs(2)),
    );
    let pool_config = DeployPoolConfig::default();
    let per_iteration = BatchSize::PerIteration;
    for n in sizes {
        let values: Vec<_> = (0..n).map(deploy).collect();
        let populated = pool(&values, &pool_config);
        assert_eq!(populated.len(), n);
        let in_scope: HashSet<_> = values
            .iter()
            .step_by(2)
            .map(|d| d.signature.clone())
            .collect();
        let selected = populated.select_for_block(2, 0, &in_scope);
        assert_eq!(selected.deploys.len(), 32.min(n / 2));
        assert!(
            selected
                .deploys
                .iter()
                .all(|d| !in_scope.contains(&d.signature))
        );
        let mut checked = pool(&values, &pool_config);
        assert_eq!(checked.prune_expired(100, 0).len(), n);
        assert!(checked.is_empty());
        group.throughput(Throughput::Elements(n as u64));
        let config_parameters = serde_json::json!({
            "deploy_count": n,
            "term_bytes": DEPLOY_TERM_BYTES,
            "deploy_pool": {
                "max_user_deploys_per_block": pool_config.max_user_deploys_per_block,
                "deploy_lifespan": pool_config.deploy_lifespan,
                "min_phlo_price": pool_config.min_phlo_price,
            },
        });
        for (function_id, operation, batch_size) in [
            ("add_batch", "insert_all", Some(per_iteration)),
            ("select_with_ancestry_filter", "select", None),
            ("prune_expired", "prune", Some(per_iteration)),
        ] {
            let batching = batch_size.map_or_else(|| "Iter".to_owned(), |size| format!("{size:?}"));
            let fixture = match operation {
                "select" => serde_json::json!({
                    "operation": operation,
                    "current_block": 2,
                    "current_time_millis": 0,
                    "in_scope_deploys": in_scope.len(),
                    "selection_limit": pool_config.max_user_deploys_per_block,
                }),
                "prune" => serde_json::json!({
                    "operation": operation,
                    "current_block": 100,
                    "current_time_millis": 0,
                }),
                _ => serde_json::json!({"operation": operation}),
            };
            cordial_miners_core::record_benchmark_workload!(
                group_id,
                function_id,
                Some(&n.to_string()),
                serde_json::json!({
                    "fixture": config_parameters.clone(),
                    "operation_parameters": fixture,
                }),
                &batching,
                Some(20),
                None,
                Some(Duration::from_secs(2)),
            );
        }
        group.bench_function(BenchmarkId::new("add_batch", n), |b| {
            b.iter_batched_ref(
                || (DeployPool::new(DeployPoolConfig::default()), values.clone()),
                |(pool, values)| {
                    for value in values.drain(..) {
                        pool.add(value).expect("add");
                    }
                },
                per_iteration,
            );
        });
        group.bench_function(BenchmarkId::new("select_with_ancestry_filter", n), |b| {
            b.iter(|| populated.select_for_block(2, 0, &in_scope));
        });
        group.bench_function(BenchmarkId::new("prune_expired", n), |b| {
            b.iter_batched_ref(
                || pool(&values, &pool_config),
                |pool| pool.prune_expired(100, 0),
                per_iteration,
            );
        });
    }
    group.finish();
}
criterion_group!(benches, bench_pool);
criterion_main!(benches);
