# Docker development cluster

These images build the native `f1r3node-rust` node. Cordial and PoR run as
host-side observers of its finalized blocks. The node keeps its own consensus;
these Compose files do not enable in-node Cordial consensus or enforce PoR
weights.

Place the checkouts beside each other:

```text
cordial-miners/
├── cordial-f1r3node/
└── f1r3node-rust/
```

The Docker build context is their parent directory. `Dockerfile.dockerignore`
limits the context to the source required by both Rust workspaces. The node
includes its default configuration and genesis resources in the binary. The
Compose files mount only local overrides and node data.

## Build and check the image

Run these commands from the `cordial-f1r3node` root:

```bash
test -e docker/.env || cp docker/.env.example docker/.env
docker compose --env-file docker/.env -f docker/standalone.yml build cordial-standalone
just demo-cordial-image-check
```

The first build compiles the release node from the pinned `f1r3node-rust`
checkout. `just demo-cordial-image-check` checks the native node CLI in the
built image. CI builds the same runtime image, in addition to checking the
Compose syntax.

## One node

```bash
just demo-cordial-up
just demo-cordial-wait
just demo-cordial-blocks
just demo-cordial-down
```

`demo-cordial-up` builds the image. Use `demo-cordial-up-prebuilt` after a
successful build if you want to start the existing local image. The standalone
node publishes ports `40400` through `40405` on the host. Stop the node before
starting another service on those ports.

Run adapter conformance separately with `just demo-cordial-conformance`. The
`docker/conformance.yml` service uses the same two source trees and runs the
adapter tests inside the build image.

## Connected four-node cluster

This path starts one bootstrap node and four bonded validators. Each node has
its own data volume. The cluster publishes HTTP and gRPC ports on `127.0.0.1`.

```bash
./docker/scripts/generate-four-node-cluster-certs.sh
just demo-cordial-four-node-cluster-config
just demo-cordial-four-node-cluster-up
just demo-cordial-four-node-cluster-wait
just demo-cordial-four-node-cluster-verify
just demo-cordial-four-node-cluster-ordering
```

The certificate script reads the bootstrap key and certificate from the
`f1r3node-rust` sibling. It keeps existing validator TLS keys. The bootstrap
certificate must match `CORDIAL_BOOTSTRAP_NODE_ID` in `docker/.env`.

The cluster verifier checks network membership and a shared finalized block
window. The ordering script runs on the host. It mirrors the same recent block
window from the four validator gRPC endpoints and compares the Cordial view.
See [the convergence check](../docs/cordial-miners/integration/13-four-node-ordering-convergence.md)
for its parameters. Run the PoR shadow check separately as described in
[the PoR shadow runner guide](../docs/por-shadow-runner.md).

Stop and restart without deleting node data:

```bash
just demo-cordial-four-node-cluster-down
just demo-cordial-four-node-cluster-up
```

Run `just demo-cordial-four-node-cluster-reset` only when you want fresh node
data and a new genesis. The stopped cluster keeps five named volumes.

The local image tag defaults to `cordial-f1r3node:local`. Build it before you
start the cluster. `just demo-cordial-image-check` rejects an image that still
advertises the old `--consensus` flag.

## Disk use

The cluster rotates Docker logs at 20 MB per file, with three files per node.
The sampler requires native Linux, root access to the Docker daemon and its
host files, GNU `date`, `find`, `du`, and `df`, `curl`, and Python 3. Docker Desktop is not
supported: the sampler reads Docker's host log files and volume mountpoints
directly and uses Linux `/proc/uptime`.

Run the sampler with all three positional arguments. The third argument is the
mandatory PoR observer data root:

```bash
por_data_root="$HOME/cordial-por-disk-run"
report_dir="$(mktemp -d /tmp/cordial-cluster-disk.XXXXXX)"
sudo sh docker/scripts/measure-four-node-disk.sh 60 "$report_dir" "$por_data_root"
```

Use a new `report_dir` and supply the existing observer data root in argument
three. The sampler does not stop containers, start observers, or delete data.

Each `disk-growth-report.json` and `disk-growth-report.txt` output reports
initial bytes, final bytes, growth, growth per hour, and bytes per block created
during the status-snapshot window where those values are available:

- Each of the five node containers has separate Docker log bytes, including
  rotated logs; named `/var/lib/rnode` volume bytes; and writable-layer bytes.
  Volume data is measured at Docker's host mountpoint with a filesystem
  boundary, so nested container bind mounts are excluded.
- Each observer has its own allocated `por/` directory bytes and `runner.log`
  file bytes. Root-level `evidence/` is not included. The observer root's
  `rating-exchange/`, if present, is a separate shared category and is not
  assigned to an observer.
- Docker-root filesystem available bytes are host-wide headroom, not component
  storage growth. Other host activity can change this measurement.
- Docker image storage and build cache use exact integer byte totals from the
  Docker Engine `/system/df` API in both snapshots. The sampler saves each API
  response as `before.docker-system-df-api.json` or
  `after.docker-system-df-api.json`, with any request errors alongside it. Raw
  `docker system df -v` output is also saved as `before.docker-system-df.txt`
  and `after.docker-system-df.txt` for inspection.

