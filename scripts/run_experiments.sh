#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

JOBS="${JOBS:-5}"
SEEDS="${SEEDS:-1000000}"
SMALL=$((SEEDS / 10))
mkdir -p results

cargo build --release -p fcc-sim
sim=target/release/fcc-sim

echo "== 1. campaign inside the fault hypothesis =="
"$sim" campaign --n 3 --seeds "0..$SEEDS" --jobs "$JOBS" --json results/campaign_triplex.json | tee results/campaign_triplex.txt
"$sim" campaign --n 4 --seeds "0..$SEEDS" --jobs "$JOBS" --json results/campaign_quad.json | tee results/campaign_quad.txt

echo "== 2. Byzantine bound: 3 versus 4 replicas on the same seeds =="
"$sim" byzantine --seeds "0..$SMALL" --jobs "$JOBS" --json results/byzantine.json | tee results/byzantine.txt

echo "== outside the hypothesis: overlapping faults, detect-only checks =="
"$sim" campaign --n 3 --profile chaos --seeds "0..$SMALL" --jobs "$JOBS" --json results/chaos_triplex.json | tee results/chaos_triplex.txt
"$sim" campaign --n 4 --profile chaos --seeds "0..$SMALL" --jobs "$JOBS" --json results/chaos_quad.json | tee results/chaos_quad.txt

echo "== bounded-exhaustive enumeration =="
{ "$sim" exhaustive --n 3 --jobs "$JOBS"; "$sim" exhaustive --n 4 --jobs "$JOBS"; } | tee results/exhaustive.txt

echo "== control-outage tolerance =="
"$sim" outage --csv results/outage.csv | tee results/outage.txt

echo "== 3. mutation check =="
python3 scripts/mutation_check.py --budget 20000 --jobs "$JOBS"
