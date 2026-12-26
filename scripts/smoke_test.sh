#!/usr/bin/env bash
# End-to-end smoke test for the Platen CLI (macOS bash 3.2 compatible).
#
# Environment overrides:
#   PLATEN_BIN  CLI binary under test        (default: <repo>/target/debug/platen)
#   TEST_DIR    folder containing test JPEGs (default: <repo>/test)
#   OUT_DIR     scratch output directory     (default: /tmp/platen_smoke; wiped at start)
#
# Exit status: 0 if every step passes, non-zero otherwise.

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PLATEN_BIN="${PLATEN_BIN:-$ROOT/target/debug/platen}"
TEST_DIR="${TEST_DIR:-$ROOT/test}"
OUT_DIR="${OUT_DIR:-/tmp/platen_smoke}"

FAILURES=0
STEP_NAMES=()
STEP_TIMES=()
STEP_STATUS=()
FILES=()
RAW_FILES=()
INSPECT_FILES=()
BATCH_OUTPUTS=()
VERIFY_INDEX=0

fail() { printf '  ERROR: %s\n' "$*" >&2; }
now() { perl -MTime::HiRes=time -e 'printf "%.3f\n", time'; }

# Sort input lines like Platen's list_photos(): case-insensitive natural order.
natural_sort() {
  perl -e '
    use strict;
    use warnings;
    sub natcmp {
      my ($a, $b) = @_;
      my @A = split /(\d+)/, lc($a);
      my @B = split /(\d+)/, lc($b);
      my ($i, $j) = (0, 0);
      while ($i < @A && $j < @B) {
        my ($x, $y) = ($A[$i], $B[$j]);
        my $c;
        if ($x =~ /^\d+$/ && $y =~ /^\d+$/) {
          $c = ($x <=> $y);
        } else {
          $c = $x cmp $y;
        }
        return $c if $c;
        $i++; $j++;
      }
      my $tail = (@A - $i) <=> (@B - $j);
      return $tail if $tail;
      return $a cmp $b;
    }
    chomp(my @lines = <STDIN>);
    @lines = grep { length $_ } @lines;
    print "$_\n" for sort { natcmp($a, $b) } @lines;
  '
}

# 1-based plate number (natural sort index) for a basename in TEST_DIR.
plate_for_basename() {
  local target="$1" i=1 f
  for f in "${FILES[@]}"; do
    if [ "${f##*/}" = "$target" ]; then
      printf '%s\n' "$i"
      return 0
    fi
    i=$((i + 1))
  done
  return 1
}

preflight() {
  if [ ! -x "$PLATEN_BIN" ]; then
    printf 'smoke_test: PLATEN_BIN is not executable: %s\n' "$PLATEN_BIN" >&2
    exit 1
  fi
  if [ ! -d "$TEST_DIR" ]; then
    printf 'smoke_test: TEST_DIR does not exist: %s\n' "$TEST_DIR" >&2
    exit 1
  fi
  if ! command -v python3 >/dev/null 2>&1; then
    printf 'smoke_test: python3 is required for JSON validation\n' >&2
    exit 1
  fi
  if ! command -v perl >/dev/null 2>&1; then
    printf 'smoke_test: perl is required for natural sorting and timing\n' >&2
    exit 1
  fi
  case "$OUT_DIR" in
    ""|"/") printf 'smoke_test: refusing to wipe unsafe OUT_DIR: %s\n' "$OUT_DIR" >&2; exit 1 ;;
  esac

  rm -rf "$OUT_DIR"
  mkdir -p "$OUT_DIR"

  # Collect JPEG files (jpg/jpeg/jpe, case-insensitive), skipping dotfiles.
  local f base ext lower line
  RAW_FILES=()
  for f in "$TEST_DIR"/*; do
    [ -f "$f" ] || continue
    base="${f##*/}"
    case "$base" in .*) continue ;; esac
    ext="${base##*.}"
    lower="$(printf '%s' "$ext" | tr '[:upper:]' '[:lower:]')"
    case "$lower" in
      jpg|jpeg|jpe) RAW_FILES+=("$f") ;;
    esac
  done
  if [ "${#RAW_FILES[@]}" -eq 0 ]; then
    printf 'smoke_test: no JPEG files found in %s\n' "$TEST_DIR" >&2
    exit 1
  fi

  FILES=()
  while IFS= read -r line; do
    if [ -n "$line" ]; then
      FILES+=("$line")
    fi
  done < <(printf '%s\n' "${RAW_FILES[@]}" | natural_sort)
  if [ "${#FILES[@]}" -eq 0 ]; then
    printf 'smoke_test: failed to list JPEG files in %s\n' "$TEST_DIR" >&2
    exit 1
  fi

  printf 'Platen smoke test\n'
  printf '  binary   : %s\n' "$PLATEN_BIN"
  printf '  test dir : %s\n' "$TEST_DIR"
  printf '  out dir  : %s\n' "$OUT_DIR"
  printf '  JPEGs    : %d in natural sort order:\n' "${#FILES[@]}"
  local i=1
  for f in "${FILES[@]}"; do
    printf '    plate %2d  %s\n' "$i" "${f##*/}"
    i=$((i + 1))
  done
}

