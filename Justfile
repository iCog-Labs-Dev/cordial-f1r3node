set shell := ["bash", "-eu", "-o", "pipefail", "-c"]

toolchain := "nightly-2026-02-09"
docker_env := "docker/.env"
docker_standalone := "docker/standalone.yml"
docker_prebuilt_standalone := "docker/prebuilt-standalone.yml"
docker_conformance := "docker/conformance.yml"
docker_four_node_cluster := "docker/four-node-cluster.yml"
demo_data := "/tmp/cordial-f1r3node-demo"

default:
    just --list

fmt:
    cargo +{{toolchain}} fmt -p cordial-miners-core -p cordial-f1r3node-adapter -p cordial-f1r3space-adapter

clippy:
    cargo +{{toolchain}} clippy -p cordial-miners-core -p cordial-f1r3node-adapter -p cordial-f1r3space-adapter --all-targets --all-features --no-deps -- -D warnings

build:
    cargo +{{toolchain}} build --workspace

test:
    cargo +{{toolchain}} test --workspace

test-core:
    cargo +{{toolchain}} test -p cordial-miners-core

test-adapter:
    cargo +{{toolchain}} test -p cordial-f1r3node-adapter

# Run end-to-end Rholang execution tests (Phase 4.2).
# Requires a bootstrapped f1r3node RuntimeManager (LMDB + Rholang interpreter).
# See docs/cordial-miners/integration/20-e2e-rholang-execution-test.md for setup.
e2e-rholang:
    cargo +{{toolchain}} test -p cordial-f1r3space-adapter --test test_e2e_execution -- --ignored --nocapture


test-consensus-flag:
    cargo +{{toolchain}} test -p cordial-f1r3node-adapter parses_consensus_flag_for_cordial_miners -- --exact --nocapture

test-cordial-startup:
    cargo +{{toolchain}} test -p cordial-f1r3node-adapter startup_with_cordial_mode_returns_cordial_stub -- --exact --nocapture

check-core-boundaries:
    ./scripts/check_core_boundaries.sh

ci:
    just fmt
    just clippy
    just build
    just test
    just check-core-boundaries

# Issue #285: validate Rust slashing fixtures and replay the Lean reference.
slashing-conformance:
    bash scripts/slashing_conformance.sh

weight-epoch-conformance:
    bash scripts/weight_epoch_conformance.sh

lean-build:
    cd lean && lake build

lean-check-sorry:
    cd lean && lake build 2>&1 | tee /tmp/lean-build.log
    ! grep -q "declaration uses 'sorry'" /tmp/lean-build.log

# Generate deterministic Rust traces, then independently replay
# the positive and deliberately-invalid cases through the Lean CMRef.
trace-conformance-rust:
    cargo +{{toolchain}} build -j 2 -p cordial-miners-core
    cargo +{{toolchain}} test -j 2 -p cordial-miners-core
    cargo +{{toolchain}} test -j 2 -p cordial-miners-core --features trace
    cargo +{{toolchain}} test -j 2 -p cordial-miners-core --features trace --test generate_trace_fixtures generate_all_fixtures -- --exact --nocapture --test-threads=1

trace-conformance-lean:
    cd lean && lake build replay_runner conformance_tests
    cd lean && lake exe replay_runner
    cd lean && lake exe conformance_tests
    just lean-check-sorry

quorum-threshold-mutation:
    bash scripts/quorum_threshold_mutation_test.sh

trace-conformance: trace-conformance-rust trace-conformance-lean quorum-threshold-mutation

demo-cordial-env:
    test -e {{docker_env}} || cp docker/.env.example {{docker_env}}

demo-cordial-config: demo-cordial-env
    docker compose --env-file {{docker_env}} -f {{docker_standalone}} config >/dev/null
    docker compose --env-file {{docker_env}} -f {{docker_prebuilt_standalone}} config >/dev/null
    docker compose --env-file {{docker_env}} -f {{docker_conformance}} config >/dev/null
    docker compose --env-file {{docker_env}} -f {{docker_four_node_cluster}} config >/dev/null
    echo "Cordial Miners compose files are valid."

demo-cordial-image-check: demo-cordial-env
    image="$(grep '^CORDIAL_F1R3NODE_IMAGE=' {{docker_env}} | cut -d= -f2-)"; help="$(docker run --rm --entrypoint /opt/docker/bin/node "$image" run --help 2>&1)"; grep -q -- '--native-token-name' <<<"$help"; ! grep -q -- '--consensus' <<<"$help"; echo "$image runs the native f1r3node-rust CLI"

