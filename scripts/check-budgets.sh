#!/usr/bin/env bash
# Checks sqlview against its budgets. See docs/design/architecture.md for what
# each budget means. Exits non-zero if any budget is over.
#
#   scripts/check-budgets.sh            # 20 startup runs
#   RUNS=40 scripts/check-budgets.sh    # more runs for a steadier median

set -euo pipefail
cd "$(dirname "$0")/.."

RUNS="${RUNS:-20}"
STARTUP_BUDGET_MS=20      # over the empty AppKit window
SIZE_BUDGET_MB=50
IDLE_MEMORY_BUDGET_MB=60  # provisional, measured on the welcome screen
IDLE_CPU_BUDGET_SECONDS=0.05  # CPU time used over 10 idle seconds
LARGE_RESULT_BUDGET_MB=96  # memory growth for 1M rows x 5 columns
KEYSTROKE_BUDGET_MS=5      # a completion keystroke on a 2,400-line script, well inside a frame
CONNECT_BUDGET_MS=30       # connection ready -> tables on screen
DEV_POSTGRES_URL="postgres://sqlview:sqlview@localhost:54329/shop?sslmode=disable"

APP=target/dist/sqlview.app
BINARY="$APP/Contents/MacOS/sqlview"
FLOOR_APP=target/startup-floor.app
FLOOR="$FLOOR_APP/Contents/MacOS/startup-floor"
failures=0

# Every launch starts from an empty store of its own: never your saved tabs,
# and never tabs an earlier measurement left behind.
STORES="$(mktemp -d)"
trap 'rm -rf "$STORES"' EXIT
fresh_store() { mktemp -d "$STORES/run.XXXXXX"; }
# A store as a user leaves it: one tab, with some SQL, on the benchmark database.
restoring_store() {
    local store
    store=$(fresh_store)
    mkdir -p "$store/tabs"
    printf 'SELECT * FROM orders WHERE status = %s;\n' "'paid'" >"$store/tabs/1.sql"
    printf '{"tabs":[{"id":1,"untitled":1,"connection":{"kind":"sqlite","path":"%s"},"cursor":0}],"active":0}' \
        "$PWD/target/bench/bench.db" >"$store/tabs/manifest.json"
    echo "$store"
}

report() { # name, measured, budget, unit, passed
    local verdict="ok"
    if [[ "$5" != "1" ]]; then verdict="OVER"; failures=$((failures + 1)); fi
    printf "%-24s %10s %-4s budget %6s %-4s %s\n" "$1" "$2" "$4" "$3" "$4" "$verdict"
}

# Whether $1 is a number no greater than $2. Anything that isn't a number
# (a measurement that failed) is over, never within.
is_within() {
    [[ "$1" =~ ^-?[0-9]+(\.[0-9]+)?$ ]] || return 1
    awk -v value="$1" -v limit="$2" 'BEGIN { exit !(value <= limit) }'
}

# Stops the script if a measurement didn't come back as a number: a launch
# that never drew a frame must not count as a fast one.
must_be_number() { # what, value
    [[ "$2" =~ ^-?[0-9]+(\.[0-9]+)?$ ]] || { echo "No measurement for $1 (got '$2')." >&2; exit 1; }
}

# Median and 10th/90th percentiles of the numbers on stdin. An even count's
# median is the mean of its two middle values.
stats() {
    sort -n | awk '{ v[NR] = $1 } END {
        middle = (NR % 2) ? v[(NR + 1) / 2] : (v[NR / 2] + v[NR / 2 + 1]) / 2
        low = v[int(NR * 0.1) + 1]; high = v[NR - int(NR * 0.1)]
        printf "%.1f %.1f %.1f\n", middle, low, high
    }'
}

echo "Building…"
cargo xtask bundle >/dev/null
[[ -f target/bench/bench.db ]] || cargo xtask bench-db >/dev/null
cargo build --quiet --release -p sqlview --example result_memory --example keystroke_latency
# The floor runs from an app bundle too, because macOS does extra launch work
# for bundled apps (about 30 ms on our test machine).
mkdir -p "$FLOOR_APP/Contents/MacOS"
swiftc -O scripts/startup-floor.swift -o "$FLOOR"
cat >"$FLOOR_APP/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key>
    <string>dev.sqlview.startup-floor</string>
    <key>CFBundleExecutable</key>
    <string>startup-floor</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>NSHighResolutionCapable</key>
    <true/>
