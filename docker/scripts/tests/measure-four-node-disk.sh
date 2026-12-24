#!/bin/sh
set -eu

repo_root="$(CDPATH= cd -- "$(dirname -- "$0")/../../.." && pwd)"
tmp_dir="$(mktemp -d)"
trap 'rm -rf "$tmp_dir"' EXIT
mkdir -p "$tmp_dir/mock" "$tmp_dir/por/rating-exchange" "$tmp_dir/por/evidence" "$tmp_dir/volumes"
printf 'evidence fixture must not be attributed to an observer\n' >"$tmp_dir/por/evidence/large-evidence.json"

nodes="cordial-boot cordial.validator1 cordial.validator2 cordial.validator3 cordial.validator4"
for node in $nodes; do
  printf 'x' >"$tmp_dir/$node.log"
  mkdir "$tmp_dir/volumes/$node"
done
printf 'rotated' >"$tmp_dir/cordial-boot.log.1"
observers="cordial-validator-1 cordial-validator-2 cordial-validator-3 cordial-validator-4"
for observer in $observers; do
  mkdir -p "$tmp_dir/por/$observer/por"
  printf 'x' >"$tmp_dir/por/$observer/runner.log"
done

cat >"$tmp_dir/mock/docker" <<'MOCK_DOCKER'
#!/bin/sh
set -eu
phase=before
if [ -f "$MOCK_ROOT/after" ]; then phase=after; fi
case "$1" in
  info) [ "${MOCK_FAIL:-}" != info ] || exit 41; printf '%s\n' "$MOCK_ROOT" ;;
  inspect)
    for argument do node="$argument"; done
    if [ "${2:-}" = --size ]; then
      [ "${MOCK_FAIL:-}" != layer ] || exit 43
      if [ "$phase" = before ]; then echo 10; else echo 15; fi
    elif [ "${3:-}" = '{{.State.Running}}' ]; then
      [ "${MOCK_FAIL:-}" != inspect ] || exit 42
      echo true
    elif [ "${3:-}" = '{{.LogPath}}' ]; then
      [ "${MOCK_FAIL:-}" != inspect ] || exit 42
      printf '%s/%s.log\n' "$MOCK_ROOT" "$node"
    elif [ "${3:-}" = '{{range .Mounts}}{{if eq .Destination "/var/lib/rnode"}}{{.Type}} {{.Name}}{{end}}{{end}}' ]; then
      [ "${MOCK_FAIL:-}" != inspect ] || exit 42
      [ "${MOCK_FAIL:-}" != mount-inspect ] || exit 44
      [ "${MOCK_FAIL:-}" != unnamed ] || { echo "volume generated-$node"; exit 0; }
      case "$node" in
        cordial-boot) volume_name=cordial-real-boot-data ;;
        cordial.validator1) volume_name=cordial-real-validator-1-data ;;
        cordial.validator2) volume_name=cordial-real-validator-2-data ;;
        cordial.validator3) volume_name=cordial-real-validator-3-data ;;
        cordial.validator4) volume_name=cordial-real-validator-4-data ;;
      esac
      printf 'volume %s\n' "$volume_name"
    else exit 1
    fi
    ;;
  volume)
    [ "${MOCK_FAIL:-}" != volume-inspect ] || exit 45
    [ "${MOCK_FAIL:-}" != missing-mountpoint ] || { echo "$MOCK_ROOT/absent"; exit 0; }
    for argument do volume_name="$argument"; done
    case "$volume_name" in
      cordial-real-boot-data) directory=cordial-boot ;;
      cordial-real-validator-1-data) directory=cordial.validator1 ;;
      cordial-real-validator-2-data) directory=cordial.validator2 ;;
      cordial-real-validator-3-data) directory=cordial.validator3 ;;
      cordial-real-validator-4-data) directory=cordial.validator4 ;;
      *) directory=absent ;;
    esac
    printf '%s/volumes/%s\n' "$MOCK_ROOT" "$directory"
    ;;
  system) [ "${MOCK_FAIL:-}" != system-df ] || exit 46; echo 'mock Docker space report' ;;
  *) exit 1 ;;
esac
MOCK_DOCKER

cat >"$tmp_dir/mock/df" <<'MOCK_DF'
#!/bin/sh
[ "${MOCK_FAIL:-}" != df ] || exit 51
echo Avail
if [ -f "$MOCK_ROOT/after" ]; then echo 900; else echo 1000; fi
MOCK_DF