demo-cordial-build: demo-cordial-env
    docker compose --env-file {{docker_env}} -f {{docker_standalone}} build cordial-standalone

demo-cordial-conformance: demo-cordial-env
    docker compose --env-file {{docker_env}} -f {{docker_conformance}} run --rm cordial-conformance

demo-cordial-conformance-local:
    cargo test -p cordial-f1r3node-adapter --test conformance

demo-cordial-up: demo-cordial-env
    docker compose --env-file {{docker_env}} -f {{docker_standalone}} up -d --build

demo-cordial-up-prebuilt: demo-cordial-env demo-cordial-image-check
    docker compose --env-file {{docker_env}} -f {{docker_prebuilt_standalone}} up -d

demo-cordial-wait:
    timeout 180 bash -c 'until curl -fsS http://127.0.0.1:40403/api/status >/dev/null; do sleep 5; done'
    curl -s http://127.0.0.1:40403/api/status | jq

demo-cordial-status:
    curl -s http://127.0.0.1:40403/api/status | jq

demo-cordial-propose:
    curl -s -X POST http://127.0.0.1:40405/api/propose

demo-cordial-blocks:
    curl -s http://127.0.0.1:40403/api/blocks/10 | jq

demo-cordial-logs:
    docker compose --env-file {{docker_env}} -f {{docker_standalone}} logs --tail=160 cordial-standalone

demo-cordial-smoke: demo-cordial-status demo-cordial-propose demo-cordial-blocks

demo-cordial-four-node-cluster-config: demo-cordial-env
    docker compose --env-file {{docker_env}} -f {{docker_four_node_cluster}} config >/dev/null
    echo "Cordial Miners real four-node cluster compose file is valid."

demo-cordial-four-node-cluster-up: demo-cordial-env demo-cordial-image-check
    docker compose --env-file {{docker_env}} -f {{docker_four_node_cluster}} up -d

demo-cordial-four-node-cluster-up-legacy: demo-cordial-env demo-cordial-image-check
    docker-compose --env-file {{docker_env}} -f {{docker_four_node_cluster}} up

demo-cordial-four-node-cluster-wait:
    timeout 300 bash -c 'for port in 55403 51403 52403 53403 54403; do until curl -fsS "http://127.0.0.1:${port}/api/status" >/dev/null; do sleep 5; done; done'

demo-cordial-four-node-cluster-status:
    for port in 55403 51403 52403 53403 54403; do echo "node http:${port}"; curl -s "http://127.0.0.1:${port}/api/status" | jq '{networkId,isValidator,isReady,peers,nodes,lastFinalizedBlockNumber}'; done

demo-cordial-four-node-cluster-verify: demo-cordial-four-node-cluster-up
    docker compose --env-file {{docker_env}} -f {{docker_four_node_cluster}} run --rm cordial-four-node-cluster-verifier

demo-cordial-four-node-cluster-ordering:
    ./docker/scripts/verify-four-node-cluster-ordering.sh

# Start the PoR smoke cluster with a new project and fresh volumes by default.
# Set POR_COMPOSE_PROJECT to restart a specific project's preserved volumes.
demo-por-four-node-up: demo-cordial-env
    #!/usr/bin/env bash
    set -euo pipefail
    project="${POR_COMPOSE_PROJECT:-por-demo-$(date -u +%Y%m%d%H%M%S)-$RANDOM}"
    echo "Starting PoR smoke project: $project"
    CORDIAL_F1R3NODE_IMAGE="${POR_DEMO_IMAGE:-cordial-f1r3node:migrated}" COMPOSE_PROJECT_NAME="$project" \
      docker compose --env-file {{docker_env}} -f {{docker_four_node_cluster}} \
      -f docker/four-node-por-smoke-override.yml up -d

nodes-up: demo-por-four-node-up

# Stop the running PoR smoke cluster and retain its volumes.
demo-por-four-node-down: demo-cordial-env
    #!/usr/bin/env bash
    set -euo pipefail
    running_project="$(docker inspect por-smoke-boot 2>/dev/null | jq -r '.[0].Config.Labels["com.docker.compose.project"] // empty' || true)"
    project="${POR_COMPOSE_PROJECT:-$running_project}"
    if [ -z "$project" ]; then echo 'No PoR smoke project found'; exit 1; fi
    echo "Stopping PoR smoke project: $project (volumes retained)"
    COMPOSE_PROJECT_NAME="$project" docker compose --env-file {{docker_env}} \
      -f {{docker_four_node_cluster}} -f docker/four-node-por-smoke-override.yml down