# Step 1: inspect the first three JPEGs with --json and validate the payload.
step_inspect() {
  INSPECT_FILES=()
  local f
  for f in "${FILES[@]}"; do
    INSPECT_FILES+=("$f")
    if [ "${#INSPECT_FILES[@]}" -ge 3 ]; then
      break
    fi
  done

  local json_out="$OUT_DIR/inspect.json" log="$OUT_DIR/inspect.log"
  printf '  files:'
  for f in "${INSPECT_FILES[@]}"; do
    printf ' %s' "${f##*/}"
  done
  printf '\n'

  if ! "$PLATEN_BIN" inspect "${INSPECT_FILES[@]}" --json > "$json_out" 2> "$log"; then
    cat "$log" >&2
    fail "platen inspect exited non-zero"
    return 1
  fi

  if ! python3 - "$json_out" "${INSPECT_FILES[@]}" <<'PY'
import json
import os
import sys

json_path = sys.argv[1]
files = sys.argv[2:]
errors = []

try:
    with open(json_path, "r", encoding="utf-8") as fh:
        records = json.load(fh)
except Exception as exc:  # noqa: BLE001 - report any parse failure
    print("cannot parse inspect JSON: %s" % exc, file=sys.stderr)
    sys.exit(1)

if not isinstance(records, list):
    print("inspect JSON top level is not a list", file=sys.stderr)
    sys.exit(1)

def is_int(value):
    return isinstance(value, int) and not isinstance(value, bool)

by_name = {}
for rec in records:
    if isinstance(rec, dict) and isinstance(rec.get("file"), str):
        by_name[os.path.basename(rec["file"])] = rec

if len(records) != len(files):
    errors.append("expected %d records, got %d" % (len(files), len(records)))

required = ("file", "file_bytes", "icc_description", "icc_bytes", "icc_chunks",
            "has_exif", "jfif_density", "metadata")
for path in files:
    name = os.path.basename(path)
    rec = by_name.get(name)
    if rec is None:
        errors.append("%s: missing from inspect JSON" % name)
        continue
    for key in required:
        if key not in rec:
            errors.append("%s: missing field %r" % (name, key))
    if not is_int(rec.get("file_bytes")) or rec.get("file_bytes", 0) <= 0:
        errors.append("%s: file_bytes must be a positive integer" % name)
    elif rec["file_bytes"] != os.path.getsize(path):
        errors.append("%s: file_bytes %s != actual %s" % (name, rec["file_bytes"], os.path.getsize(path)))
    if not isinstance(rec.get("has_exif"), bool):
        errors.append("%s: has_exif must be boolean" % name)
    if not (rec.get("icc_description") is None or isinstance(rec.get("icc_description"), str)):
        errors.append("%s: icc_description must be string or null" % name)
    for key in ("icc_bytes", "icc_chunks"):
        if not is_int(rec.get(key)) or rec.get(key, -1) < 0:
            errors.append("%s: %s must be a non-negative integer" % (name, key))
    if "jfif_density" in rec and rec["jfif_density"] is not None and not isinstance(rec["jfif_density"], list):
        errors.append("%s: jfif_density must be a list or null" % name)
    meta = rec.get("metadata")
    if not isinstance(meta, dict):
        errors.append("%s: metadata must be an object" % name)
    else:
        for key in ("width", "height"):
            if not is_int(meta.get(key)) or meta.get(key, 0) <= 0:
                errors.append("%s: metadata.%s must be a positive integer" % (name, key))
        if not is_int(meta.get("orientation")) or not (1 <= meta.get("orientation", 0) <= 8):
            errors.append("%s: metadata.orientation must be in 1..8" % name)
        if "make" not in meta or "model" not in meta:
            errors.append("%s: metadata.make/model missing" % name)

if errors:
    print("inspect JSON validation failed:", file=sys.stderr)
    for err in errors:
        print("  - " + err, file=sys.stderr)
    sys.exit(1)

for path in files:
    name = os.path.basename(path)
    rec = by_name[name]
    meta = rec["metadata"]
    print("  %s: %sx%s %s %s, has_exif=%s, icc=%r (%s bytes), file_bytes=%s" % (
        name, meta["width"], meta["height"], meta.get("make"), meta.get("model"),
        rec["has_exif"], rec.get("icc_description"), rec["icc_bytes"], rec["file_bytes"]))
print("  PASS: inspect JSON validated for %d file(s)" % len(files))
PY
  then
    fail "inspect JSON validation failed"
    return 1
  fi
  return 0
}

