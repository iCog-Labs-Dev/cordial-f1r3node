#!/bin/sh
set -eu

repo_root="$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)"

usage() {
  echo "Usage: $0 <seconds> <report-dir> <por-data-root>" >&2
}

if [ "$#" -gt 3 ] || [ "$#" -lt 3 ]; then
  usage
  exit 2
fi
interval="${1:-60}"
case "$interval" in
  ''|*[!0-9]*) usage; exit 2 ;;
esac
report_dir="${2:-/tmp/cordial-cluster-disk-$(date -u +%Y%m%dT%H%M%SZ)}"
por_data_root="$3"
# Each validator stores its own blocks before announcing them, so together they
# hold every block that was created, including ones the boot node never received.
node_urls="${CORDIAL_NODE_URLS:-http://127.0.0.1:51403 http://127.0.0.1:52403 http://127.0.0.1:53403 http://127.0.0.1:54403}"
if [ ! -d "$por_data_root" ] || [ ! -r "$por_data_root" ] || [ ! -x "$por_data_root" ]; then
  echo "ERROR: PoR data root is missing or cannot be read: $por_data_root" >&2
  exit 1
fi
if ! mkdir -p "$report_dir"; then
  echo "ERROR: cannot create report directory: $report_dir" >&2
  exit 1
fi
tmp_dir="$report_dir/.measure-tmp"
if ! mkdir -p "$tmp_dir"; then
  echo "ERROR: cannot create temporary report directory: $tmp_dir" >&2
  exit 1
fi

nodes="cordial-boot cordial.validator1 cordial.validator2 cordial.validator3 cordial.validator4"
observers="cordial-validator-1 cordial-validator-2 cordial-validator-3 cordial-validator-4"
if ! docker info --format '{{.DockerRootDir}}' >"$tmp_dir/docker-root"; then
  echo "ERROR: cannot inspect Docker root directory" >&2
  exit 1
fi
docker_root="$(cat "$tmp_dir/docker-root")"
if [ -z "$docker_root" ]; then
  echo "ERROR: Docker returned an empty root directory" >&2
  exit 1
fi

# Extra arguments after the output file are passed to du.
measure_tree() {
  path="$1"
  output="$2"
  shift 2
  if ! du -s -B1 -x "$@" "$path" >"$tmp_dir/du.out"; then
    echo "ERROR: cannot measure filesystem usage at $path" >&2
    return 1
  fi
  bytes="$(awk 'NR == 1 {print $1} END {if (NR != 1) exit 1}' "$tmp_dir/du.out")" || {
    echo "ERROR: invalid filesystem usage result for $path" >&2
    return 1
  }
  case "$bytes" in ''|*[!0-9]*) echo "ERROR: invalid filesystem usage result for $path" >&2; return 1 ;; esac
  printf '%s\n' "$bytes" >"$output"
}

# Read the monotonic clock once for both run timestamps and per-item samples.
read_monotonic_time() {
  clock_context="$1"
  if ! monotonic="$(awk 'NR == 1 {print $1; exit}' /proc/uptime)"; then
    echo "ERROR: cannot read monotonic clock for $clock_context" >&2
    return 1
  fi
  case "$monotonic" in
    ''|*[!0-9.]*) echo "ERROR: invalid monotonic time for $clock_context" >&2; return 1 ;;
  esac
  printf '%s\n' "$monotonic"
}

# Record completed measurement times so item rates exclude other measurements.
mark_time() {
  mark="$(read_monotonic_time "$1 [$2]")" || exit 1
  printf '%s\t%s\t%s\n' "$1" "$2" "$mark" >>"$report_dir/$phase.times.tsv"
}

record_time() {
  label="$1"
  if ! date -u '+%Y-%m-%dT%H:%M:%SZ %s' >"$tmp_dir/$label.clock"; then
    echo "ERROR: cannot read UTC $label clock value" >&2
    exit 1
  fi
  timestamp=""
  epoch=""
  read -r timestamp epoch <"$tmp_dir/$label.clock" || true
  case "$timestamp" in ????-??-??T??:??:??Z) ;; *) echo "ERROR: invalid UTC $label timestamp" >&2; exit 1 ;; esac
  case "$epoch" in ''|*[!0-9]*) echo "ERROR: invalid $label epoch time" >&2; exit 1 ;; esac
  monotonic="$(read_monotonic_time "$label")" || exit 1
  printf '%s\n' "$timestamp" >"$report_dir/$label-at-utc.txt"
  printf '%s\n' "$epoch" >"$report_dir/$label-epoch.txt"
  printf '%s\n' "$monotonic" >"$report_dir/$label-monotonic-seconds.txt"
}