nodes-down: demo-por-four-node-down

# Run the finalized full-history tau check against the PoR smoke ports.
# Start this near the beginning of a fresh four-node cluster run.
demo-por-four-node-tau:
    #!/usr/bin/env bash
    set -euo pipefail
    echo 'Waiting for all four validators to expose finalized blocks (height >= 9)...'
    deadline=$((SECONDS + 600))
    while :; do
      ready=true
      for port in 61003 62003 63003 64003; do
        if ! curl -fsS --max-time 5 "http://127.0.0.1:$port/api/last-finalized-block" >/dev/null 2>&1; then
          ready=false
          break
        fi
        height="$(curl -fsS --max-time 5 "http://127.0.0.1:$port/api/blocks/16" 2>/dev/null |
          jq -r '[.[] | (.blockInfo // .) | .blockNumber] | max // 0' 2>/dev/null)" || ready=false
        if [[ ! "$height" =~ ^[0-9]+$ ]] || ((height < 9)); then
          ready=false
          break
        fi
      done
      if "$ready"; then break; fi
      if ((SECONDS >= deadline)); then
        echo 'ERROR: validators did not expose finalized blocks at height 9 within 600s' >&2
        exit 1
      fi
      sleep 5
    done
    echo 'All four finalized-block APIs are ready.'
    nodes="$(mktemp)"
    trap 'rm -f "$nodes"' EXIT
    printf '%s\n' \
      'por-smoke-validator-1 http://127.0.0.1:61001 http://127.0.0.1:61003' \
      'por-smoke-validator-2 http://127.0.0.1:62001 http://127.0.0.1:62003' \
      'por-smoke-validator-3 http://127.0.0.1:63001 http://127.0.0.1:63003' \
      'por-smoke-validator-4 http://127.0.0.1:64001 http://127.0.0.1:64003' > "$nodes"
    CORDIAL_ORDER_NODES_FILE="$nodes" \
    CORDIAL_ORDER_BONDS_FILE=docker/genesis/cordial-bonds.txt \
    CORDIAL_ORDER_BINARY="${CORDIAL_ORDER_BINARY:-target/release/live_mirror_check}" \
    CORDIAL_ORDER_NODE_TIMEOUT="${CORDIAL_ORDER_NODE_TIMEOUT:-600}" \
    CORDIAL_TAU_MIN_NEW_HEIGHTS="${CORDIAL_TAU_MIN_NEW_HEIGHTS:-3}" \
    CORDIAL_TAU_PROGRESS_TIMEOUT="${CORDIAL_TAU_PROGRESS_TIMEOUT:-600}" \
      ./docker/scripts/verify-four-node-cluster-tau.sh

tau-check: demo-por-four-node-tau

# Check signed checkpoint ratings, PoR convergence, and observer recovery.
# Prepare private demo rating keys from the effective Compose validator keys.
# POR_RATING_KEYS_DIR can instead point to existing owner-readable key files.
demo-por-four-node-shadow:
    #!/usr/bin/env bash
    set -euo pipefail
    umask 077
    epoch_delay_waves="${POR_EPOCH_DELAY_WAVES:-2}"
    root="${POR_SHADOW_DATA_ROOT:-$(mktemp -d /tmp/por-live.XXXXXX)}"
    if [ -n "${POR_RATING_KEYS_DIR:-}" ]; then
      keys="$POR_RATING_KEYS_DIR"
    else
      keys="$(mktemp -d /tmp/por-rating-keys.XXXXXX)"
      trap 'rm -rf -- "$keys"' EXIT
      compose_config="$(docker compose --env-file {{docker_env}} \
        -f {{docker_four_node_cluster}} -f docker/four-node-por-smoke-override.yml \
        config --format json)"
      for i in 1 2 3 4; do
        private_key="$(jq -er --arg service "cordial-validator-$i" \
          '.services[$service].environment.CORDIAL_NODE_VALIDATOR_PRIVATE_KEY' \
          <<<"$compose_config")"
        if [[ ! "$private_key" =~ ^[[:xdigit:]]{64}$ ]]; then
          echo "Invalid validator-$i private key in Compose configuration" >&2
          exit 1
        fi
        printf '%s\n' "$private_key" > "$keys/validator-$i.key"
      done
      unset compose_config private_key
    fi
    echo "PoR evidence: $root/evidence"
    python3 -u docker/scripts/verify-four-node-por-shadow.py \
      --data-root "$root" \
      --binary target/release/live_por_shadow \
      --rating-keys-dir "$keys" \
      --rating-exchange-dir "$root/exchange" \
      --checkpoint-ratings --commit-complete-ratings \
      --checkpoint-epoch-delay-waves "$epoch_delay_waves" \
      --min-finalized-blocks 16 --min-por-round 1 \
      --grpc-ports 61001 62001 63001 64001 \
      --skip-node-restart --timeout-seconds 1200

