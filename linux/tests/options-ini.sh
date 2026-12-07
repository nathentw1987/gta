#!/usr/bin/env bash
# Tests larp_options_ini (linux/common.sh), the reader run.sh takes the
# frame-rate cap and the stream budget from options.ini with, and
# larp_has_stream_budget, the guard that keeps run.sh from passing the budget a
# second time when the caller named one. Also checks what run.sh prints while
# it assembles the command line. Needs no title, no real Proton and no network.
#
#   ./linux/tests/options-ini.sh
#
# No `set -e`: a failed assertion must not stop the ones after it.
set -uo pipefail

TESTS_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
COMMON_SH="$TESTS_DIR/../common.sh"

WORK="$(cd "$(mktemp -d)" && pwd -P)"
trap 'rm -rf "$WORK"' EXIT

# shellcheck source=/dev/null
source "$COMMON_SH"

FAILED=0

fail() {
  printf 'FAIL: %s\n' "$1" >&2
  FAILED=1
}

assert_eq() {
  local what="$1" expected="$2" actual="$3"
  if [[ "$expected" == "$actual" ]]; then
    printf 'ok: %s\n' "$what"
  else
    fail "$what"
    printf '  expected: %s\n  actual:   %s\n' "$expected" "$actual" >&2
  fi
}

# The package's own options.ini, as the launchers ship it.
cat > "$WORK/options.ini" <<'EOF'
; What series-x.cmd and series-s.cmd start the game with: read at each launch.

; Frames a second the game aims for: 30, 40, 60.
frame_rate = 60

; The game's budget for streamed textures and geometry in MB.
stream_budget = 2500
EOF

assert_eq "frame_rate with spaces around =" "60" "$(larp_options_ini "$WORK" frame_rate)"
assert_eq "stream_budget with spaces around =" "2500" "$(larp_options_ini "$WORK" stream_budget)"

# A key the file does not name, and a file that is not there: nothing.
assert_eq "a key that is not there" "" "$(larp_options_ini "$WORK" card_budget)"
assert_eq "no options.ini at all" "" "$(larp_options_ini "$WORK/not-there" frame_rate)"

# A value with a comment after it, and a key that only starts with another's
# name, are the file's business, not the value's.
cat > "$WORK/options.ini" <<'EOF'
frame_rate = 30 ; the menu's 30, not 60
stream_budget_extra = 1
stream_budget = default
EOF
assert_eq "a comment after the value" "30" "$(larp_options_ini "$WORK" frame_rate)"
assert_eq "a longer key is not this one" "default" "$(larp_options_ini "$WORK" stream_budget)"

# An options.ini copied from a Windows install keeps its CRLF line ends.
printf 'frame_rate = 40\r\nstream_budget = 2000\r\n' > "$WORK/options.ini"
assert_eq "CRLF: frame_rate" "40" "$(larp_options_ini "$WORK" frame_rate)"
assert_eq "CRLF: stream_budget" "2000" "$(larp_options_ini "$WORK" stream_budget)"

# The last line without a newline is still read.
printf 'frame_rate = 60\nstream_budget = 2048' > "$WORK/options.ini"
assert_eq "last line without a newline" "2048" "$(larp_options_ini "$WORK" stream_budget)"

# A budget the caller passed themselves wins over options.ini's, and Clap takes
# the flag in both forms, so both have to be recognised: passed twice, clap
# rejects the whole command line.
assert_eq "the separate form counts" "0" "$(larp_has_stream_budget --stream-budget 1800; printf '%s' "$?")"
assert_eq "the equals form counts" "0" "$(larp_has_stream_budget --stream-budget=1800; printf '%s' "$?")"
assert_eq "a budget passed after other arguments counts" "0" \
  "$(larp_has_stream_budget run Z:\\game.exe --execute --card-budget 4000 --stream-budget=1800; printf '%s' "$?")"
assert_eq "no budget passed" "1" "$(larp_has_stream_budget run Z:\\game.exe --execute --card-budget 4000; printf '%s' "$?")"
assert_eq "a flag that only starts with the name" "1" "$(larp_has_stream_budget --stream-budgetx 1800; printf '%s' "$?")"
assert_eq "no arguments at all" "1" "$(larp_has_stream_budget; printf '%s' "$?")"

# The command line run.sh builds goes into the batch file it hands Proton, not
# to the terminal. A leftover debug dump of it would print on every launch, so
# the launcher's own output is checked here rather than only the helpers: a
# throwaway package (a fake larp.exe, a fake Proton directory) is enough,
# because --print-env stops before anything is launched.
PKG="$WORK/package"
mkdir -p "$PKG/linux" "$PKG/bin" "$PKG/proton"
cp "$TESTS_DIR/../run.sh" "$PKG/linux/run.sh"
cp "$COMMON_SH" "$PKG/linux/common.sh"
touch "$PKG/bin/larp.exe" "$PKG/proton/proton" "$PKG/game.exe"