# Match the millisecond timestamps in the validators' block headers.
mark_status_epoch() {
  if ! date -u '+%s%3N' >"$report_dir/$phase.status-epoch-ms.txt"; then
    echo "ERROR: cannot record the $phase shadow status time" >&2
    exit 1
  fi
}

snapshot() {
  phase="$1"
  table="$report_dir/$phase.tsv"
  printf 'category\tidentity\tmonotonic_seconds\n' >"$report_dir/$phase.times.tsv"
  printf 'node\tlog_bytes\tvolume_bytes\tlayer_bytes\n' >"$table"
  for node in $nodes; do
    case "$node" in
      cordial-boot) expected_volume="cordial-real-boot-data" ;;
      cordial.validator1) expected_volume="cordial-real-validator-1-data" ;;
      cordial.validator2) expected_volume="cordial-real-validator-2-data" ;;
      cordial.validator3) expected_volume="cordial-real-validator-3-data" ;;
      cordial.validator4) expected_volume="cordial-real-validator-4-data" ;;
    esac
    if ! docker inspect --format '{{.State.Running}}' "$node" >"$tmp_dir/running"; then
      echo "ERROR: cannot inspect running state for $node" >&2
      exit 1
    fi
    running="$(cat "$tmp_dir/running")"
    if [ "$running" != "true" ]; then
      echo "ERROR: $node is not running; start the four-node cluster first" >&2
      exit 1
    fi
    if ! docker inspect --format '{{.LogPath}}' "$node" >"$tmp_dir/log-path"; then
      echo "ERROR: cannot inspect Docker log path for $node" >&2
      exit 1
    fi
    log_path="$(cat "$tmp_dir/log-path")"
    if [ -z "$log_path" ] || ! [ -r "$log_path" ]; then
      echo "ERROR: cannot read Docker log for $node; run this sampler with sudo" >&2
      exit 1
    fi
    # Include rotated json-file logs, not just the active log returned by inspect.
    if ! find "$(dirname "$log_path")" -maxdepth 1 -type f \
      -name "$(basename "$log_path")*" -printf '%s\n' >"$tmp_dir/log-sizes"; then
      echo "ERROR: cannot measure Docker logs for $node" >&2
      exit 1
    fi
    if ! awk '{total += $1} END {print total}' "$tmp_dir/log-sizes" >"$tmp_dir/log-bytes"; then
      echo "ERROR: cannot total Docker logs for $node" >&2
      exit 1
    fi
    log_bytes="$(cat "$tmp_dir/log-bytes")"
    case "$log_bytes" in ''|*[!0-9]*) echo "ERROR: invalid Docker log size for $node" >&2; exit 1 ;; esac
    mark_time docker_container_logs_including_rotated "$node"

    if ! docker inspect --format '{{range .Mounts}}{{if eq .Destination "/var/lib/rnode"}}{{.Type}} {{.Name}}{{end}}{{end}}' "$node" >"$tmp_dir/mount"; then
      echo "ERROR: cannot inspect /var/lib/rnode mount for $node" >&2
      exit 1
    fi
    mount_type=""
    volume_name=""
    read -r mount_type volume_name <"$tmp_dir/mount" || true
    case "$volume_name" in
      "$expected_volume"|*"_$expected_volume") volume_matches=true ;;
      *) volume_matches=false ;;
    esac
    if [ "$mount_type" != "volume" ] || [ "$volume_matches" != true ]; then
      echo "ERROR: /var/lib/rnode for $node is not its expected named Docker volume ($expected_volume)" >&2
      exit 1
    fi
    if ! docker volume inspect --format '{{.Mountpoint}}' "$volume_name" >"$tmp_dir/mountpoint"; then
      echo "ERROR: cannot inspect named volume $volume_name for $node" >&2
      exit 1
    fi
    mountpoint="$(cat "$tmp_dir/mountpoint")"
    if [ -z "$mountpoint" ] || [ ! -d "$mountpoint" ] || [ ! -r "$mountpoint" ] || [ ! -x "$mountpoint" ]; then
      echo "ERROR: named volume $volume_name for $node has no readable mountpoint" >&2
      exit 1
    fi
    measure_tree "$mountpoint" "$tmp_dir/volume-bytes" || exit 1
    volume_bytes="$(cat "$tmp_dir/volume-bytes")"
    mark_time named_node_volume "$node"

    if ! docker inspect --size --format '{{.SizeRw}}' "$node" >"$tmp_dir/layer-bytes"; then
      echo "ERROR: cannot inspect writable layer for $node" >&2
      exit 1
    fi
    layer_bytes="$(cat "$tmp_dir/layer-bytes")"
    case "$layer_bytes" in ''|*[!0-9]*) echo "ERROR: invalid writable-layer size for $node" >&2; exit 1 ;; esac
    mark_time container_writable_layer "$node"
    printf '%s\t%s\t%s\t%s\n' "$node" "$log_bytes" "$volume_bytes" "$layer_bytes" >>"$table"
  done
  observer_table="$report_dir/$phase.observers.tsv"
  printf 'observer\tpor_data_bytes\trunner_log_bytes\n' >"$observer_table"
  for observer in $observers; do
    observer_dir="$por_data_root/$observer"
    por_dir="$observer_dir/por"
    runner_log="$observer_dir/runner.log"
    if [ ! -d "$por_dir" ] || [ ! -r "$por_dir" ] || [ ! -x "$por_dir" ]; then
      echo "ERROR: missing or unreadable PoR data directory for $observer: $por_dir" >&2
      exit 1
    fi
    # Exclude only shadow.rs's atomic-replacement temporary file.
    measure_tree "$por_dir" "$tmp_dir/observer-por-bytes" \
      --exclude='shadow-status.json.tmp' || exit 1
    por_bytes="$(cat "$tmp_dir/observer-por-bytes")"
    mark_time observer_por_directory "$observer"
    if [ ! -f "$runner_log" ] || [ ! -r "$runner_log" ]; then
      echo "ERROR: missing or unreadable runner log for $observer: $runner_log" >&2
      exit 1
    fi
    if ! wc -c <"$runner_log" >"$tmp_dir/runner-log-bytes"; then
      echo "ERROR: cannot measure runner log for $observer" >&2
      exit 1
    fi
    runner_bytes="$(cat "$tmp_dir/runner-log-bytes")"
    case "$runner_bytes" in ''|*[!0-9]*) echo "ERROR: invalid runner log size for $observer" >&2; exit 1 ;; esac
    mark_time observer_runner_log "$observer"
    printf '%s\t%s\t%s\n' "$observer" "$por_bytes" "$runner_bytes" >>"$observer_table"
    status_file="$por_dir/shadow-status.json"
    if [ ! -f "$status_file" ] || [ ! -r "$status_file" ]; then
      echo "ERROR: missing or unreadable shadow status for $observer: $status_file" >&2
      exit 1
    fi
    # The window opens just before the first "before" copy.
    if [ "$phase" = before ] && [ "$observer" = cordial-validator-1 ]; then
      mark_status_epoch
    fi
    if ! cp "$status_file" "$report_dir/$phase.$observer.shadow-status.json"; then
      echo "ERROR: cannot snapshot shadow status for $observer" >&2
      exit 1
    fi
  done
  # It closes just after the last "after" copy.
  if [ "$phase" = after ]; then
    mark_status_epoch
  fi

  rating_exchange_dir="$por_data_root/rating-exchange"
  if [ -d "$rating_exchange_dir" ]; then
    if [ ! -r "$rating_exchange_dir" ] || [ ! -x "$rating_exchange_dir" ]; then
      echo "ERROR: shared rating-exchange directory is unreadable: $rating_exchange_dir" >&2
      exit 1
    fi
    measure_tree "$rating_exchange_dir" "$report_dir/$phase.rating-exchange-bytes" || exit 1
  else
    printf 'unavailable\n' >"$report_dir/$phase.rating-exchange-bytes"
  fi
  mark_time rating_exchange_directory rating-exchange

  if ! df -B1 --output=avail "$docker_root" >"$tmp_dir/df.out"; then
    echo "ERROR: cannot measure free space on Docker filesystem $docker_root" >&2
    exit 1
  fi
  if ! awk 'NR == 2 {print $1} END {if (NR < 2) exit 1}' "$tmp_dir/df.out" >"$report_dir/$phase.free-bytes"; then
    echo "ERROR: invalid free-space result for Docker filesystem $docker_root" >&2
    exit 1
  fi
  mark_time docker_filesystem_available_space docker_root_filesystem
  if ! docker system df -v >"$report_dir/$phase.docker-system-df.txt"; then
    echo "ERROR: cannot read Docker image and cache usage" >&2
    exit 1
  fi
  if ! curl -fsS --max-time 30 --unix-socket /var/run/docker.sock \
    http://localhost/system/df >"$report_dir/$phase.docker-system-df-api.json" \
    2>"$report_dir/$phase.docker-system-df-api.error.txt"; then
    : >"$report_dir/$phase.docker-system-df-api.json"
  fi
  mark_time docker_image_storage "Docker image storage"
  mark_time docker_build_cache "Docker build cache"
}

