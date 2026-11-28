#!/usr/bin/env bash
# One-click acceptance run for Alchemy.
#   ./run_tests.sh            all tests (playable test needs an X11/XWayland display)
#   ./run_tests.sh --no-window  skip the windowed test_playable
set -u
cd "$(dirname "$0")"
GREEN=$'\e[32m'; RED=$'\e[31m'; DIM=$'\e[2m'; OFF=$'\e[0m'
status=0
echo "== build (release) =="
cargo build --release --bins || exit 1

echo; echo "== unit tests (SIMD kernel == scalar kernel) =="
cargo test --release --lib -- --test-threads=1 || status=1

echo; echo "== acceptance: test_perf / test_determinism / test_reactions / test_dungeon =="
# one test at a time so timings are not disturbed by other tests
if cargo test --release --test acceptance -- --test-threads=1 --nocapture 2>&1 | tee target/acceptance.log | grep -E '^(test |test_|running|test result)'; then :; fi
grep -q 'test result: ok' target/acceptance.log || status=1

echo; echo "== test_playable (window, bot drives WASD + mouse for 10 s, needs > 55 fps) =="
if [[ "${1:-}" == "--no-window" ]]; then
  echo "${DIM}skipped (--no-window)${OFF}"
elif [[ -z "${DISPLAY:-}" ]]; then
  echo "${RED}no DISPLAY - cannot open a window; run on a desktop or use xvfb-run ./run_tests.sh${OFF}"; status=1
else
  out=$(./target/release/alchemy --autotest 10) || status=1
  echo "$out"
  live=$(echo "$out" | sed -n 's/.*final_hash=\([0-9a-f]*\).*/\1/p')
  echo; echo "== replay of the windowed session (headless re-simulation must give the same hash) =="
  rep=$(./target/release/alchemy --verify-replay replays/last.alr)
  echo "$rep"
  if [[ -n "$live" && "$rep" == *"hash=$live"* ]]; then echo "${GREEN}replay hash matches live session ($live)${OFF}"; else echo "${RED}replay hash mismatch${OFF}"; status=1; fi
fi

echo
if [[ $status -eq 0 ]]; then echo "${GREEN}ALL ACCEPTANCE TESTS PASSED${OFF}"; else echo "${RED}SOME TESTS FAILED${OFF}"; fi
exit $status