cat >"$tmp_dir/mock/du" <<'MOCK_DU'
#!/bin/sh
[ "${MOCK_FAIL:-}" != du ] && [ "${MOCK_FAIL:-}" != permission ] || exit 52
[ "${MOCK_PERMISSION_CHECK:-}" = 1 ] || printf '%s\n' "$4" >>"$MOCK_ROOT/du-paths"
case "$4" in
  */rating-exchange) if [ -f "$MOCK_ROOT/after" ]; then echo '25 0'; else echo '20 0'; fi ;;
  */por) if [ -f "$MOCK_ROOT/after" ]; then echo '17 0'; else echo '10 0'; fi ;;
  *) if [ -f "$MOCK_ROOT/after" ]; then echo '120 0'; else echo '100 0'; fi ;;
esac
MOCK_DU

cat >"$tmp_dir/mock/find" <<'MOCK_FIND'
#!/bin/sh
[ "${MOCK_FAIL:-}" != find ] || exit 53
directory="$1"
pattern=""
while [ "$#" -gt 0 ]; do
  if [ "$1" = -name ]; then pattern="$2"; shift 2; else shift; fi
done
for file in "$directory"/$pattern; do [ -f "$file" ] && /usr/bin/wc -c <"$file"; done
MOCK_FIND

cat >"$tmp_dir/mock/sleep" <<'MOCK_SLEEP'
#!/bin/sh
set -eu
if [ "${MOCK_PERMISSION_CHECK:-}" != 1 ]; then
  for file in "$MOCK_ROOT"/*.log; do printf 'abc' >>"$file"; done
  for file in "$MOCK_ROOT"/por/cordial-validator-*/runner.log; do printf 'abc' >>"$file"; done
  touch "$MOCK_ROOT/after"
fi
MOCK_SLEEP

cat >"$tmp_dir/mock/date" <<'MOCK_DATE'
#!/bin/sh
set -eu
count=0
if [ "${MOCK_PERMISSION_CHECK:-}" != 1 ]; then
  if [ -f "$MOCK_ROOT/date-count" ]; then count="$(cat "$MOCK_ROOT/date-count")"; fi
  count=$((count + 1))
  printf '%s\n' "$count" >"$MOCK_ROOT/date-count"
fi
echo '2026-12-24T10:00:00Z 1000'
MOCK_DATE

cat >"$tmp_dir/mock/awk" <<'MOCK_AWK'
#!/bin/sh
last=""
for argument do last="$argument"; done
if [ "$last" = /proc/uptime ]; then
  count=0
  if [ "${MOCK_PERMISSION_CHECK:-}" = 1 ]; then
    echo 100.25
  else
    if [ -f "$MOCK_ROOT/uptime-count" ]; then count="$(cat "$MOCK_ROOT/uptime-count")"; fi
    count=$((count + 1))
    printf '%s\n' "$count" >"$MOCK_ROOT/uptime-count"
    if [ "$count" -eq 1 ]; then echo 100.00; else echo 100.25; fi
  fi
else
  exec /usr/bin/awk "$@"
fi
MOCK_AWK

cat >"$tmp_dir/mock/wc" <<'MOCK_WC'
#!/bin/sh
[ "${MOCK_FAIL:-}" != runner-log ] || exit 55
exec /usr/bin/wc "$@"
MOCK_WC

chmod +x "$tmp_dir/mock/"*

run_sampler() {
  MOCK_ROOT="$tmp_dir" MOCK_FAIL="${MOCK_FAIL:-}" PATH="$tmp_dir/mock:$PATH" \
    sh "$repo_root/docker/scripts/measure-four-node-disk.sh" 0 "$tmp_dir/report" "$tmp_dir/por" \
    >"$tmp_dir/result" 2>"$tmp_dir/error" || { cat "$tmp_dir/error" >&2; return 1; }
}

permission_runner="current-user"
permission_runner_available=true
permission_report="$tmp_dir/permission-report"
permission_result="$tmp_dir/permission-result"
permission_error="$tmp_dir/permission-error"
if [ "$(id -u)" -eq 0 ]; then
  if command -v runuser >/dev/null 2>&1 && \
    runuser -u nobody -- sh -c '[ -x "$1" ] && [ -r "$2" ]' sh \
      "$repo_root" "$repo_root/docker/scripts/measure-four-node-disk.sh"; then
    permission_runner="nobody"
  else
    permission_runner_available=false
  fi
fi