# LARP_PRELOAD_THREADS is set because --print-env prints it unconditionally and
# `set -u` in run.sh would otherwise trip over it until PR #2245 binds it.
rc=0
out="$(
  cd "$PKG" || exit 1
  LARP_LINUX_CONFIG=/dev/null \
  LARP_LINUX_DATA="$WORK/data" LARP_LINUX_CACHE="$WORK/cache" \
  WINEPREFIX="$WORK/pfx" PROTONPATH="$PKG/proton" \
  LARP_GAME_EXE="$PKG/game.exe" LARP_PRELOAD_THREADS=1 \
  bash linux/run.sh --print-env -- --console series-s 2>&1
)" || rc=$?
assert_eq "--print-env on a throwaway package" "0" "$rc"
assert_eq "the launcher prints no argument dump" "0" "$(printf '%s\n' "$out" | grep -c 'ARGS:')"

# The assembly at run.sh:302-310 is what actually reaches larp.exe, so it is
# tested on the argv itself rather than on the helpers: a stub `umu-run` reads
# the batch file the launcher writes and replays its larp.exe line against a
# fake larp.exe that records what it was given. No Proton, no title, no network.
STUBS="$PKG/stubs"
mkdir -p "$STUBS"
cat > "$STUBS/larp.exe" <<'EOF'
#!/usr/bin/env bash
printf '%s\n' "$@" > "$LARP_ARGV_FILE"
EOF
cat > "$STUBS/umu-run" <<'EOF'
#!/usr/bin/env bash
# The launcher calls: umu-run cmd /c Z:\...\larp-launch.XXXXXX.cmd
# Replays the batch's larp.exe line so the argv can be recorded on the host.
[[ "${1:-}" == "cmd" ]] && shift
[[ "${1:-}" == "/c" ]] && shift
batch="${1//\\//}"
batch="${batch#Z:}"
line="$(grep -m1 '^"' "$batch")"
line="${line%% > *}"        # drop the redirect to play.log
line="${line//\\//}"        # replay on the host, so wine paths become unix paths
line="${line//Z:/}"         # and have no drive letter left
eval "set -- $line"
shift                       # token 1 is larp.exe itself; the argv is what follows
"$STUBS/larp.exe" "$@"
EOF
chmod +x "$STUBS/larp.exe" "$STUBS/umu-run"

printf 'frame_rate = 60\nstream_budget = 2500\n' > "$PKG/options.ini"

# The argv the launcher passed, one token per line, the game path left out
# because it is the throwaway package's own path. run.sh reads options.ini from
# the package root, which is why options.ini is written there.
launch_argv() {
  # LARP_PRELOAD_THREADS is set for the same reason --print-env needs it.
  env PATH="$STUBS:$PATH" STUBS="$STUBS" PKG="$PKG" LARP_ARGV_FILE="$WORK/argv.txt" \
    LARP_LINUX_CONFIG="$PKG/linux.env" LARP_LINUX_DATA="$WORK/data" \
    LARP_LINUX_CACHE="$WORK/cache" WINEPREFIX="$WORK/pfx" PROTONPATH="$PKG/proton" \
    LARP_GAME_EXE="$PKG/game.exe" LARP_PRELOAD_THREADS=1 \
    bash -c 'cd "$PKG" && bash linux/run.sh --no-tail "$PKG/game.exe" -- "$@"' _ "$@" \
    > "$WORK/launch.out" 2>&1
  sed -E 's|^.*/game\.exe$|<game>|' "$WORK/argv.txt"
}
# options.ini alone: the budget reaches the title once, right after --execute.
assert_eq "argv: options.ini's budget" \
  "run
<game>
--execute
--stream-budget
2500
--console
series-s" \
  "$(launch_argv --console series-s)"

# A budget the caller passed in the separate form wins, and the launcher's own
# is not added, so clap is never handed the flag twice.
assert_eq "argv: caller's separate form" \
  "run
<game>
--execute
--console
series-s
--stream-budget
1800" \
  "$(launch_argv --console series-s --stream-budget 1800)"

# The equals form is the same flag to clap, so it steps aside too.
assert_eq "argv: caller's equals form" \
  "run
<game>
--execute
--console
series-s
--stream-budget=1800" \
  "$(launch_argv --console series-s --stream-budget=1800)"

# A caller who only names a card budget still gets options.ini's stream budget.
assert_eq "argv: caller's card budget, options.ini budget still applied" \
  "run
<game>
--execute
--stream-budget
2500
--console
series-s
--card-budget
4000" \
  "$(launch_argv --console series-s --card-budget 4000)"

# Never twice, whichever form the caller used.
budget_count="$(launch_argv --console series-s --stream-budget=1800 | grep -c -- '--stream-budget')"
assert_eq "argv: the budget is passed exactly once" "1" "$budget_count"

if [[ "$FAILED" -eq 0 ]]; then
  printf 'All options.ini tests passed.\n'
fi
exit "$FAILED"