</dict>
</plist>
PLIST

# Startup: one warm-up run each fills the caches, then rounds as below.
echo "Measuring startup ($RUNS runs each)…"
SQLVIEW_HOME="$(fresh_store)" SQLVIEW_TRACE=startup "$BINARY" 2>/dev/null || true
"$FLOOR" >/dev/null
app_times=()
restoring_times=()
floor_times=()
# Each round launches all three back to back, in an order that alternates,
# and the budget is judged on the difference within each round: whatever
# else the machine was doing then slows both alike and cancels out.
app_over=()
restoring_over=()
measure_app() { SQLVIEW_HOME="$(fresh_store)" SQLVIEW_TRACE=startup "$BINARY" 2>&1 | awk '/first frame/ { print $2 }'; }
measure_restoring() { SQLVIEW_HOME="$(restoring_store)" SQLVIEW_TRACE=startup "$BINARY" 2>&1 | awk '/first frame/ { print $2 }'; }
for round in $(seq "$RUNS"); do
    if (( round % 2 )); then
        floor=$("$FLOOR"); app=$(measure_app); restoring=$(measure_restoring)
    else
        restoring=$(measure_restoring); app=$(measure_app); floor=$("$FLOOR")
    fi
    must_be_number "round $round, sqlview" "$app"
    must_be_number "round $round, restoring a tab" "$restoring"
    must_be_number "round $round, the empty window" "$floor"
    app_times+=("$app")
    restoring_times+=("$restoring")
    floor_times+=("$floor")
    app_over+=("$(awk -v a="$app" -v f="$floor" 'BEGIN { print a - f }')")
    restoring_over+=("$(awk -v a="$restoring" -v f="$floor" 'BEGIN { print a - f }')")
done
read -r app_median app_p10 app_p90 <<<"$(printf '%s\n' "${app_times[@]}" | stats)"
read -r restoring_median restoring_p10 restoring_p90 <<<"$(printf '%s\n' "${restoring_times[@]}" | stats)"
read -r floor_median floor_p10 floor_p90 <<<"$(printf '%s\n' "${floor_times[@]}" | stats)"
read -r startup_over_floor over_p10 over_p90 <<<"$(printf '%s\n' "${app_over[@]}" | stats)"
read -r restoring_over_floor restoring_over_p10 restoring_over_p90 <<<"$(printf '%s\n' "${restoring_over[@]}" | stats)"

echo
echo "sqlview first frame:     median $app_median ms (p10 $app_p10, p90 $app_p90)"
echo "  restoring a tab:        median $restoring_median ms (p10 $restoring_p10, p90 $restoring_p90)"
echo "empty AppKit window:     median $floor_median ms (p10 $floor_p10, p90 $floor_p90)"
echo "over the window, per round: median $startup_over_floor ms (p10 $over_p10, p90 $over_p90)"
echo "  restoring a tab:            median $restoring_over_floor ms (p10 $restoring_over_p10, p90 $restoring_over_p90)"
echo

is_within "$startup_over_floor" "$STARTUP_BUDGET_MS" && ok=1 || ok=0
report "startup over floor" "$startup_over_floor" "$STARTUP_BUDGET_MS" ms "$ok"
is_within "$restoring_over_floor" "$STARTUP_BUDGET_MS" && ok=1 || ok=0
report "  restoring a tab" "$restoring_over_floor" "$STARTUP_BUDGET_MS" ms "$ok"

size_mb=$(du -sk "$APP" | awk '{ printf "%.1f", $1 / 1024 }')
is_within "$size_mb" "$SIZE_BUDGET_MB" && ok=1 || ok=0
report "app size" "$size_mb" "$SIZE_BUDGET_MB" MB "$ok"