run_permission_sampler() {
  if [ "$permission_runner" = nobody ]; then
    runuser -u nobody -- /usr/bin/env MOCK_ROOT="$tmp_dir" MOCK_FAIL= MOCK_PERMISSION_CHECK=1 PATH="$tmp_dir/mock:$PATH" \
      sh "$repo_root/docker/scripts/measure-four-node-disk.sh" 0 "$permission_report" "$tmp_dir/por" \
      >"$permission_result" 2>"$permission_error" || return 1
  else
    MOCK_ROOT="$tmp_dir" MOCK_FAIL= MOCK_PERMISSION_CHECK=1 PATH="$tmp_dir/mock:$PATH" \
      sh "$repo_root/docker/scripts/measure-four-node-disk.sh" 0 "$permission_report" "$tmp_dir/por" \
      >"$permission_result" 2>"$permission_error" || return 1
  fi
}

run_sampler
awk -F '\t' 'NR == 2 && $2 != 11 {exit 1} NR > 2 && ($2 != 4 || $3 != 120 || $4 != 15) {exit 1} END {if (NR != 6) exit 1}' \
  "$tmp_dir/report/after.tsv"
awk -F '\t' 'NR == 1 {next} $2 != 10 || $3 != 1 {exit 1} END {if (NR != 5) exit 1}' \
  "$tmp_dir/report/before.observers.tsv"
awk -F '\t' 'NR == 1 {if ($1 != "observer" || $2 != "por_data_bytes" || $3 != "runner_log_bytes") exit 1} NR > 1 && ($2 != 17 || $3 != 4) {exit 1} END {if (NR != 5) exit 1}' \
  "$tmp_dir/report/after.observers.tsv"
grep -q '^20$' "$tmp_dir/report/before.rating-exchange-bytes"
grep -q '^25$' "$tmp_dir/report/after.rating-exchange-bytes"
grep -q '^1000$' "$tmp_dir/report/start-epoch.txt"
grep -q '^1000$' "$tmp_dir/report/end-epoch.txt"
grep -q '^0.25$' "$tmp_dir/report/elapsed-seconds.txt"
grep -q 'Elapsed: 0.25 seconds (started 2026-12-24T10:00:00Z, ended 2026-12-24T10:00:00Z)' "$tmp_dir/result"
awk '$1 == "cordial-validator-1" && $2 == "+7" && $3 == "+3" {found = 1} END {if (!found) exit 1}' "$tmp_dir/result"
grep -q 'Shared rating-exchange delta: +5 bytes' "$tmp_dir/result"
if grep -F "$tmp_dir/por/evidence" "$tmp_dir/du-paths"; then
  echo 'FAIL: root-level evidence was measured as observer data' >&2; exit 1
fi
grep -q 'Host free-space delta: -100 bytes' "$tmp_dir/result"
grep -q 'Full snapshots and Docker image/cache totals:' "$tmp_dir/result"
echo 'PASS: five nodes and four independent observers report separate storage categories, including rotated logs and shared exchange.'
echo 'PASS: observer and exchange growth plus actual UTC elapsed time are recorded.'

if sh "$repo_root/docker/scripts/measure-four-node-disk.sh" 0 "$tmp_dir/missing-report" >"$tmp_dir/result" 2>"$tmp_dir/error"; then
  echo 'FAIL: missing observer root was accepted' >&2; exit 1
else status=$?; [ "$status" -eq 2 ] || { echo "FAIL: missing observer root returned $status" >&2; exit 1; }
fi
echo 'PASS: missing third argument returns status 2.'

if sh "$repo_root/docker/scripts/measure-four-node-disk.sh" invalid "$tmp_dir/report" "$tmp_dir/por" >/dev/null 2>&1; then
  echo 'FAIL: invalid duration was accepted' >&2; exit 1
else status=$?; [ "$status" -eq 2 ] || exit 1; fi
echo 'PASS: invalid duration returns status 2.'

for failure in info inspect mount-inspect volume-inspect layer unnamed missing-mountpoint du permission runner-log df system-df find; do
  if MOCK_FAIL="$failure" run_sampler; then
    echo "FAIL: injected $failure failure was accepted" >&2; exit 1
  fi
  [ -s "$tmp_dir/error" ] || { echo "FAIL: $failure failure had no error" >&2; exit 1; }
done
echo 'PASS: Docker inspection, volume identification, filesystem, and find failures are reported.'