echo "Sampling cluster disk usage now and after ${interval}s"
# Split the URL list into "$1", "$2", ... without expanding wildcards.
set -f
set -- $node_urls
set +f
if [ "$#" -eq 0 ]; then
  echo "ERROR: CORDIAL_NODE_URLS lists no node" >&2
  exit 2
fi
record_time start
# Capture every validator before the window opens. A lagging validator can
# produce a block below the other validators' starting heights.
printf '%s\n' "$@" >"$report_dir/before.node-urls.txt"
index=0
for node_url do
  index=$((index + 1))
  status_file="$report_dir/before.node-$index.status.json"
  if ! curl -sf --max-time 30 "${node_url%/}/api/status" >"$status_file"; then
    # Keep the disk measurements, but invalidate any partial status response.
    : >"$status_file"
  fi
done
snapshot before
if ! sleep "$interval"; then
  echo "ERROR: sampling interval sleep failed" >&2
  exit 1
fi
snapshot after
record_time end

finalized_count_available=true
if python3 "$repo_root/docker/scripts/count_four_observer_finalized_blocks.py" \
  "$report_dir" >"$tmp_dir/finalized-block-count.json" \
  2>"$tmp_dir/finalized-block-count.error"; then
  if ! mv "$tmp_dir/finalized-block-count.json" "$report_dir/finalized-block-count.json"; then
    echo "ERROR: cannot save finalized block count report" >&2
    exit 1
  fi
