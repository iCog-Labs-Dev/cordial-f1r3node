# Four-node cluster disk growth report

Issue: [#267](https://github.com/iCog-Labs-Dev/cordial-f1r3node/issues/267)
Date of run: 2027-01-02

## Result

**Node volumes remain the dominant measured source of disk growth: 91.4% of the four-category sum.** Container logs account for 8.1%, and observer data and logs account for 0.5%.

| Category (30-minute run) | Growth (bytes) | Share | Per hour | Bytes per produced block |
|---|---:|---:|---:|---:|
| Node volumes (5) | 169,193,472 | 91.4% | 338.13 MB | 259,499 |
| Container logs, including rotated (5) | 15,032,467 | 8.1% | 30.04 MB | 23,056 |
| Observer logs and PoR data (4) | 847,711 | 0.5% | 1.69 MB | 1,300 |
| Container writable layers (5) | 0 | 0% | 0 | 0 |
| **Sum of these four categories** | **185,073,650** | **100%** | **369.87 MB** | **283,855** |

The sampler does not report a grand total; this summary adds only the four
categories shown above. MB means 1,000,000 bytes. Docker images, build cache,
and host free space are listed separately below.

## Test conditions

- Duration: 1802.75 s (2027-01-02T07:55:11Z to 08:25:13Z)
- Production count: 652 unique blocks across the queried nodes.
- Finalized blocks: 644 newly finalized blocks observed by all four observers
- Cluster: one boot node and four validators, started from a fresh reset
- Load: heartbeat blocks only, no transactions submitted
- Observers: four `live_por_shadow` observers, default mode, no rating keys; the `rating-exchange` directory was absent at both measurements
- Node image: `cordial-f1r3node:local`, `sha256:6d8aa16e6b7744d3e6e2e7f45c7dcac4047263e560cefd6fd405145e005e2938`, created 2026-12-25T10:16:33+03:00
- Host specs queried 2026-12-28: Arch Linux, kernel `7.3.9-arch1-1`, x86_64; Intel Core i7-1355U (10 cores, 12 logical CPUs); 15 GiB RAM and 4 GiB swap; 1 TB NVMe device with a 335 GB ext4 root partition. During the run, Docker filesystem free space increased by 1,938,571,264 bytes, from 133,777,768,448 to 135,716,339,712 bytes.
- Docker client and Compose versions queried 2026-12-28: 29.10.2 and 5.8.1.

The block count covers a millisecond window and pages from each validator's
own starting height. A block still being validated when its node was queried
can be missed.

Growth in bytes, category shares and hourly rates are independent of the
block count. Hourly rates use each item's own before/after measurement times.
Observer `por/` measurements exclude only `shadow-status.json.tmp`.

## Growth per node container

| Node | Category | Initial (bytes) | Final (bytes) | Growth (bytes) | Bytes/hour | Bytes/block |
|---|---|---:|---:|---:|---:|---:|
| boot | volume | 26,931,200 | 61,120,512 | 34,189,312 | 68,326,619.85 | 52,437.60 |
| boot | logs | 1,272,674 | 3,272,463 | 1,999,789 | 3,996,536.19 | 3,067.16 |
| boot | writable layer | 4,096 | 4,096 | 0 | 0.0 | 0.0 |
| validator1 | volume | 31,416,320 | 64,991,232 | 33,574,912 | 67,098,381.91 | 51,495.26 |
| validator1 | logs | 2,045,642 | 5,302,062 | 3,256,420 | 6,507,850.65 | 4,994.51 |
| validator1 | writable layer | 12,288 | 12,288 | 0 | 0.0 | 0.0 |
| validator2 | volume | 31,346,688 | 65,048,576 | 33,701,888 | 67,352,887.15 | 51,690.01 |
| validator2 | logs | 2,039,930 | 5,272,187 | 3,232,257 | 6,459,561.67 | 4,957.45 |
| validator2 | writable layer | 12,288 | 12,288 | 0 | 0.0 | 0.0 |
| validator3 | volume | 31,465,472 | 65,163,264 | 33,697,792 | 67,344,701.34 | 51,683.73 |
| validator3 | logs | 2,019,615 | 5,279,878 | 3,260,263 | 6,515,639.27 | 5,000.40 |
| validator3 | writable layer | 12,288 | 12,288 | 0 | 0.0 | 0.0 |
| validator4 | volume | 31,342,592 | 65,372,160 | 34,029,568 | 68,008,507.44 | 52,192.59 |
| validator4 | logs | 2,027,304 | 5,311,042 | 3,283,738 | 6,562,590.52 | 5,036.41 |
| validator4 | writable layer | 12,288 | 12,288 | 0 | 0.0 | 0.0 |

## Growth per observer

| Observer | Category | Initial (bytes) | Final (bytes) | Growth (bytes) | Bytes/hour | Bytes/block |
|---|---|---:|---:|---:|---:|---:|
| validator-1 | `por/` | 45,056 | 94,208 | 49,152 | 98,231.42 | 75.39 |
| validator-1 | `runner.log` | 26,117 | 191,564 | 165,447 | 330,646.02 | 253.75 |
| validator-2 | `por/` | 45,056 | 94,208 | 49,152 | 98,230.87 | 75.39 |
| validator-2 | `runner.log` | 24,394 | 188,342 | 163,948 | 327,650.26 | 251.45 |
| validator-3 | `por/` | 45,056 | 94,208 | 49,152 | 98,230.33 | 75.39 |
| validator-3 | `runner.log` | 25,119 | 187,093 | 161,974 | 323,705.22 | 248.43 |
| validator-4 | `por/` | 45,056 | 94,208 | 49,152 | 98,230.33 | 75.39 |
| validator-4 | `runner.log` | 24,388 | 184,122 | 159,734 | 319,230.35 | 244.99 |

## Inside the node volumes

Supplementary folder-level `du` snapshots were captured immediately before and
after the sampler run. They span a slightly wider interval than the sampler's
mountpoint measurements: their combined root growth is 169,676,800 bytes,
483,328 bytes above the sampler's 169,193,472-byte volume total. Use this table
to compare subdirectories, not to reconcile exactly with the sampler total.

| Folder | Growth (bytes) | Share of supplementary `du` total |
|---|---:|---:|
| `rspace` | 71,032,832 | 41.9% |
| of which `rspace/cold` | 53,776,384 | 31.7% |
| of which `rspace/history` | 17,256,448 | 10.2% |
| `reporting` | 51,814,400 | 30.5% |
| `blockstorage` | 33,714,176 | 19.9% |
| `dagstorage` | 13,115,392 | 7.7% |
| **Supplementary `du` total** | **169,676,800** | **100%** |

## Images, build cache and host space

| Item (host-wide) | Before | After | Growth |
|---|---:|---:|---:|
| Docker images (bytes) | 248,648,996 | 248,648,996 | 0 |
| Docker build cache (bytes) | 27,061,861,676 | 27,061,861,676 | 0 |
| Host free space (bytes) | 133,777,768,448 | 135,716,339,712 | +1,938,571,264 |

Image and build-cache totals come from the exact Docker Engine `/system/df` API
snapshots. Image and build-cache use were unchanged during this run. The host
free-space change includes all host activity and is not attributed to the
cluster.

## Limits

- No transactions were submitted, so a loaded cluster may grow differently.
- Longer-term behavior was not measured.
- No container log reached the 20 MB rotation size; the largest was 5,311,042 bytes.
- `runner.log` is outside Docker's log limit and grew 0.32 to 0.33 MB per hour per observer.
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
accounted for 72.4% of the growth in the supplementary folder snapshots.