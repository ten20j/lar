#!/bin/sh
# Lar's Pi runner: starts `lar`, samples /proc, prints raw /proc text in delimited blocks.
# xtask (xtask/src/remote.rs) parses the blocks with the same functions as the local sampler.
#
# Usage (run from anywhere; the script works in its own directory, which holds ./lar and ./config):
#   sample.sh info                                   host description
#   sample.sh cleanup                                kill any leftover lar
#   sample.sh idle DURATION WARMUP INTERVAL          all three in whole seconds
#   sample.sh startup RUNS
#
# Output format: `@@@ BEGIN <name> [key=value ...]`, the raw text, then `@@@ END`.
# Timestamps (`t=`) are nanoseconds from `date +%s%N`, or from /proc/uptime when date has no %N.
# POSIX sh only. Linux only (needs /proc). Nothing is left running: see cleanup and the traps.

set -u

PID=""
READY_TIMEOUT=60   # seconds lar gets to print READY
TERM_TIMEOUT=10    # seconds lar gets to exit after SIGTERM

die() {
    echo "sample.sh: $*" >&2
    exit "${2:-2}"
}

usage() {
    die "usage: sample.sh info | cleanup | idle DURATION WARMUP INTERVAL | startup RUNS" 2
}

is_uint() {
    case $1 in
        '' | *[!0-9]*) return 1 ;;
    esac
    return 0
}

begin() {
    printf '@@@ BEGIN %s\n' "$*"
}

end() {
    printf '@@@ END\n'
}

now_ns() {
    t=$(date +%s%N 2>/dev/null)
    case $t in
        '' | *[!0-9]*)
            read -r up _ < /proc/uptime
            t="${up%.*}${up#*.}0000000"
            ;;
    esac
    printf '%s' "$t"
}

# Kills leftover `lar` processes that this harness started: the ones whose working directory
# is this bench directory. A Lar running for real on the same host is left alone.
kill_leftovers() {
    here=$(pwd -P)
    for comm in /proc/[0-9]*/comm; do
        [ -r "$comm" ] || continue
        read -r name < "$comm" || continue
        [ "$name" = lar ] || continue
        p=${comm#/proc/}
        p=${p%/comm}
        [ "$p" = "$$" ] && continue
        [ "$(readlink "/proc/$p/cwd" 2>/dev/null)" = "$here" ] || continue
        kill -KILL "$p" 2>/dev/null
    done
}

cleanup() {
    if [ -n "$PID" ]; then
        kill -KILL "$PID" 2>/dev/null
        PID=""
    fi
}

# EXIT covers normal and error exits; the signals cover a dropped ssh session (HUP, or PIPE when
# stdout is gone). The handler exits, which runs the EXIT trap too.
trap cleanup EXIT
trap 'cleanup; exit 1' HUP INT TERM PIPE

do_info() {
    begin model
    tr -d '\000' < /proc/device-tree/model 2>/dev/null
    echo
    end
    begin os-release
    cat /etc/os-release 2>/dev/null
    end
    begin uname
    echo "kernel=$(uname -r)"
    echo "arch=$(uname -m)"
    end
    begin meminfo
    grep '^MemTotal:' /proc/meminfo
    end
}

wait_ready() {
    waited=0
    while ! grep -q '^READY ' out.log 2>/dev/null; do
        if ! kill -0 "$PID" 2>/dev/null; then
            tail -n 20 err.log >&2
            die "lar exited before READY" 3
        fi
        if [ "$waited" -ge $((READY_TIMEOUT * 10)) ]; then
            tail -n 20 err.log >&2
            die "lar did not print READY within ${READY_TIMEOUT}s" 3
        fi
        sleep 0.1
        waited=$((waited + 1))
    done
    begin ready
    grep -m 1 '^READY ' out.log
    end
}

# Sends SIGTERM and reports when, and how, lar exited. A watchdog enforces the timeout; `wait`
# is needed to reap the child (a zombie still answers `kill -0`).
terminate() {
    ( sleep "$TERM_TIMEOUT"; kill -KILL "$PID" 2>/dev/null ) &
    watchdog=$!
    t0=$(now_ns)
    kill -TERM "$PID"
    wait "$PID"
    status=$?
    t1=$(now_ns)
    PID=""
    kill "$watchdog" 2>/dev/null
    begin "shutdown t0=$t0 t1=$t1 status=$status"
    end
}

do_idle() {
    [ $# -eq 3 ] || usage
    duration=$1
    warmup=$2
    interval=$3
    for v in "$duration" "$warmup" "$interval"; do
        is_uint "$v" || usage
    done
    [ "$interval" -ge 1 ] || die "INTERVAL must be at least 1 second"

    kill_leftovers
    chmod +x ./lar
    : > out.log
    ./lar serve --config ./config > out.log 2> err.log &
    PID=$!
    wait_ready

    begin clk_tck
    getconf CLK_TCK
    end

    sleep "$warmup"
    count=$((duration / interval + 1))
    i=0
    while [ "$i" -lt "$count" ]; do
        kill -0 "$PID" 2>/dev/null || die "lar exited during sampling" 3
        t=$(now_ns)
        for f in status smaps_rollup stat; do
            begin "$f t=$t"
            cat "/proc/$PID/$f" 2>/dev/null
            end
        done
        i=$((i + 1))
        if [ "$i" -lt "$count" ]; then
            sleep "$interval"
        fi
    done
    terminate
}

do_startup() {
    [ $# -eq 1 ] || usage
    runs=$1
    is_uint "$runs" || usage
    [ "$runs" -ge 1 ] || usage

    kill_leftovers
    chmod +x ./lar
    n=1
    while [ "$n" -le "$runs" ]; do
        t0=$(now_ns)
        ./lar serve --exit-when-ready --config ./config > out.log 2> err.log
        status=$?
        t1=$(now_ns)
        begin "run n=$n t0=$t0 t1=$t1 status=$status"
        cat out.log
        end
        n=$((n + 1))
    done
}

cd "$(dirname "$0")" || die "cannot enter the script's directory"
[ $# -ge 1 ] || usage
mode=$1
shift
case $mode in
    info) do_info ;;
    cleanup) kill_leftovers ;;
    idle) do_idle "$@" ;;
    startup) do_startup "$@" ;;
    *) usage ;;
esac