# Start before nodes-up when using a fresh checkpoint data root and epoch delay.
por-check: demo-por-four-node-shadow

demo-cordial-four-node-cluster-blocks:
    for port in 51403 52403 53403 54403; do echo "node http:${port}"; curl -s "http://127.0.0.1:${port}/api/blocks/10" | jq '[.[].blockInfo | {blockNumber,blockHash,sender,seqNum,deployCount,isFinalized}]'; done

demo-cordial-four-node-cluster-logs: demo-cordial-env
    docker compose --env-file {{docker_env}} -f {{docker_four_node_cluster}} logs --tail=120 cordial-boot cordial-validator-1 cordial-validator-2 cordial-validator-3 cordial-validator-4

demo-cordial-four-node-cluster-down: demo-cordial-env
    docker compose --env-file {{docker_env}} -f {{docker_four_node_cluster}} down

demo-cordial-four-node-cluster-down-legacy: demo-cordial-env
    docker-compose --env-file {{docker_env}} -f {{docker_four_node_cluster}} down

demo-cordial-four-node-cluster-reset: demo-cordial-env
    docker compose --env-file {{docker_env}} -f {{docker_four_node_cluster}} down -v

demo-cordial-four-node-cluster-reset-legacy: demo-cordial-env
    docker-compose --env-file {{docker_env}} -f {{docker_four_node_cluster}} down -v

demo-cordial-down: demo-cordial-env
    docker compose --env-file {{docker_env}} -f {{docker_standalone}} down -v
    docker compose --env-file {{docker_env}} -f {{docker_prebuilt_standalone}} down -v
    docker compose --env-file {{docker_env}} -f {{docker_conformance}} down -v
    docker compose --env-file {{docker_env}} -f {{docker_four_node_cluster}} down

demo-cordial-local-clean:
    rm -rf {{demo_data}}

demo-cordial-local-node:
    ../f1r3node-rust/target/release/node run -s --host 127.0.0.1 --api-host 127.0.0.1 --network-id cordial-demo --data-dir {{demo_data}} --bonds-file docker/genesis/cordial-bonds.txt --wallets-file docker/genesis/cordial-wallets.txt --validator-private-key 0101010101010101010101010101010101010101010101010101010101010101 --allow-private-addresses --no-upnp --required-signatures 0 --native-token-name F1R3CAP --native-token-symbol F1R3 --native-token-decimals 8

# Run the ordered-output HTTP server against the local demo node (see
# docs/cordial-miners/integration/19-ordered-output-http-server.md).
demo-cordial-ordered-output-server:
    cargo run --bin ordered_output_server -- --grpc-url http://127.0.0.1:40401 --addr 127.0.0.1:7080 --bonds-file docker/genesis/cordial-bonds.txt

demo-cordial-ordered-output-status:
    curl -s http://127.0.0.1:7080/ordered-output/status | jq .
    @printf '%s\n' "--- latest ---"
    curl -s http://127.0.0.1:7080/ordered-output/latest | jq '{anchor_hash: .anchor.content_hash, len: (.blocks|length), wavelength, bond_count, total_mirrored_blocks}'

# Small Criterion suite with provenance and archived reports.
bench:
    python3 scripts/benchmark.py

bench-smoke:
    python3 scripts/benchmark.py --smoke

bench-large:
    python3 scripts/benchmark.py --large

bench-rspace:
    python3 scripts/benchmark.py --rspace --package cordial-f1r3node-adapter --bench execution

bench-harness-tests:
    python3 -m unittest discover -s scripts/tests -p 'test_multi_node_load.py'
