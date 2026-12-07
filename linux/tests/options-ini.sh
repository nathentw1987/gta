#!/usr/bin/env bash
# Tests larp_options_ini (linux/common.sh), the reader run.sh takes the
# frame-rate cap and the stream budget from options.ini with, and
# larp_has_stream_budget, the guard that keeps run.sh from passing the budget a
# second time when the caller named one. Needs no title, no Proton and no
# network.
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

if [[ "$FAILED" -eq 0 ]]; then
  printf 'All options.ini tests passed.\n'
fi
exit "$FAILED"
