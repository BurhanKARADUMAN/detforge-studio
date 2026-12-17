#!/usr/bin/env bash
# Re-runs every fit on the open measurement data that passes the calibration gate.
# Inputs: calibration/derived/<id>/ (tools/calib/extract.py). Outputs: calibration/results/<id>/
# (suggestions; never applied automatically, never overwritten -> the old results directory is
# moved aside with a timestamp). Run from the repository root.
set -euo pipefail
B=${DF_STUDIO:-target/release/df-studio}
[ -x "$B" ] || B=target/debug/df-studio
R=calibration/results
stamp=$(date +%Y%m%d-%H%M%S)
for id in flexray_sipm_dcr_temperature dinot_pmt_n2014; do
  [ -d "$R/$id" ] && mv "$R/$id" "$R/$id.old-$stamp"
done

# #3 FlexRay: DCR(T) of Hamamatsu S13360 SiPMs (statistical errors per point)
D=calibration/derived/flexray_sipm_dcr_temperature
for f in dcr_s13360-1375cs_keysight dcr_s13360-3075cs_keysight dcr_s13360-1375cs_tektronix; do
  echo "== #3 $f"
  "$B" data fit flexray_sipm_dcr_temperature --method dcr-temperature --measurement "$D/$f.csv" \
    --x temperature_k --y dcr_kcps --yerr dcr_err_kcps --t-ref 298.15 -o "$R/flexray_sipm_dcr_temperature/$f"
done

# #5 N2014 PMT
D=calibration/derived/dinot_pmt_n2014
args=()
for v in 800 820 840 880 900 920 950 980; do args+=(--measurement "$D/spe_${v}v.csv" --bias "$v"); done
echo "== #5 SPE / gain-voltage"
"$B" data fit dinot_pmt_n2014 --method pmt-spe-scan "${args[@]}" --v-ref 950 --termination-ohm 50 \
  --component nnvt_n2014 -o "$R/dinot_pmt_n2014/spe"
echo "== #5 TTS (effective: laser + readout jitter not subtracted, README 3.2)"
"$B" data fit dinot_pmt_n2014 --method time-spread --measurement "$D/tts.csv" --x t_ns --y counts \
  --jitter 0 --rebin 25 --component nnvt_n2014 -o "$R/dinot_pmt_n2014/tts"
echo "== #5 dark count rate (800 V, 10 mV ~ 1/4 SPE, first 60 min excluded as in README 3.3)"
for th in 5 10 15 20; do
  "$B" data fit dinot_pmt_n2014 --method count-rate --measurement "$D/dark_counts.csv" --x time_min \
    --y "counts_${th}mv" --interval-s 300 --skip-min 60 --component nnvt_n2014 -o "$R/dinot_pmt_n2014/dcr_${th}mv"
done
# Threshold curve DCR(V_th) = DCR_0 * exp(-V_th / V_scale) can also be fitted directly from a
# summary table (threshold_mv, dcr_hz[, dcr_err_hz]) via `--method dcr-threshold`.
echo "== #5 afterpulses (950 V, 0.5 p.e., 60 ns - 5 us, README 3.5)"
pre=$(grep -o '"pretrigger_window_ns_total": [0-9.e+-]*' "$D/provenance.json" | awk '{print $2}')
"$B" data fit dinot_pmt_n2014 --method afterpulse --measurement "$D/afterpulse_candidates.csv" \
  --events "$D/afterpulse_events.csv" --pre-ns "$pre" --window-ns 4940 --threshold 0.5 \
  --component nnvt_n2014 -o "$R/dinot_pmt_n2014/afterpulse"

# #1 Hamburg SiPM single-step (runs when calibration/derived/uhh_sipm_single_step/ is extracted)
D=calibration/derived/uhh_sipm_single_step
if [ -f "$D/corner_finger_120ns.csv" ]; then
  [ -d "$R/uhh_sipm_single_step" ] && mv "$R/uhh_sipm_single_step" "$R/uhh_sipm_single_step.old-$stamp"
  echo "== #1 Hamburg corner finger spectrum (20 C, Vov 5 V, 120 ns gate)"
  "$B" data fit uhh_sipm_single_step --method hamburg-finger --measurement "$D/corner_finger_120ns.csv" \
    --x area_mv_ns --y counts --termination-ohm 50 --component ketek_pm1125 \
    -o "$R/uhh_sipm_single_step/corner_finger"
fi
