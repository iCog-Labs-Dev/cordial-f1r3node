//! Production Blocklace ingestion. Adapter startup is in startup_recovery.
//! Fixture cloning and graph destruction are outside the measured routine.
use cordial_miners_core::bench_support as support;
use cordial_miners_core::blocklace::Blocklace;
use criterion::{BatchSize, BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use std::time::Duration;

fn bench_ingest(c: &mut Criterion) {
    let sizes = support::sizes(&[100, 1_000], &[100, 1_000, 5_000]);
    let payload_bytes = 256;
    let group_id = "height_bootstrap";
    let mut group = c.benchmark_group(group_id);
    cordial_miners_core::configure_benchmark_group!(
        &mut group,
        group_id,
        serde_json::json!({"block_counts": sizes, "payload_bytes": payload_bytes}),
        Some(10),
        None,
        Some(Duration::from_secs(2)),
    );
    for n in sizes {
        let history = support::chain(n + 1, payload_bytes);
        for trusted in [false, true] {
            // The window really has a missing predecessor; content/signatures
            // are preserved by the production trusted-boundary API.
            let blocks = if trusted {
                &history[1..]
            } else {
                &history[..n]
            };
            let populate = |dag: &mut Blocklace, values: Vec<cordial_miners_core::Block>| {
                for block in values {
                    if trusted {
                        dag.insert_with_trusted_boundary(block, &support::FixtureVerifier)
                            .map(|_| ())
                    } else {
                        dag.insert(block, &support::FixtureVerifier)
                    }
                    .expect("ingestion");
                }
            };
            let mut checked = Blocklace::new();
            populate(&mut checked, blocks.to_vec());
            assert_eq!(checked.dom().len(), n);
            if trusted {
                assert!(!checked.is_closed());
                assert_eq!(
                    checked
                        .trusted_boundary_predecessors(&blocks[0].identity)
                        .expect("boundary recorded")
                        .len(),
                    1
                );
            } else {
                assert!(checked.is_closed());
            }
            for block in blocks {
                support::assert_content_eq(
                    &checked.get(&block.identity).expect("restored").content,
                    &block.content,
                );
            }
            group.throughput(Throughput::Elements(n as u64));
            let function_id = if trusted { "trusted_window" } else { "strict" };
            let batch_size = BatchSize::PerIteration;
            let batching_mode = format!("{batch_size:?}");
            cordial_miners_core::record_benchmark_workload!(
                group_id,
                function_id,
                Some(&n.to_string()),
                serde_json::json!({
                    "block_count": n,
                    "payload_bytes": payload_bytes,
                    "source_chain_blocks": n + 1,
                    "window_start_index": usize::from(trusted),
                    "trusted_boundary": trusted,
                }),
                &batching_mode,
                Some(10),
                None,
                Some(Duration::from_secs(2)),
            );
            group.bench_function(
                BenchmarkId::new(if trusted { "trusted_window" } else { "strict" }, n),
                |b| {
                    b.iter_batched_ref(
                        || (Blocklace::new(), blocks.to_vec()),
                        |(dag, blocks)| {
                            for block in blocks.drain(..) {
                                if trusted {
                                    dag.insert_with_trusted_boundary(
                                        block,
                                        &support::FixtureVerifier,
                                    )
                                    .map(|_| ())
                                } else {
                                    dag.insert(block, &support::FixtureVerifier)
                                }
                                .expect("ingestion");
                            }
                        },
                        batch_size,
                    );
                },
            );
        }
    }
    group.finish();
}
criterion_group!(benches, bench_ingest);
criterion_main!(benches);