No grand total is computed. The host-wide filesystem measure is not additive
with node or observer data, and shared categories are not assigned to
individuals. The report does not rank a dominant contributor without a
controlled comparison. Missing or invalid measurements remain unavailable.
UTC start/end timestamps are saved; elapsed time uses the monotonic Linux
clock. Each hourly rate uses the time between that item's own two completed
measurements, so time spent measuring other items is not counted. In observer
`por/` directories, only `shadow-status.json.tmp` is excluded; this is the
temporary file used while atomically replacing `shadow-status.json`. Other
temporary-looking files and all rating-exchange files remain in the measurement.

`blocks_created_during_window` counts unique blocks, by hash, held by any of the
four validators and timestamped between the two observer status snapshots,
finalized or not. A validator stores its own block before announcing it, so a
block that reached no other node is still counted. A candidate that failed its
creator's own validation is never stored and is not counted. A block still being
validated when its node is queried can be missed.

The sampler records Unix milliseconds immediately before the first status copy
and after the last one in `before.status-epoch-ms.txt` and
`after.status-epoch-ms.txt`. The production count includes both endpoints.
The finalized count uses the same snapshots. A block created in the window
may still await finalization, while an earlier block may finalize during it.

Before the window opens, the sampler saves each validator's `/api/status` in
`before.node-1.status.json`, `before.node-2.status.json`, and so on, in the
order recorded in `before.node-urls.txt`. The counter starts each search 20
heights below that validator's own initial finalized height, bounded by genesis.
This includes blocks produced by a lagging validator while it catches up.

After the window closes, the counter polls each validator's `/api/blocks/1`
until the latest height contains a block newer than the window. It then reads
through that height in bounded ranges and deduplicates hashes across validators.
A missing or invalid initial status, mismatched URL order, failed request, or
missing height makes the production count and bytes per block unavailable.

The default node URLs are `http://127.0.0.1:51403`, `52403`, `53403`, and
`54403`. Set `CORDIAL_NODE_URLS` to a space-separated list to query others
(with `sudo`, pass it as `sudo CORDIAL_NODE_URLS="..." sh ...`). If any listed
node cannot be read, the count is unavailable, the disk report is still written,
and the sampler exits nonzero.

`newly_finalized_blocks_observed_by_all_four_observers` counts the additional
common finalized-hash prefix. Bytes per block uses `blocks_created_during_window`
and is available only when that produced count is positive. Sequential status
copies are not atomic, so the finalized common-prefix count may lag the most
advanced observer slightly. Conflicting or regressing finalized sequences make
the finalized count unavailable.

### Controlled experiment

Use a fresh chain and a fresh observer data root for each measured run. A
fresh chain avoids comparing a database that already contains an arbitrary
history; a fresh observer root avoids carrying old finalized hashes, logs, or
evidence into the starting state. `just demo-cordial-four-node-cluster-reset`
removes the cluster's named volumes (`down -v`) and is destructive. Run it
only when those volumes can be discarded, then start and verify the cluster:

```bash
just demo-cordial-four-node-cluster-reset
just demo-cordial-four-node-cluster-up
just demo-cordial-four-node-cluster-wait
just demo-cordial-four-node-cluster-verify
```

Build and verify all four shadow observers with a new data root. Keep the
harness live so the sampler can take its before and after snapshots. It waits
for ready status files and agreement before `--stay-live`:

```bash
cargo build --release -j 1 -p cordial-f1r3node-adapter --bin live_por_shadow
por_data_root="$(mktemp -d "$HOME/cordial-por-disk.XXXXXX")"
printf 'Observer data root: %s\n' "$por_data_root"
python3 docker/scripts/verify-four-node-por-shadow.py \
  --data-root "$por_data_root" \
  --binary target/release/live_por_shadow \
  --skip-node-restart --stay-live
```

Run the sampler in another terminal after the harness reports four-observer
agreement and valid statuses. Replace `$por_data_root` below with the exact
path printed by the harness terminal; shell variables are not shared between
terminals:

```bash
report_dir="$(mktemp -d /tmp/cordial-cluster-disk.XXXXXX)"
sudo sh docker/scripts/measure-four-node-disk.sh 60 "$report_dir" "$por_data_root"
```

Start with a short interval such as 60 seconds because four observer processes
can consume substantial memory. Increase the interval only after checking
host memory and the initial report. `--skip-node-restart` skips the harness's
Docker validator restart; it does not skip the harness's restart of observer
1's `live_por_shadow` runner. The runner is restarted once before the harness
enters stay-live mode, so run the sampler only after the harness has completed
that recovery check. Stop the harness with Ctrl+C after sampling. Preserve the
report directory and observer data root for review.

## Files

| File | Purpose |
|---|---|
| `Dockerfile` and `Dockerfile.dockerignore` | Build the native node and adapter conformance image from sibling checkouts |
| `standalone.yml` and `prebuilt-standalone.yml` | Run one native node |
| `conformance.yml` | Run adapter conformance tests in Docker |
| `four-node-cluster.yml` | Run the connected bootstrap and validator cluster |
| `conf/cordial-standalone.conf` | Standalone node overrides |
| `conf/cordial-four-node-cluster.conf` | Connected-cluster overrides |
| `scripts/generate-four-node-cluster-certs.sh` | Prepare cluster TLS material |
| `scripts/verify-four-node-cluster.sh` | Check connected-cluster finality and agreement |

The old local-intercept demo used a modified node and an in-node
`--consensus cordial-miners` flag. That mode is not part of `f1r3node-rust`.
The connected cluster and host-side ordering script replace that demo.
