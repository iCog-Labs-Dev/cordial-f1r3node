# PoR weight-epoch benchmark: results summary

Measured revision: `REVISION`, with f1r3node-rust at `525f8e8`.
One laptop run (Linux on WSL2). Times are Criterion median estimates.

## Workload

- 4 and 10 validators: no change, update, skewed update, 1 and 2 excluded
- Four waves of signed history; 2 and 6 further waves for ordering queries
- Block delivery and rating transport are simulated

## Reproduce

See "Weight-epoch tables and charts" in [BENCHMARKS.md](BENCHMARKS.md).

## End to end (10 validators, ms)

| scenario | republish prefix | first new finalization |
| --- | ---: | ---: |
| no change | 200 | 212 |
| update | 159 | 172 |
| update, skewed | 161 | 181 |
| 1 excluded | 200 | 216 |
| 2 excluded | 207 | 210 |

With 4 validators both take 12-42 ms.

## Other measurements (ms)

| Measurement | 4 validators | 10 validators |
| --- | ---: | ---: |
| Epoch installation | 2.5-7.3 | 35-47 |
| Epoch record preparation | 1.7-4.5 | 25-33 |
| Reputation commit | 2.2-2.8 | 2.2-2.4 |
| Penalty admission (excluded cases) | 1.1-2.0 | 1.3-2.4 |
| Reputation update | under 0.02 | under 0.05 |
| Repeat query, old weights, 6 further waves | 0.011-0.016 | 0.037-0.055 |
| Repeat query, after the epoch, 6 further waves | 14-28 | 110-212 |

## Key findings

- After an epoch is installed, a repeat query costs about as much as the first
  one, including when the weights do not change: it replays instead of using a cache.
- At 10 validators, epoch installation and record preparation are the largest
  individual stages. The reputation update is very small.
- Immediate activation rejects signed history with two or more validators, so
  those cases use unsigned blocks.
- A validator that produces no blocks keeps its reputation.

## Limits

- One run with 10 samples per case; small differences between cases may be noise.

