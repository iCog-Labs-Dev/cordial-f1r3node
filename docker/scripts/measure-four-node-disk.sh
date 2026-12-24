#!/bin/sh
set -eu

usage() {
  echo "Usage: $0 [seconds=60] [report-dir=/tmp/cordial-cluster-disk-TIMESTAMP] <por-data-root>" >&2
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

measure_tree() {
  path="$1"
  output="$2"
  if ! du -s -B1 -x "$path" >"$tmp_dir/du.out"; then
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
  if ! awk 'NR == 1 {print $1; exit}' /proc/uptime >"$tmp_dir/$label.monotonic"; then
    echo "ERROR: cannot read monotonic clock from /proc/uptime" >&2
    exit 1
  fi
  monotonic="$(cat "$tmp_dir/$label.monotonic")"
  case "$monotonic" in ''|*[!0-9.]*) echo "ERROR: invalid $label monotonic time" >&2; exit 1 ;; esac
  printf '%s\n' "$timestamp" >"$report_dir/$label-at-utc.txt"
  printf '%s\n' "$epoch" >"$report_dir/$label-epoch.txt"
  printf '%s\n' "$monotonic" >"$report_dir/$label-monotonic-seconds.txt"
}

snapshot() {
  phase="$1"
  table="$report_dir/$phase.tsv"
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

    if ! docker inspect --size --format '{{.SizeRw}}' "$node" >"$tmp_dir/layer-bytes"; then
      echo "ERROR: cannot inspect writable layer for $node" >&2
      exit 1
    fi
    layer_bytes="$(cat "$tmp_dir/layer-bytes")"
    case "$layer_bytes" in ''|*[!0-9]*) echo "ERROR: invalid writable-layer size for $node" >&2; exit 1 ;; esac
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
    measure_tree "$por_dir" "$tmp_dir/observer-por-bytes" || exit 1
    por_bytes="$(cat "$tmp_dir/observer-por-bytes")"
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
    printf '%s\t%s\t%s\n' "$observer" "$por_bytes" "$runner_bytes" >>"$observer_table"
  done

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

  if ! df -B1 --output=avail "$docker_root" >"$tmp_dir/df.out"; then
    echo "ERROR: cannot measure free space on Docker filesystem $docker_root" >&2
    exit 1
  fi
  if ! awk 'NR == 2 {print $1} END {if (NR < 2) exit 1}' "$tmp_dir/df.out" >"$report_dir/$phase.free-bytes"; then
    echo "ERROR: invalid free-space result for Docker filesystem $docker_root" >&2
    exit 1
  fi
  if ! docker system df -v >"$report_dir/$phase.docker-system-df.txt"; then
    echo "ERROR: cannot read Docker image and cache usage" >&2
    exit 1
  fi
}

echo "Sampling cluster disk usage now and after ${interval}s"
record_time start
snapshot before
if ! sleep "$interval"; then
  echo "ERROR: sampling interval sleep failed" >&2
  exit 1
fi
snapshot after
record_time end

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
printf 'Elapsed: %s seconds (started %s, ended %s)\n' \
  "$elapsed_seconds" "$(cat "$report_dir/start-at-utc.txt")" "$(cat "$report_dir/end-at-utc.txt")"

printf '\n%-22s %14s %14s %14s\n' 'Node' 'Log delta' 'Volume delta' 'Layer delta'
awk -F '\t' '
  FNR == 1 {next}
  FILENAME == ARGV[1] {logs[$1] = $2; volumes[$1] = $3; layers[$1] = $4; next}
  {printf "%-22s %+14d %+14d %+14d\n", $1, $2 - logs[$1], $3 - volumes[$1], $4 - layers[$1]}
' "$report_dir/before.tsv" "$report_dir/after.tsv"

printf '\n%-22s %14s %14s\n' 'Observer' 'PoR data delta' 'Runner log delta'
awk -F '\t' '
  FNR == 1 {next}
  FILENAME == ARGV[1] {por[$1] = $2; logs[$1] = $3; next}
  {printf "%-22s %+14d %+14d\n", $1, $2 - por[$1], $3 - logs[$1]}
' "$report_dir/before.observers.tsv" "$report_dir/after.observers.tsv"

awk 'NR == 1 {before = $1} NR == 2 {printf "Host free-space delta: %+d bytes\n", $1 - before}' \
  "$report_dir/before.free-bytes" "$report_dir/after.free-bytes"
if [ -n "$por_data_root" ]; then
  before_exchange="$(cat "$report_dir/before.rating-exchange-bytes")"
  after_exchange="$(cat "$report_dir/after.rating-exchange-bytes")"
  case "$before_exchange:$after_exchange" in
    *unavailable*) echo "Shared rating-exchange: unavailable (not present in both snapshots)" ;;
    *) printf 'Shared rating-exchange delta: %+d bytes\n' "$((after_exchange - before_exchange))" ;;
  esac
fi
echo "Full snapshots and Docker image/cache totals: $report_dir"
