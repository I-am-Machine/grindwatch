#!/bin/bash
# The test part of tools/release-local.ps1 on the VM: build every test program, run them all at
# once against the fixtures and data.grf, then report results, duration, peak RAM and disk use.
set -u
. /root/.cargo/env
cd /root/grindwatch
export CARGO_TARGET_DIR=/root/target-tests
export GRINDWATCH_FIXTURES=/root/grindwatch-data/fixtures
export GRINDWATCH_REQUIRE_FIXTURES=1
export GRINDWATCH_HOME=/root/grindwatch-testhome
export GRINDWATCH_GRF=/root/data.grf
rm -rf "$GRINDWATCH_HOME" /root/tests-out /root/tests-summary.txt /root/tests-mem.txt
mkdir -p "$GRINDWATCH_HOME" /root/tests-out
echo "BUILD-START $(date +%T)"
/usr/bin/time -v cargo --config "profile.dev.opt-level=1" --config "profile.dev.package.'*'.opt-level=2" test --locked --no-run > /root/tests-build.log 2>&1
st=$?
echo "BUILD-ENDE $(date +%T) EXIT $st"
if [ "$st" -ne 0 ]; then
  grep -n -E '^error' /root/tests-build.log | head -20
  echo "TESTS-ENDE $(date +%T) (nicht gestartet, Build rot)"
  exit 1
fi
grep -E '^\s*Executable' /root/tests-build.log
if [ "$(stat -c %s /root/data.grf 2>/dev/null || echo 0)" -lt 3584413154 ]; then
  echo "GRF-FEHLT $(date +%T)"
  echo "TESTS-ENDE $(date +%T) (nicht gestartet, data.grf unvollständig)"
  exit 1
fi
echo "TESTS-START $(date +%T)"
( while sleep 5; do free -m | awk '/Mem:/{print $3}'; done > /root/tests-mem.txt ) &
mem_pid=$!
pids=()
for exe in $(grep -oE '\(/root/target-tests/[^)]+\)' /root/tests-build.log | tr -d '()' | sort -u); do
  name=$(basename "$exe")
  ( timeout 900 "$exe" > "/root/tests-out/$name.txt" 2>&1; echo "EXIT $? $name" >> /root/tests-summary.txt ) &
  pids+=($!)
done
wait "${pids[@]}"
kill "$mem_pid" 2>/dev/null
echo "TESTS-ENDE $(date +%T)"
echo "RAM-MAX-MB $(sort -n /root/tests-mem.txt | tail -1) (belegt, vor dem Start: $(head -1 /root/tests-mem.txt))"
cat /root/tests-summary.txt
grep -h '^test result' /root/tests-out/*.txt
grep -h -E '^test .* FAILED$' /root/tests-out/*.txt | sort -u | head -60
df -h / | tail -1
du -sh /root/target-tests /root/grindwatch/target 2>/dev/null
