#!/usr/bin/env bash
# Tests larp_load_launch_ini (linux/common.sh), the reader run.sh takes the
# LARP_* switches from launch.ini with. Needs no title, no Proton and no
# network.
#
#   ./linux/tests/launch-ini.sh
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

# The value larp_load_launch_ini leaves in $key for the given files, with the
# caller's own value for that key out of the way so the file is what is read.
value_of() {
  local key="$1"
  shift
  (
    unset "$key"
    larp_load_launch_ini "$@" 2>/dev/null
    if [[ -n "${!key+x}" ]]; then
      printf '%s' "${!key}"
    else
      printf '<unset>'
    fi
  )
}

# The package's own launch.ini, as the launchers ship it: every switch is
# commented out, and the ones a user turns on keep the spacing and comments
# around them.
cat > "$WORK/launch.ini" <<'EOF'
; Linux launch settings for larp: read by linux/run.sh at each launch.

; The cheapest large win on a card short of GPU time.
; LARP_UPSCALER_SCALE = performance

; Streamed textures one or two levels coarser than the title asks for.
LARP_TEXTURE_DETAIL = 1 level down

; A switch that has a comment after it.
LARP_FRAME_RATE = 40 ; the menu's 40, not 60

; A switch that is on, and one left empty on purpose.
LARP_NO_TEARING = 1
LARP_DISPLAY_MODE =
EOF

assert_eq "a commented-out switch stays unset" "<unset>" \
  "$(value_of LARP_UPSCALER_SCALE "$WORK/launch.ini")"
assert_eq "spaces around the =" "1 level down" \
  "$(value_of LARP_TEXTURE_DETAIL "$WORK/launch.ini")"
assert_eq "a comment after the value" "40" \
  "$(value_of LARP_FRAME_RATE "$WORK/launch.ini")"
assert_eq "a switch that is on" "1" \
  "$(value_of LARP_NO_TEARING "$WORK/launch.ini")"
assert_eq "a switch left empty is empty, not unset" "" \
  "$(value_of LARP_DISPLAY_MODE "$WORK/launch.ini")"

# The last line without a newline is still read.
printf 'LARP_GUARD_HOT = 40' > "$WORK/last.ini"
assert_eq "last line without a newline" "40" \
  "$(value_of LARP_GUARD_HOT "$WORK/last.ini")"

# A file copied from a Windows install keeps its CRLF line ends.
printf 'LARP_FRAME_RATE = 60\r\nLARP_TEXTURE_DETAIL = 2 levels down\r\n' > "$WORK/crlf.ini"
assert_eq "CRLF: first key" "60" \
  "$(value_of LARP_FRAME_RATE "$WORK/crlf.ini")"
assert_eq "CRLF: second key" "2 levels down" \
  "$(value_of LARP_TEXTURE_DETAIL "$WORK/crlf.ini")"

# A key named twice in one file: the later line wins, as in the other ini
# files here.
printf 'LARP_UPSCALER = dlss\nLARP_UPSCALER = fsr\n' > "$WORK/twice.ini"
assert_eq "a key named twice: the last wins" "fsr" \
  "$(value_of LARP_UPSCALER "$WORK/twice.ini")"

# The files are read in the order given: the user's copy wins over the
# package's.
printf 'LARP_UPSCALER = fsr\n' > "$WORK/user.ini"
printf 'LARP_UPSCALER = dlss\n' > "$WORK/package.ini"
assert_eq "the earlier file wins" "fsr" \
  "$(value_of LARP_UPSCALER "$WORK/user.ini" "$WORK/package.ini")"

# A value from the environment (or linux.env) wins over the file, even when
# the file names it.
assert_eq "the environment wins over the file" "dlss" \
  "$(
    LARP_UPSCALER=dlss
    export LARP_UPSCALER
    larp_load_launch_ini "$WORK/package.ini" 2>/dev/null
    printf '%s' "$LARP_UPSCALER"
  )"

# A file that is not there is not an error.
assert_eq "a missing file is skipped" "<unset>" \
  "$(value_of LARP_UPSCALER "$WORK/not-there.ini")"

# A key that is not a LARP_* switch, and a line without an `=`, are named in a
# warning and skipped rather than exported.
cat > "$WORK/typo.ini" <<'EOF'
frame_rate = 60
LARP_FRAME_RATE 60
LARP_TEXTURE_DETAIL = 1 level down
EOF
warnings="$(larp_load_launch_ini "$WORK/typo.ini" 2>&1 >/dev/null)"
assert_eq "a non-LARP key is skipped" "<unset>" \
  "$(value_of frame_rate "$WORK/typo.ini")"
assert_eq "the good line after a typo is still read" "1 level down" \
  "$(value_of LARP_TEXTURE_DETAIL "$WORK/typo.ini")"
case "$warnings" in
  *'is not a LARP_* switch'*) printf 'ok: a non-LARP key warns\n' ;;
  *) fail "a non-LARP key warns"; printf '  stderr: %s\n' "$warnings" >&2 ;;
esac
case "$warnings" in
  *'expected `key = value`'*) printf 'ok: a line without = warns\n' ;;
  *) fail "a line without = warns"; printf '  stderr: %s\n' "$warnings" >&2 ;;
esac