# Step 2: small preview of _FSH0158.jpg.
step_preview() {
  local src="$TEST_DIR/_FSH0158.jpg"
  if [ ! -f "$src" ]; then
    fail "missing test photo: $src"
    return 1
  fi
  local plate
  plate="$(plate_for_basename "_FSH0158.jpg")" || { fail "cannot derive plate for _FSH0158.jpg"; return 1; }
  local out="$OUT_DIR/preview_fsh0158.jpg" log="$OUT_DIR/preview.log"
  printf '  _FSH0158.jpg -> %s (paper/colophon, plate %s, width 640)\n' "${out##*/}" "$plate"
  if ! "$PLATEN_BIN" preview "$src" --output "$out" --surface paper --style colophon --plate "$plate" --width 640 --quality 85 > "$log" 2>&1; then
    cat "$log" >&2
    fail "platen preview exited non-zero"
    return 1
  fi
  cat "$log"
  if [ ! -s "$out" ]; then
    fail "preview output missing or empty: $out"
    return 1
  fi
  return 0
}

# Step 3: full-resolution renders of _FSH0158.jpg in paper/colophon and darkroom/colophon.
step_render() {
  local src="$TEST_DIR/_FSH0158.jpg"
  if [ ! -f "$src" ]; then
    fail "missing test photo: $src"
    return 1
  fi
  local plate
  plate="$(plate_for_basename "_FSH0158.jpg")" || { fail "cannot derive plate for _FSH0158.jpg"; return 1; }

  local variant out log
  for variant in paper darkroom; do
    out="$OUT_DIR/render_${variant}_colophon.jpg"
    log="$OUT_DIR/render_${variant}_colophon.log"
    printf '  _FSH0158.jpg -> %s (surface=%s style=colophon plate=%s)\n' "${out##*/}" "$variant" "$plate"
    if ! "$PLATEN_BIN" render "$src" --output "$out" --surface "$variant" --style colophon --plate "$plate" > "$log" 2>&1; then
      cat "$log" >&2
      fail "platen render failed ($variant/colophon)"
      return 1
    fi
    cat "$log"
    if [ ! -s "$out" ]; then
      fail "render output missing or empty: $out"
      return 1
    fi
  done
  return 0
}

# Step 4: batch every JPEG in TEST_DIR to OUT_DIR/batch with darkroom/colophon.
step_batch() {
  BATCH_OUTPUTS=()
  local out_dir="$OUT_DIR/batch"
  local log="$OUT_DIR/batch.log"
  local manifest="$OUT_DIR/batch_manifest.json"

  local f name stem
  for f in "${FILES[@]}"; do
    name="${f##*/}"
    stem="${name%.*}"
    # Mirrors platen_core::render::output_file_name for the default hairline mode.
    BATCH_OUTPUTS+=("$out_dir/${stem}__darkroom__colophon.jpg")
  done

  printf '  batch %d files -> %s (surface=darkroom style=colophon)\n' "${#FILES[@]}" "${out_dir##*/}"
  if ! "$PLATEN_BIN" batch "${FILES[@]}" --out-dir "$out_dir" --surface darkroom --style colophon --manifest "$manifest" > "$log" 2>&1; then
    cat "$log" >&2
    fail "platen batch exited non-zero"
    return 1
  fi
  cat "$log"

  if ! python3 - "$manifest" "${BATCH_OUTPUTS[@]}" <<'PY'
import json
import os
import sys

manifest_path = sys.argv[1]
expected = sys.argv[2:]
errors = []

try:
    with open(manifest_path, "r", encoding="utf-8") as fh:
        summary = json.load(fh)
except Exception as exc:  # noqa: BLE001 - report any parse failure
    print("cannot parse batch manifest: %s" % exc, file=sys.stderr)
    sys.exit(1)

for key in ("total", "succeeded", "failed", "outputs", "errors"):
    if key not in summary:
        errors.append("manifest missing key %r" % key)
if summary.get("total") != len(expected):
    errors.append("manifest total %s != expected %d" % (summary.get("total"), len(expected)))
if summary.get("succeeded") != len(expected):
    errors.append("manifest succeeded %s != expected %d" % (summary.get("succeeded"), len(expected)))
if summary.get("failed") != 0:
    errors.append("manifest failed %s != 0" % summary.get("failed"))
if summary.get("errors"):
    errors.append("manifest errors not empty: %r" % (summary.get("errors"),))
outputs = summary.get("outputs")
if not isinstance(outputs, list) or len(outputs) != len(expected):
    errors.append("manifest outputs list length mismatch")
for path in expected:
    if not os.path.isfile(path):
        errors.append("missing batch output: %s" % path)
    elif os.path.getsize(path) == 0:
        errors.append("empty batch output: %s" % path)

if errors:
    print("batch manifest validation failed:", file=sys.stderr)
    for err in errors:
        print("  - " + err, file=sys.stderr)
    sys.exit(1)

print("  PASS: batch manifest reports %s/%s outputs, all %d expected files present" % (
    summary["succeeded"], summary["total"], len(expected)))
PY
  then
    return 1
  fi
  return 0
}