# Idle: open the welcome screen, let it settle, then read memory and watch
# CPU time for ten seconds. Three launches, the median of each: a single one
# swings with whatever else the machine is doing.
pid=""
trap 'kill "$pid" 2>/dev/null || true; rm -rf "$STORES"' EXIT
cpu_seconds() { ps -o time= -p "$pid" | awk -F'[:.]' '{ printf "%.2f", $1 * 60 + $2 + $3 / 100 }'; }
median_of() { sort -n | awk '{ values[NR] = $1 } END { print values[int((NR + 1) / 2)] }'; }
memories=()
cpus=()
for _ in 1 2 3; do
    SQLVIEW_HOME="$(fresh_store)" "$BINARY" &
    pid=$!
    disown "$pid"
    sleep 3
    memories+=("$(footprint -p "$pid" | awk '/phys_footprint:/ { print $2; exit }')")
    cpu_before=$(cpu_seconds)
    sleep 10
    cpu_after=$(cpu_seconds)
    kill "$pid"
    cpus+=("$(awk -v a="$cpu_after" -v b="$cpu_before" 'BEGIN { printf "%.2f", a - b }')")
done
memory_mb=$(printf '%s\n' "${memories[@]}" | median_of)
idle_cpu=$(printf '%s\n' "${cpus[@]}" | median_of)

is_within "$memory_mb" "$IDLE_MEMORY_BUDGET_MB" && ok=1 || ok=0
report "idle memory" "$memory_mb" "$IDLE_MEMORY_BUDGET_MB" MB "$ok"
is_within "$idle_cpu" "$IDLE_CPU_BUDGET_SECONDS" && ok=1 || ok=0
report "idle CPU (10 s)" "$idle_cpu" "$IDLE_CPU_BUDGET_SECONDS" s "$ok"

# Connection ready -> usable: median of 10 runs for SQLite, and for the dev
# Postgres when it's running. The app connects once its window has settled.
connect_median() {
    for _ in $(seq 10); do
        SQLVIEW_HOME="$(fresh_store)" SQLVIEW_TRACE=connect "$BINARY" "$1" 2>&1 | awk '/usable/ { print $2 }'
    done | stats | awk '{ print $1 }'
}
sqlite_connect_ms=$(connect_median target/bench/bench.db)
is_within "$sqlite_connect_ms" "$CONNECT_BUDGET_MS" && ok=1 || ok=0
report "SQLite ready -> usable" "$sqlite_connect_ms" "$CONNECT_BUDGET_MS" ms "$ok"
if nc -z localhost 54329 2>/dev/null; then
    postgres_connect_ms=$(connect_median "$DEV_POSTGRES_URL")
    is_within "$postgres_connect_ms" "$CONNECT_BUDGET_MS" && ok=1 || ok=0
    report "Postgres ready -> usable" "$postgres_connect_ms" "$CONNECT_BUDGET_MS" ms "$ok"
else
    echo "Postgres ready -> usable: skipped (start it with docker compose -f dev/compose.yaml up -d)"
fi

# A large result: every row of 1M orders, loaded the way the app loads them.
large_result_mb=$(target/release/examples/result_memory target/bench/bench.db | awk '/footprint growth/ { print $3 }')
is_within "$large_result_mb" "$LARGE_RESULT_BUDGET_MB" && ok=1 || ok=0
report "1M-row result memory" "$large_result_mb" "$LARGE_RESULT_BUDGET_MB" MB "$ok"

# A completion keystroke, end to end: the slowest spot's median, in ms.
keystroke_ms=$(target/release/examples/keystroke_latency | awk '{
    for (i = 1; i < NF; i++) if ($i == "median") {
        value = $(i + 1); milliseconds = value ~ /ms$/
        sub(/[^0-9.]+$/, "", value)
        if (!milliseconds) value /= 1000
        if (value > worst) worst = value
    }
} END { printf "%.2f", worst }')
is_within "$keystroke_ms" "$KEYSTROKE_BUDGET_MS" && ok=1 || ok=0
report "completion keystroke" "$keystroke_ms" "$KEYSTROKE_BUDGET_MS" ms "$ok"

exit "$failures"