else
  finalized_count_available=false
  if [ -s "$tmp_dir/finalized-block-count.json" ] && \
    mv "$tmp_dir/finalized-block-count.json" "$report_dir/finalized-block-count.json"; then
    :
  else
    printf '{"newly_finalized_blocks_observed_by_all_four_observers":"unavailable","error":"counter failed; see finalized-block-count.error.txt"}\n' \
      >"$report_dir/finalized-block-count.json"
  fi
  if ! cp "$tmp_dir/finalized-block-count.error" "$report_dir/finalized-block-count.error.txt"; then
    printf '%s\n' 'Counter failed without captured error output.' \
      >"$report_dir/finalized-block-count.error.txt"
  fi
fi

produced_count_available=true
if ! python3 "$repo_root/docker/scripts/count_produced_blocks.py" "$report_dir" "$@" \
  >"$report_dir/produced-block-count.json" 2>"$report_dir/produced-block-count.error.txt"; then
  produced_count_available=false
  cat "$report_dir/produced-block-count.error.txt" >&2
fi

start_epoch="$(cat "$report_dir/start-epoch.txt")"
end_epoch="$(cat "$report_dir/end-epoch.txt")"
start_monotonic="$(cat "$report_dir/start-monotonic-seconds.txt")"
end_monotonic="$(cat "$report_dir/end-monotonic-seconds.txt")"
if ! elapsed_seconds="$(awk -v start="$start_monotonic" -v end="$end_monotonic" \
  'BEGIN {if (end < start) exit 1; printf "%.2f", end - start}')"; then
  echo "ERROR: monotonic clock moved backwards or could not calculate elapsed time" >&2
  exit 1
fi
printf '%s\n' "$elapsed_seconds" >"$report_dir/elapsed-seconds.txt"
if ! python3 "$repo_root/docker/scripts/build_four_node_disk_report.py" "$report_dir"; then
  echo "ERROR: cannot build structured disk growth report in $report_dir" >&2
  exit 1
fi
echo "Full snapshots and disk growth reports: $report_dir"
if [ "$finalized_count_available" != true ] || [ "$produced_count_available" != true ]; then
  exit 1
fi