# Plate number the batch manifest recorded for an input basename.
manifest_plate() {
  python3 - "$1" "$2" <<'PY2'
import json, os, sys
for rec in json.load(open(sys.argv[1], encoding="utf-8"))["outputs"]:
    if os.path.basename(rec["input"]) == sys.argv[2]:
        print(rec["plate"])
        sys.exit(0)
sys.exit(1)
PY2
}

# Run one verify invocation with --pixels; returns non-zero on failure.
run_verify() {
  local input="$1" output="$2" surface="$3" style="$4" plate="$5"
  VERIFY_INDEX=$((VERIFY_INDEX + 1))
  local log="$OUT_DIR/verify_${VERIFY_INDEX}.log"
  printf '  verify %s -> %s [surface=%s style=%s plate=%s --pixels]\n' "${input##*/}" "${output##*/}" "$surface" "$style" "$plate"
  if ! "$PLATEN_BIN" verify "$input" "$output" --surface "$surface" --style "$style" --plate "$plate" --pixels > "$log" 2>&1; then
    cat "$log" >&2
    fail "verify failed: ${output##*/}"
    return 1
  fi
  if ! grep -q "verify .*: PASS" "$log"; then
    cat "$log" >&2
    fail "verify output lacks PASS line: $log"
    return 1
  fi
  grep -E "photo_region_psnr|^  dims " "$log" | sed 's/^/    /' || true
  return 0
}

# Step 5: verify several outputs, including --pixels photo-region comparison.
step_verify() {
  local src158="$TEST_DIR/_FSH0158.jpg"
  if [ ! -f "$src158" ]; then
    fail "missing test photo: $src158"
    return 1
  fi
  local plate158
  plate158="$(plate_for_basename "_FSH0158.jpg")" || { fail "cannot derive plate for _FSH0158.jpg"; return 1; }

  local failed=0
  if ! run_verify "$src158" "$OUT_DIR/render_paper_colophon.jpg" paper colophon "$plate158"; then
    failed=$((failed + 1))
  fi
  if ! run_verify "$src158" "$OUT_DIR/render_darkroom_colophon.jpg" darkroom colophon "$plate158"; then
    failed=$((failed + 1))
  fi
  # Batch numbers plates in natural file order (like the app's filmstrip);
  # take each output's plate from the manifest and check it agrees.
  local name plate expected
  for name in "_FSH0158.jpg" "A 2.jpg" "DSCF0181.JPG"; do
    if [ ! -f "$TEST_DIR/$name" ]; then
      fail "missing test photo: $TEST_DIR/$name"
      failed=$((failed + 1))
      continue
    fi
    plate="$(manifest_plate "$OUT_DIR/batch_manifest.json" "$name")" || { fail "no manifest entry for $name"; failed=$((failed + 1)); continue; }
    expected="$(plate_for_basename "$name")"
    if [ "$plate" != "$expected" ]; then
      fail "batch plate for $name is $plate, natural order says $expected"
      failed=$((failed + 1))
    fi
    if ! run_verify "$TEST_DIR/$name" "$OUT_DIR/batch/${name%.*}__darkroom__colophon.jpg" darkroom colophon "$plate"; then
      failed=$((failed + 1))
    fi
  done

  if [ "$failed" -ne 0 ]; then
    fail "$failed verification case(s) failed"
    return 1
  fi
  return 0
}