# A key that is a LARP_* switch but not one launch.ini sets -- a loader or path
# variable -- is refused: it says what larp opens rather than how it behaves, so
# it belongs in linux.env, the file a user writes themselves.
cat > "$WORK/loader.ini" <<'EOF'
LARP_SDL_PATH = /tmp/not-yours
LARP_DLSS_PATH = /tmp/not-yours
LARP_GAME_EXE = /tmp/not-yours.exe
LARP_TEXTURE_DETAIL = 1 level down
EOF
warnings="$(larp_load_launch_ini "$WORK/loader.ini" 2>&1 >/dev/null)"
assert_eq "a library path is not set from launch.ini" "<unset>" \
  "$(value_of LARP_SDL_PATH "$WORK/loader.ini")"
assert_eq "the DLSS model folder is not set from launch.ini" "<unset>" \
  "$(value_of LARP_DLSS_PATH "$WORK/loader.ini")"
assert_eq "the game path is not set from launch.ini" "<unset>" \
  "$(value_of LARP_GAME_EXE "$WORK/loader.ini")"
assert_eq "a switch after a refused key is still read" "1 level down" \
  "$(value_of LARP_TEXTURE_DETAIL "$WORK/loader.ini")"
case "$warnings" in
  *'not a switch launch.ini sets'*'linux.env'*) printf 'ok: a path variable warns and names linux.env\n' ;;
  *) fail "a path variable warns and names linux.env"; printf '  stderr: %s\n' "$warnings" >&2 ;;
esac

# The allowlist in common.sh and the shipped launch.ini must name the same
# switches, so a switch explained in the file is never silently refused.
file_keys="$(grep -oE '^;? ?LARP_[A-Z0-9_]+ *= *[^;]*$' "$TESTS_DIR/../launch.ini" \
  | sed -E 's/^;? ?//; s/ *=.*$//' | sort -u)"
allow_keys="$(printf '%s\n' "${LARP_LAUNCH_INI_KEYS[@]}" | sort -u)"
assert_eq "launch.ini names exactly the switches the allowlist sets" "$allow_keys" "$file_keys"

# The package's launch.ini must stay a file of commented-out defaults: an
# untouched copy changes nothing.
package_ini="$TESTS_DIR/../launch.ini"
if [[ -f "$package_ini" ]]; then
  assert_eq "the shipped launch.ini sets nothing by itself" "<unset>" \
    "$(value_of LARP_TEXTURE_DETAIL "$package_ini")"
else
  fail "the shipped linux/launch.ini is there"
fi

# --print-env is how a user checks what launch.ini loaded, so it has to show
# every allowlisted switch: the ones a file set with their value, the ones
# nothing set marked as `(unset)`, and none of them twice. A throwaway package
# is enough here, because --print-env exits before anything is launched.
PKG="$WORK/package"
mkdir -p "$PKG/linux" "$PKG/bin" "$PKG/proton"
cp "$TESTS_DIR/../run.sh" "$PKG/linux/run.sh"
cp "$COMMON_SH" "$PKG/linux/common.sh"
cp "$TESTS_DIR/../launch.ini" "$PKG/linux/launch.ini"
touch "$PKG/bin/larp.exe" "$PKG/proton/proton" "$PKG/game.exe"
: > "$PKG/linux.env"
printf 'LARP_HDR = 1\nLARP_D3D12_DRED = 1\nLARP_TEXTURE_DETAIL = low\n' > "$PKG/launch.ini"

# run.sh --print-env on the throwaway package, with the caller's own tuning file
# out of the way. LARP_PRELOAD_THREADS is set because run.sh prints it
# unconditionally and `set -u` trips over it until PR #2245 binds it.
print_env() {
  (
    cd "$PKG" || exit 1
    LARP_LINUX_CONFIG="$PKG/linux.env" \
    LARP_LINUX_DATA="$WORK/data" LARP_LINUX_CACHE="$WORK/cache" \
    WINEPREFIX="$WORK/pfx" PROTONPATH="$PKG/proton" \
    LARP_GAME_EXE="$PKG/game.exe" LARP_PRELOAD_THREADS=1 \
    "$@" bash linux/run.sh --print-env 2>&1
  )
}

# The value --print-env reports for a switch.
printed_value() {
  printf '%s\n' "$2" | sed -n "s/^$1:[[:space:]]*\(.*\)$/\1/p"
}

rc=0
out="$(print_env)" || rc=$?
assert_eq "--print-env on a throwaway package" "0" "$rc"

missing=""
twice=""
for key in "${LARP_LAUNCH_INI_KEYS[@]}"; do
  n="$(printf '%s\n' "$out" | grep -c "^$key:")"
  if [[ "$n" -eq 0 ]]; then
    missing+="$key "
  elif [[ "$n" -gt 1 ]]; then
    twice+="$key "
  fi
done
assert_eq "every allowlisted switch is printed" "" "$missing"
assert_eq "no switch is printed twice" "" "$twice"

assert_eq "a switch launch.ini set shows its value" "1" "$(printed_value LARP_HDR "$out")"
assert_eq "a switch the file set shows, not the default" "low" "$(printed_value LARP_TEXTURE_DETAIL "$out")"
assert_eq "a switch nothing set is marked" "(unset)" "$(printed_value LARP_UMA "$out")"

# A switch deliberately set to the empty string is not the same as an unset one,
# so it must not print as `(unset)`.
empty_out="$(print_env LARP_UMA=)"
assert_eq "an empty switch stays empty, not marked" "" "$(printed_value LARP_UMA "$empty_out")"

if [[ "$FAILED" -eq 0 ]]; then
  printf 'All launch.ini tests passed.\n'
fi
exit "$FAILED"
