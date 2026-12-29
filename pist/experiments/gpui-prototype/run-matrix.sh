#!/bin/sh
# Usage: run-matrix.sh <fixtures-dir> <gpui-exe> <outdir> [--visible]
F="$1"; EXE="$2"; O="$3"; V="$4"; D="$(dirname "$0")"; mkdir -p "$O"
for combo in "500 500" "2000 2000" "2000 6000"; do set -- $combo
  node "$D/browser-bench.cjs" --fixtures "$F" --services $1 --logs $2 --samples 30 --out "$O/browser-$1-$2.json" $V 2>>"$O/browser.err"
  node "$D/gpui-bench.cjs" --exe "$EXE" --fixtures "$F" --services $1 --logs $2 --samples 30 --startups 5 --out "$O/gpui-$1-$2.json"
done
echo MATRIX_DONE > "$O/done.txt"