# Check JPEG magic bytes (FFD8FF start, FFD9 end) and minimum file size.
check_jpeg() {
  local path="$1" min_bytes="$2" size magic tail_hex
  if [ ! -f "$path" ]; then
    fail "missing output file: $path"
    return 1
  fi
  size="$(stat -f%z "$path" 2>/dev/null || wc -c < "$path" | tr -d ' ')"
  if [ "$size" -lt "$min_bytes" ]; then
    fail "output too small (${size} bytes < ${min_bytes}): $path"
    return 1
  fi
  magic="$(od -An -tx1 -N3 "$path" | tr -d ' \t\n\r')"
  tail_hex="$(tail -c 2 "$path" | od -An -tx1 | tr -d ' \t\n\r')"
  if [ "$magic" != "ffd8ff" ]; then
    fail "bad JPEG start marker (${magic}): $path"
    return 1
  fi
  if [ "$tail_hex" != "ffd9" ]; then
    fail "bad JPEG end marker (${tail_hex}): $path"
    return 1
  fi
  printf '  ok  %9d bytes  %s\n' "$size" "${path##*/}"
  return 0
}

# Step 6: JPEG magic and non-trivial size for every produced output.
step_jpeg_integrity() {
  local failed=0 count=0
  if check_jpeg "$OUT_DIR/preview_fsh0158.jpg" 5000; then count=$((count + 1)); else failed=$((failed + 1)); fi
  if check_jpeg "$OUT_DIR/render_paper_colophon.jpg" 1048576; then count=$((count + 1)); else failed=$((failed + 1)); fi
  if check_jpeg "$OUT_DIR/render_darkroom_colophon.jpg" 1048576; then count=$((count + 1)); else failed=$((failed + 1)); fi
  if [ "${#BATCH_OUTPUTS[@]}" -gt 0 ]; then
    local out
    for out in "${BATCH_OUTPUTS[@]}"; do
      if check_jpeg "$out" 1048576; then count=$((count + 1)); else failed=$((failed + 1)); fi
    done
  fi
  if [ "$failed" -ne 0 ]; then
    fail "${failed} output file(s) failed JPEG magic/size checks"
    return 1
  fi
  printf '  PASS: %d output files carry JPEG magic (FFD8FF ... FFD9) and non-trivial sizes\n' "$count"
  return 0
}

# Step 7: every test photo on one light table, each picture checked against its source.
step_lightbox() {
  local out="$OUT_DIR/lightbox.jpg" log="$OUT_DIR/lightbox.log"
  if ! "$PLATEN_BIN" lightbox "$TEST_DIR" -o "$out" --format "${FILES[0]##*/}=4x5" --verify > "$log" 2>&1; then
    cat "$log" >&2
    fail "platen lightbox failed"
    return 1
  fi
  head -1 "$log"
}

run_step() {
  local name="$1" fn="$2"
  local start end dur rc status
  start="$(now)"
  printf '\n==> %s\n' "$name"
  rc=0
  "$fn" || rc=$?
  end="$(now)"
  dur="$(awk -v s="$start" -v e="$end" 'BEGIN { printf "%.2f", e - s }')"
  if [ "$rc" -eq 0 ]; then
    status="PASS"
  else
    status="FAIL"
    FAILURES=$((FAILURES + 1))
  fi
  STEP_NAMES+=("$name")
  STEP_TIMES+=("$dur")
  STEP_STATUS+=("$status")
  printf '[%s] %s (%.2fs)\n' "$status" "$name" "$dur"
  return 0
}

print_summary() {
  printf '\n==================== SUMMARY ====================\n'
  printf '%-32s %10s  %s\n' "Step" "Duration" "Result"
  printf '%-32s %10s  %s\n' "--------------------------------" "----------" "------"
  local i
  for i in "${!STEP_NAMES[@]}"; do
    printf '%-32s %8ss  %s\n' "${STEP_NAMES[$i]}" "${STEP_TIMES[$i]}" "${STEP_STATUS[$i]}"
  done
  if [ "$FAILURES" -eq 0 ]; then
    printf '\nRESULT: ALL STEPS PASSED\n'
  else
    printf '\nRESULT: %d STEP(S) FAILED\n' "$FAILURES"
  fi
}

preflight

run_step "1. inspect --json" step_inspect
run_step "2. preview" step_preview
run_step "3. render paper+darkroom" step_render
run_step "4. batch darkroom/colophon" step_batch
run_step "5. verify --pixels" step_verify
run_step "6. JPEG magic & size" step_jpeg_integrity
run_step "7. lightbox --verify" step_lightbox

print_summary

if [ "$FAILURES" -ne 0 ]; then
  exit 1
fi
exit 0
