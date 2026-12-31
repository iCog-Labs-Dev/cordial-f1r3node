# Four-node cluster disk growth report

Issue: [#267](https://github.com/iCog-Labs-Dev/cordial-f1r3node/issues/267)
Date of run: 2026-12-27

## Result

**Node volumes remain the dominant measured source of disk growth: 91.4% of the four-category sum.** Container logs account for 8.1%, and observer data and logs account for 0.4%.

| Category (30-minute run) | Growth (bytes) | Share | Per hour | Estimated bytes per produced block |
|---|---:|---:|---:|---:|
| Node volumes (5) | 172,068,864 | 91.4% | 343.85 MB | 257,588 |
| Container logs, including rotated (5) | 15,332,693 | 8.1% | 30.64 MB | 22,953 |
| Observer logs and PoR data (4) | 821,451 | 0.4% | 1.64 MB | 1,230 |
| Container writable layers (5) | 0 | 0% | 0 | 0 |
| **Sum of these four categories** | **188,223,008** | **100%** | **376.13 MB** | **281,771** |

The sampler does not report a grand total; this summary adds only the four
categories shown above. MB means 1,000,000 bytes. Docker images, build cache,
and host free space are listed separately below.

## Test conditions

- Duration: 1802.64 s (2026-12-27T13:55:51Z to 14:25:54Z)
- Estimated production count: 668 unique blocks across the queried nodes.
- Finalized blocks: 672 newly finalized blocks observed by all four observers. This can exceed the number created because blocks made before the window can finalize during it.
- Cluster: one boot node and four validators, started from a fresh reset
- Load: heartbeat blocks only, no transactions submitted
- Observers: four `live_por_shadow` observers, default mode, no rating keys; the `rating-exchange` directory was absent at both measurements
- Node image: `cordial-f1r3node:local`, `sha256:6d8aa16e6b7744d3e6e2e7f45c7dcac4047263e560cefd6fd405145e005e2938`, created 2026-12-25T10:16:33+03:00
- Host specs queried 2026-12-28: Arch Linux, kernel `7.3.9-arch1-1`, x86_64; Intel Core i7-1355U (10 cores, 12 logical CPUs); 15 GiB RAM and 4 GiB swap; 1 TB NVMe device with a 335 GB ext4 root partition. During the run, Docker filesystem free space decreased by 192,647,168 bytes, from 222,138,281,984 to 221,945,634,816 bytes.
- Docker client and Compose versions queried 2026-12-28: 29.10.2 and 5.8.1.

The December 27 counter included both boundary seconds in full and used the
first validator's starting height for all four validators. It could include
blocks outside the window or miss blocks produced by a lagging validator.
All bytes-per-block estimates use the original count of 668. The recorded
whole seconds cannot establish the exact count for the millisecond window.

The current sampler records millisecond boundaries and each validator's own
starting height. It rejects incomplete height ranges. A new run is required
to measure production with this counter.

Growth in bytes, category shares and hourly rates are independent of the
block count. Hourly rates use each item's own before/after measurement times.
Observer `por/` measurements exclude only `shadow-status.json.tmp`.

## Growth per node container

| Node | Category | Initial (bytes) | Final (bytes) | Growth (bytes) | Bytes/hour | Estimated bytes/block |
|---|---|---:|---:|---:|---:|---:|
| boot | volume | 21,794,816 | 56,479,744 | 34,684,928 | 69,309,018.08 | 51,923.54 |
| boot | logs | 1,003,556 | 3,065,046 | 2,061,490 | 4,119,295.52 | 3,086.06 |
| boot | writable layer | 4,096 | 4,096 | 0 | 0.0 | 0.0 |
| validator1 | volume | 26,558,464 | 60,907,520 | 34,349,056 | 68,638,625.19 | 51,420.74 |
| validator1 | logs | 1,605,899 | 4,919,033 | 3,313,134 | 6,620,493.46 | 4,959.78 |
| validator1 | writable layer | 12,288 | 12,288 | 0 | 0.0 | 0.0 |
| validator2 | volume | 26,562,560 | 60,833,792 | 34,271,232 | 68,484,252.39 | 51,304.24 |
| validator2 | logs | 1,614,241 | 4,950,615 | 3,336,374 | 6,667,080.98 | 4,994.57 |
| validator2 | writable layer | 12,288 | 12,288 | 0 | 0.0 | 0.0 |
| validator3 | volume | 26,439,680 | 61,087,744 | 34,648,064 | 69,238,429.31 | 51,868.36 |
| validator3 | logs | 1,619,293 | 4,920,892 | 3,301,599 | 6,597,663.29 | 4,942.51 |
| validator3 | writable layer | 12,288 | 12,288 | 0 | 0.0 | 0.0 |
| validator4 | volume | 26,771,456 | 60,887,040 | 34,115,584 | 68,176,626.70 | 51,071.23 |
| validator4 | logs | 1,623,710 | 4,943,806 | 3,320,096 | 6,634,773.60 | 4,970.20 |
| validator4 | writable layer | 12,288 | 12,288 | 0 | 0.0 | 0.0 |

## Growth per observer

| Observer | Category | Initial (bytes) | Final (bytes) | Growth (bytes) | Bytes/hour | Estimated bytes/block |
|---|---|---:|---:|---:|---:|---:|
| validator-1 | `por/` | 40,960 | 90,112 | 49,152 | 98,228.15 | 73.58 |
| validator-1 | `runner.log` | 6,660 | 164,479 | 157,819 | 315,397.95 | 236.26 |
| validator-2 | `por/` | 40,960 | 90,112 | 49,152 | 98,229.78 | 73.58 |
| validator-2 | `runner.log` | 4,931 | 161,273 | 156,342 | 312,451.40 | 234.04 |
| validator-3 | `por/` | 40,960 | 90,112 | 49,152 | 98,231.96 | 73.58 |
| validator-3 | `runner.log` | 4,931 | 159,770 | 154,839 | 309,452.79 | 231.79 |
| validator-4 | `por/` | 40,960 | 90,112 | 49,152 | 98,233.60 | 73.58 |
| validator-4 | `runner.log` | 4,931 | 160,774 | 155,843 | 311,464.51 | 233.30 |

## Inside the node volumes

Supplementary folder-level `du` snapshots were captured immediately before and
after the sampler run. They span a slightly wider interval than the sampler's
mountpoint measurements: their combined root growth is 173,019,136 bytes,
950,272 bytes above the sampler's 172,068,864-byte volume total. Use this table
to compare subdirectories, not to reconcile exactly with the sampler total.

| Folder | Growth (bytes) | Share of supplementary `du` total |
|---|---:|---:|
| `rspace` | 75,014,144 | 43.4% |
| of which `rspace/cold` | 56,901,632 | 32.9% |
| of which `rspace/history` | 18,112,512 | 10.5% |
| `reporting` | 52,744,192 | 30.5% |
| `blockstorage` | 34,824,192 | 20.1% |
| `dagstorage` | 10,436,608 | 6.0% |
| **Supplementary `du` total** | **173,019,136** | **100%** |

## Images, build cache and host space

| Item (host-wide) | Before | After | Growth |
|---|---:|---:|---:|
| Docker images (bytes) | 248,648,996 | 248,648,996 | 0 |
| Docker build cache (bytes) | 27,374,293,197 | 27,374,293,197 | 0 |
| Host free space (bytes) | 222,138,281,984 | 221,945,634,816 | -192,647,168 |

Image and build-cache totals come from the exact Docker Engine `/system/df` API
snapshots. Image use was unchanged from the Dec 25 run; build-cache use was
unchanged during this run and 16,435,015,680 bytes higher than the Dec 25
snapshot. The host free-space change includes all host activity and is not
attributed to the cluster.

## Earlier shorter runs

| Run | Duration | Finalized blocks | Node volumes | Container logs | Observers |
|---|---:|---:|---:|---:|---:|
| A | 62.34 s | 24 | 3.38 MB (~85%) | 0.56 MB (~14%) | 0.04 MB (~1%) |
| B | 603.09 s | 224 | 58.96 MB (91.7%) | 5.04 MB (7.8%) | 0.28 MB (0.4%) |

Node volumes were the largest category in all reported runs.

## Limits

- No transactions were submitted, so a loaded cluster may grow differently.
- The 30-minute run predates the block counter fix. Longer-term behavior was not measured.
- No container log reached the 20 MB rotation size. At the measured validator log rate, filling three 20 MB log files would take roughly 9 hours from empty, assuming a constant rate.
- `runner.log` is outside Docker's log limit and grew about 0.31 MB per hour per observer.
- Supplementary node-volume folder snapshots cover a slightly wider interval than the sampler's measurements.

## Reproduce

Run from the repository root. **The reset command deletes node data.**

Terminal 1, cluster and observers:

```sh
test -e docker/.env || cp docker/.env.example docker/.env
just demo-cordial-build
./docker/scripts/generate-four-node-cluster-certs.sh
just demo-cordial-four-node-cluster-config
just demo-cordial-four-node-cluster-reset
just demo-cordial-four-node-cluster-up
just demo-cordial-four-node-cluster-wait
just demo-cordial-four-node-cluster-verify

cargo build --release -j 1 -p cordial-f1r3node-adapter --bin live_por_shadow
por_root="$(mktemp -d "$HOME/cordial-por-disk.XXXXXX")"
printf 'Observer data root: %s\n' "$por_root"
python3 docker/scripts/verify-four-node-por-shadow.py \
  --data-root "$por_root" \
  --binary target/release/live_por_shadow \
  --skip-node-restart --stay-live
```

Wait for the harness to print `LIVE` after its recovery check. In Terminal 2,
capture the folder sizes for all five containers on either side of the sampler.

```sh
read -r -p "Observer data root from Terminal 1: " por_root
report_dir="$(mktemp -d /tmp/cordial-cluster-disk.XXXXXX)"
printf 'Report directory: %s\n' "$report_dir"

snapshot_folders() {
  for node in cordial-boot cordial.validator1 cordial.validator2 cordial.validator3 cordial.validator4; do
    docker exec "$node" du -B1 -d2 /var/lib/rnode >"$report_dir/$1.$node.du" || return 1
  done
}

sudo -v &&
  snapshot_folders before &&
  sudo sh docker/scripts/measure-four-node-disk.sh 1800 "$report_dir" "$por_root" &&
  snapshot_folders after
```

After both snapshots succeed, sum each folder's growth in bytes across the
five containers. Each parent already includes its children. Use the
`/var/lib/rnode` row as the denominator for the folder shares.

```sh
awk -F '\t' '
  FILENAME ~ /\/before\./ { growth[$2] -= $1; next }
  { growth[$2] += $1 }
  END { for (path in growth) printf "%.0f\t%s\n", growth[path], path }
' "$report_dir"/before.*.du "$report_dir"/after.*.du | sort -nr
```

The sampler writes its JSON and text reports alongside the `.du` files.
Stop the observer harness with Ctrl+C after sampling and preserve both directories.

## Follow-up

Open a retention/compaction issue for `rspace` and `reporting`. Together they
accounted for 73.8% of the growth in the supplementary folder snapshots.
