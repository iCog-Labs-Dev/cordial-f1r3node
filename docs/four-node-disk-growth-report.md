# Four-node cluster disk growth report

Issue: [#267](https://github.com/iCog-Labs-Dev/cordial-f1r3node/issues/267)
Date of runs: 2026-12-25

These figures are from the earlier run and use its original counting and timing
method. Rerun the experiment after the issue 267 sampler changes before using
this report as the current result.

## Result

**Node volumes are the dominant source of disk growth: 91.5% of measured growth in the 30-minute run.** Inside the volumes, `rspace` is the largest folder (42.8%), followed by `reporting` (29.6%).

| Category (30-minute run) | Growth (bytes) | Share | Per hour | Per finalized block (bytes) |
|---|---:|---:|---:|---:|
| Node volumes (5) | 174,366,720 | 91.5% | 348.4 MB | 257,939 |
| Container logs, including rotated (5) | 15,396,713 | 8.1% | 30.8 MB | 22,776 |
| Observer logs and PoR data (4) | 796,770 | 0.4% | 1.6 MB | 1,179 |
| Container writable layers (5) | 0 | 0% | 0 | 0 |
| **Total of these four** | **190,560,203** | **100%** | **380.7 MB** | **281,894** |

MB means 1,000,000 bytes. Images and build cache are shared across the host and are listed separately below.

## Test conditions

- Duration: 1801.84 s (2026-12-25T08:35:46Z to 09:05:47Z)
- Blocks created during the window: 664 unique blocks with a timestamp inside it, as seen by the boot node. Counted from the node's block API after the run.
- Finalized blocks: 676 newly finalized blocks observed by all four observers. This can exceed the number created, because blocks made before the window can be finalized during it.
- Cluster: one boot node and four validators, started from a fresh reset
- Load: heartbeat blocks only, no transactions submitted
- Observers: four `live_por_shadow` observers, default mode, no rating keys
- Code: the run began before commit `ad68d6b` (committed at 11:38:39 +03:00), with `b2dbf48` as its parent. The exact uncommitted working-tree state at run start was not recorded, so the precise sampler code used cannot be determined. `f1r3node-rust` was at `525f8e8b5`.
- Node image: `cordial-f1r3node:local`, `sha256:6d8aa16e6b7744d3e6e2e7f45c7dcac4047263e560cefd6fd405145e005e2938`, created 2026-12-25T10:16:33+03:00
- Observer binary toolchain: not recorded
- Host: 15 GiB RAM, 4 GiB swap, 335G disk

Hourly figures for this run divide by the whole 1801.84 s, which includes time spent taking snapshots, so they may be low by up to about 0.1%. Temporary observer files were not excluded in this run. The sampler has since been changed on both points; this run was not repeated.

## Growth per node container

| Node | Category | Initial (bytes) | Final (bytes) | Growth (bytes) | Bytes/hour | Bytes/finalized block |
|---|---|---:|---:|---:|---:|---:|
| boot | volume | 11,337,728 | 45,903,872 | 34,566,144 | 69,061,692 | 51,133 |
| boot | logs | 369,707 | 2,452,582 | 2,082,875 | 4,161,496 | 3,081 |
| boot | writable layer | 4,096 | 4,096 | 0 | 0 | 0 |
| validator1 | volume | 15,785,984 | 50,278,400 | 34,492,416 | 68,914,386 | 51,024 |
| validator1 | logs | 573,222 | 3,909,937 | 3,336,715 | 6,666,615 | 4,936 |
| validator1 | writable layer | 12,288 | 12,288 | 0 | 0 | 0 |
| validator2 | volume | 15,802,368 | 51,326,976 | 35,524,608 | 70,976,662 | 52,551 |
| validator2 | logs | 573,564 | 3,903,908 | 3,330,344 | 6,653,886 | 4,927 |
| validator2 | writable layer | 12,288 | 12,288 | 0 | 0 | 0 |
| validator3 | volume | 15,826,944 | 50,925,568 | 35,098,624 | 70,125,564 | 51,921 |
| validator3 | logs | 575,866 | 3,895,157 | 3,319,291 | 6,631,803 | 4,910 |
| validator3 | writable layer | 12,288 | 12,288 | 0 | 0 | 0 |
| validator4 | volume | 15,900,672 | 50,585,600 | 34,684,928 | 69,299,017 | 51,309 |
| validator4 | logs | 575,838 | 3,903,326 | 3,327,488 | 6,648,180 | 4,922 |
| validator4 | writable layer | 12,288 | 12,288 | 0 | 0 | 0 |

## Growth per observer

| Observer | Category | Initial (bytes) | Final (bytes) | Growth (bytes) | Bytes/hour | Bytes/finalized block |
|---|---|---:|---:|---:|---:|---:|
| validator-1 | `por/` | 24,576 | 73,728 | 49,152 | 98,204 | 73 |
| validator-1 | `runner.log` | 15,708 | 165,872 | 150,164 | 300,021 | 222 |
| validator-2 | `por/` | 24,576 | 73,728 | 49,152 | 98,204 | 73 |
| validator-2 | `runner.log` | 13,490 | 163,159 | 149,669 | 299,032 | 221 |
| validator-3 | `por/` | 24,576 | 73,728 | 49,152 | 98,204 | 73 |
| validator-3 | `runner.log` | 13,490 | 163,154 | 149,664 | 299,022 | 221 |
| validator-4 | `por/` | 24,576 | 73,728 | 49,152 | 98,204 | 73 |
| validator-4 | `runner.log` | 13,491 | 164,156 | 150,665 | 301,022 | 223 |

The `rating-exchange` directory was absent because no rating keys were used, so it was not measured.

## Inside the node volumes

Growth summed over all five nodes, from `du` snapshots taken before and after the run.
Totals come from the sampler. The `du` snapshots, taken inside the containers,
give only the folder breakdown. They read higher by a constant 20,480 bytes
(boot) or 16,384 bytes (each validator), which cancels out in the growth
figures.

| Folder | Growth (bytes) | Share of volume growth |
|---|---:|---:|
| `rspace` | 74,633,216 | 42.8% |
| of which `rspace/cold` | 57,393,152 | 32.9% |
| of which `rspace/history` | 17,240,064 | 9.9% |
| `reporting` | 51,671,040 | 29.6% |
| `blockstorage` | 34,467,840 | 19.8% |
| `dagstorage` | 13,594,624 | 7.8% |
| **Total** | **174,366,720** | **100%** |

## Images, build cache and host space

| Item (host-wide) | Before (bytes) | After (bytes) | Growth |
|---|---:|---:|---:|
| Docker images | 248,648,996 | 248,648,996 | 0 |
| Docker build cache | 10,939,277,517 | 10,939,277,517 | 0 |
| Host free space | 250,598,043,648 | 250,393,559,040 | -204,484,608 |

The image and cache values come from the Docker API (`/system/df`), because the sampler reports them as unavailable when Docker prints rounded sizes. The change in host free space includes all activity on the host and is not attributed to the cluster.

## Earlier shorter runs

| Run | Duration | Finalized blocks | Node volumes | Container logs | Observers |
|---|---:|---:|---:|---:|---:|
| A | 62.34 s | 24 | 3.38 MB (~85%) | 0.56 MB (~14%) | 0.04 MB (~1%) |
| B | 603.09 s | 224 | 58.96 MB (91.7%) | 5.04 MB (7.8%) | 0.28 MB (0.4%) |

Node volumes were the largest category in all three runs.

## Limits

- No transactions were submitted, so a loaded cluster may grow differently.
- Only one 30-minute run was made; longer-term behaviour was not measured.
- No container log reached the 20 MB rotation size. At the measured rate, a validator would fill its three log files after roughly 9 hours (an estimate that assumes a constant rate). After that, rotation hides how much was written.
- `runner.log` is outside Docker's log limit and grew about 0.3 MB per hour per observer.
- What `rspace` and `reporting` store has not been checked in the node code.

## Reproduce

Run from the repository root. **The reset command deletes node data.**

Terminal 1, cluster and observers:

```sh
just demo-cordial-four-node-cluster-reset
just demo-cordial-four-node-cluster-up
just demo-cordial-four-node-cluster-wait
sleep 150
just demo-cordial-four-node-cluster-verify
por_root="$(mktemp -d "$HOME/cordial-por-disk.XXXXXX")"; echo "$por_root"
python3 docker/scripts/verify-four-node-por-shadow.py \
  --data-root "$por_root" \
  --binary target/release/live_por_shadow \
  --skip-node-restart --stay-live
```

Terminal 2, measurement:

```sh
out=~/cordial-issue-267/run-30min; mkdir -p "$out"
read -r -p "Paste the data root printed in terminal 1: " por; echo "$por"

snap() {
  for n in cordial-boot cordial.validator{1..4}; do
    docker exec $n du -B1 -d2 /var/lib/rnode > "$out/$n-$1.du"
  done
  sudo curl -s --unix-socket /var/run/docker.sock http://localhost/system/df > "$out/docker-df-$1.json"
  curl -s http://127.0.0.1:55403/api/status > "$out/status-$1.json"
}

sudo -v && snap before &&
sudo sh docker/scripts/measure-four-node-disk.sh 1800 "$out/sampler" "$por"
snap after
```

`sudo` may ask for the password again during the final snapshot.

## Follow-up

Open a retention/compaction issue for node volumes, starting with `rspace` (mainly `cold`) and `reporting`.