if [ "$permission_runner_available" = true ]; then
  mkdir "$permission_report"
  : >"$permission_result"
  : >"$permission_error"
  chmod 777 "$tmp_dir" "$permission_report" "$permission_result" "$permission_error"

  chmod 000 "$tmp_dir/por/cordial-validator-4/por"
  if run_permission_sampler; then
    chmod 700 "$tmp_dir/por/cordial-validator-4/por"
    echo 'FAIL: unreadable observer data directory was accepted' >&2; exit 1
  fi
  grep -q 'missing or unreadable PoR data directory for cordial-validator-4' "$permission_error"
  chmod 700 "$tmp_dir/por/cordial-validator-4/por"
  echo "PASS: unreadable observer data directory rejected under $permission_runner identity."

  chmod 000 "$tmp_dir/por/cordial-validator-3/runner.log"
  if run_permission_sampler; then
    chmod 600 "$tmp_dir/por/cordial-validator-3/runner.log"
    echo 'FAIL: unreadable observer runner log was accepted' >&2; exit 1
  fi
  grep -q 'missing or unreadable runner log for cordial-validator-3' "$permission_error"
  chmod 600 "$tmp_dir/por/cordial-validator-3/runner.log"
  echo "PASS: unreadable observer runner log rejected under $permission_runner identity."

  chmod 000 "$tmp_dir/por/rating-exchange"
  if run_permission_sampler; then
    chmod 700 "$tmp_dir/por/rating-exchange"
    echo 'FAIL: unreadable shared rating exchange was accepted' >&2; exit 1
  fi
  grep -q 'shared rating-exchange directory is unreadable' "$permission_error"
  chmod 700 "$tmp_dir/por/rating-exchange"
  echo "PASS: unreadable shared rating exchange rejected under $permission_runner identity."
else
  echo 'SKIP: unreadable observer por/, runner.log, and rating-exchange permission tests (no usable unprivileged runner as root).'
fi

mv "$tmp_dir/por/cordial-validator-4/por" "$tmp_dir/por/cordial-validator-4/por.moved"
if MOCK_ROOT="$tmp_dir" MOCK_FAIL= PATH="$tmp_dir/mock:$PATH" \
  sh "$repo_root/docker/scripts/measure-four-node-disk.sh" 0 "$tmp_dir/report" "$tmp_dir/por" \
  >/dev/null 2>"$tmp_dir/error"; then
  echo 'FAIL: missing observer data directory was accepted' >&2; exit 1
fi
grep -q 'missing or unreadable PoR data directory for cordial-validator-4' "$tmp_dir/error"
echo 'PASS: missing observer data directory is an error, not a zero measurement.'
mv "$tmp_dir/por/cordial-validator-4/por.moved" "$tmp_dir/por/cordial-validator-4/por"

mv "$tmp_dir/por/cordial-validator-3/runner.log" "$tmp_dir/por/cordial-validator-3/runner.log.moved"
if MOCK_ROOT="$tmp_dir" MOCK_FAIL= PATH="$tmp_dir/mock:$PATH" \
  sh "$repo_root/docker/scripts/measure-four-node-disk.sh" 0 "$tmp_dir/report" "$tmp_dir/por" \
  >/dev/null 2>"$tmp_dir/error"; then
  echo 'FAIL: missing observer runner log was accepted' >&2; exit 1
fi
grep -q 'missing or unreadable runner log for cordial-validator-3' "$tmp_dir/error"
echo 'PASS: missing observer runner log is an error, not a zero measurement.'
mv "$tmp_dir/por/cordial-validator-3/runner.log.moved" "$tmp_dir/por/cordial-validator-3/runner.log"

rmdir "$tmp_dir/por/rating-exchange"
run_sampler
grep -q '^unavailable$' "$tmp_dir/report/before.rating-exchange-bytes"
grep -q '^unavailable$' "$tmp_dir/report/after.rating-exchange-bytes"
grep -q 'Shared rating-exchange: unavailable (not present in both snapshots)' "$tmp_dir/result"
if grep -q 'Shared rating-exchange delta:' "$tmp_dir/result"; then
  echo 'FAIL: absent shared exchange produced a growth delta' >&2; exit 1
fi
echo 'PASS: absent shared rating exchange is unavailable and has no growth delta.'

if MOCK_ROOT="$tmp_dir" MOCK_FAIL= PATH="$tmp_dir/mock:$PATH" \
  sh "$repo_root/docker/scripts/measure-four-node-disk.sh" 0 "$tmp_dir/report" "$tmp_dir/absent" \
  >/dev/null 2>"$tmp_dir/error"; then
  echo 'FAIL: missing observer data root was accepted' >&2; exit 1
fi
echo 'PASS: missing observer root path fails without writing a zero measurement.'
