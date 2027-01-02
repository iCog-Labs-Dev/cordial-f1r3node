# PoR weight-epoch benchmark: results summary

Measured revision: `e4bc626cd11c78b01a6144571ba26e92cb45e4ec`, with f1r3node-rust
at `525f8e8`. One laptop run (Linux on WSL2). Times are Criterion median estimates.

## Workload

- 4 and 10 validators: no change, update, skewed update, 1 and 2 excluded
- Four waves of signed history; 2 and 6 further waves for ordering queries
- Block delivery and rating transport are simulated

## Reproduce

See "Weight-epoch tables and charts" in [BENCHMARKS.md](BENCHMARKS.md).

## End to end (10 validators, ms)

| scenario | republish prefix | first new finalization |
| --- | ---: | ---: |
| no change | 180 | 157 |
| update | 128 | 129 |
| update, skewed | 119 | 126 |
| 1 excluded | 130 | 133 |
| 2 excluded | 138 | 141 |

With 4 validators, republishing takes 17-56 ms and new finalization 16-35 ms.

The first new finalization does more work than republishing, so where it reads
as faster (`no_change`), that is run-to-run noise.

## Other measurements (ms)

| Measurement | 4 validators | 10 validators |
| --- | ---: | ---: |
| Epoch installation | 2.4-6.8 | 35-44 |
| Epoch record preparation | 1.7-4.4 | 24-32 |
| Reputation commit | 2.3-2.7 | 2.1-3.1 |
| Penalty admission (excluded cases) | 1.0-2.0 | 1.2-2.3 |
| Reputation update | under 0.01 | under 0.05 |
| Repeat query, old weights, 6 further waves | 0.010-0.015 | 0.032-0.052 |
| Repeat query, after the epoch, 6 further waves | 12-24 | 127-186 |

## Key findings

- After an epoch is installed, repeat queries replay instead of using a cache,
  including when the weights do not change.
- At 10 validators, epoch installation and record preparation are the largest
  individual stages. The reputation update is very small.
- Immediate activation rejects signed history with two or more validators, so
  those cases use unsigned blocks.
- A validator that produces no blocks keeps its reputation.

## Limits

- One run with 10 samples per case. Absolute times vary noticeably between runs
  on this laptop, so compare baselines on the same machine under the same load.
- The 22-validator and 12-wave sizes were not run.
