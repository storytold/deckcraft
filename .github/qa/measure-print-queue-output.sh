#!/usr/bin/env bash
set -euo pipefail

# Reuse the shared scheduler setup through validation of its private file queue.
shared=shared-print/crates/print/examples/print_acceptance/cups_capture.sh
anchor='timeout 20s "$harness" list | tee "$results/discovery.log"'
grep -Fxq "$anchor" "$shared"
awk -v anchor="$anchor" '$0 == anchor { exit } { print }' "$shared" >"$RUNNER_TEMP/deckcraft-cups-setup.sh"
source "$RUNNER_TEMP/deckcraft-cups-setup.sh" "$1" "$PWD/deckcraft-print-output"

timeout 20s lpadmin -h "$CUPS_SERVER" -d "$queue"
test -z "$(timeout 10s lpstat -W all -o "$queue")"
sudo -n test ! -e "$capture"
sudo -n install -m 0600 /dev/null "$capture"

DECKCRAFT_PRIVATE_CUPS=1 timeout 90s "$harness" --test-threads=1 --nocapture print 2>&1 | tee "$results/ui-tests.log"
for test in \
    print_from_quick_access_opens_settings_and_job_feedback_survives_leaving \
    print_previews_pages_and_prints_a_pdf \
    direct_print_reports_the_spooler_failure_and_keeps_the_viewer \
    direct_print_to_private_cups_from_quick_access; do
    grep -Eq "^test .*::${test} \\.\\.\\. (ok|DECKCRAFT_RECEIPT=)" "$results/ui-tests.log"
done
mapfile -t receipts < <(sed -nE 's/^.*DECKCRAFT_RECEIPT=(craft-print-capture-[0-9]+)$/\1/p' "$results/ui-tests.log")
[[ ${#receipts[@]} == 1 ]]
job_id=${receipts[0]}

for elapsed in {1..60}; do
    timeout 10s lpstat -W completed -o "$queue" >"$results/completed-jobs.log"
    if awk -v id="$job_id" '$1 == id { seen=1 } END { exit !seen }' "$results/completed-jobs.log" && sudo -n test -s "$capture"; then
        sudo -n cat -- "$capture" >"$results/captured.pdf"
        break
    fi
    sleep 1
done
timeout 10s lpstat -W all -o "$queue" >"$results/all-jobs.log"
[[ $(awk '{print $1}' "$results/all-jobs.log") == "$job_id" ]]
pdfinfo "$results/captured.pdf" >"$results/captured.pdfinfo"
grep -Eq '^Pages: +2$' "$results/captured.pdfinfo"
pdftoppm -r 36 "$results/captured.pdf" "$results/page"
python3 - "$results" <<'PY' | tee "$results/page-order.log"
import pathlib
import sys

root = pathlib.Path(sys.argv[1])
for n, expected in enumerate(((224, 32, 32), (32, 64, 224)), 1):
    magic, width, height, maximum, pixels = (root / f"page-{n}.ppm").read_bytes().split(maxsplit=4)
    w, h = int(width), int(height)
    assert magic == b"P6" and maximum == b"255" and len(pixels) == 3*w*h
    offset = 3 * ((h//2) * w + w//2)
    actual = tuple(pixels[offset:offset+3])
    assert all(abs(a-e) <= 25 for a, e in zip(actual, expected)), (n, actual, expected)
    print(f"Page {n}: center RGB {actual}, expected {expected}")
PY
(cd "$results" && sha256sum captured.pdf) | tee "$results/sha256.txt"
