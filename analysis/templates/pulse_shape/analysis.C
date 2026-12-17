// Pulse shape analysis — ROOT version: rise/fall time, LE/ToT, CFD timing and jitter slope.
//
// Same method as analysis.py: baseline from the samples before the pulse, polarity from the
// largest excursion, linear interpolation of crossings, CFD s(t) = f*v(t) - v(t-d) with the
// zero crossing on the leading edge; sigma_t = sigma_V / |ds/dt|.
// Output: pulse_shape.csv, pulse_shape.png/svg, report.md.
#include "detforge.h"

#include <TGraph.h>
#include <TLine.h>
#include <TStyle.h>

#include <algorithm>
#include <cmath>
#include <cstdio>
#include <vector>

namespace {
const double CFD_FRACTION = 0.3;
const double CFD_DELAY_NS = 0;     // <= 0: use the measured 10-90 % rise time
const double LE_FRACTION = 0.05;   // LE / ToT threshold as a fraction of the amplitude

std::vector<double> T, Y;

// First crossing of `level` walking from `start` in direction `step` (linear interpolation).
double cross(double level, int start, int step) {
  for (int i = start; i + step >= 0 && i + step < int(Y.size()); i += step) {
    int j = i + step;
    if ((Y[i] - level) * (Y[j] - level) <= 0 && Y[i] != Y[j])
      return T[i] + (level - Y[i]) * (T[j] - T[i]) / (Y[j] - Y[i]);
  }
  return NAN;
}

double interp(double x) {
  if (x <= T.front()) return 0.0;  // before the record: baseline
  if (x >= T.back()) return Y.back();
  size_t k = std::upper_bound(T.begin(), T.end(), x) - T.begin();
  return Y[k - 1] + (x - T[k - 1]) * (Y[k] - Y[k - 1]) / (T[k] - T[k - 1]);
}
}  // namespace

void analysis() {
  auto run = detforge::Run::current();
  auto wf = run.table("waveform.csv");
  T = wf.column("t_ns");
  std::vector<double> v = wf.column("voltage_mv");
  const double dt = T[1] - T[0];

  int i_ext = 0;
  for (size_t i = 0; i < v.size(); ++i)
    if (std::fabs(v[i] - v[0]) > std::fabs(v[i_ext] - v[0])) i_ext = int(i);
  const double pol = v[i_ext] >= v[0] ? 1.0 : -1.0;
  const double band = 0.02 * std::fabs(v[i_ext] - v[0]);
  std::vector<double> pre;
  for (size_t i = 0; i < v.size() && std::fabs(v[i] - v[0]) <= band; ++i) pre.push_back(v[i]);
  if (pre.empty()) pre.push_back(v[0]);
  std::nth_element(pre.begin(), pre.begin() + pre.size() / 2, pre.end());
  const double base = pre[pre.size() / 2];
  Y.resize(v.size());
  for (size_t i = 0; i < v.size(); ++i) Y[i] = pol * (v[i] - base);
  const int i_pk = int(std::max_element(Y.begin(), Y.end()) - Y.begin());
  const double amp = Y[i_pk];

  const double t10r = cross(0.1 * amp, i_pk, -1), t90r = cross(0.9 * amp, i_pk, -1);
  const double t90f = cross(0.9 * amp, i_pk, 1), t10f = cross(0.1 * amp, i_pk, 1);
  const double rise = t90r - t10r, fall = t10f - t90f;
  const double thr = LE_FRACTION * amp;
  const double t_le = cross(thr, i_pk, -1), tot = cross(thr, i_pk, 1) - t_le;

  const double delay = CFD_DELAY_NS > 0 ? CFD_DELAY_NS : rise;
  std::vector<double> s(Y.size());
  for (size_t i = 0; i < Y.size(); ++i) s[i] = CFD_FRACTION * Y[i] - interp(T[i] - delay);
  double t_cfd = NAN, slope = NAN;
  const int stop = std::min<int>(int(s.size()), i_pk + int(std::lround(delay / dt)) + 1);
  for (int i = 1; i < stop; ++i) {
    if ((s[i - 1] > 0 && s[i] <= 0) || (s[i - 1] >= 0 && s[i] < 0)) {
      t_cfd = T[i - 1] + s[i - 1] * dt / (s[i - 1] - s[i]);
      slope = std::fabs(s[i] - s[i - 1]) / dt;
      break;
    }
  }

  detforge::save_table({"baseline_mv", "amplitude_mv", "rise_10_90_ns", "fall_90_10_ns", "le_time_ns", "tot_ns",
                        "cfd_fraction", "cfd_delay_ns", "cfd_time_ns", "cfd_slope_mv_per_ns",
                        "cfd_jitter_ns_per_mv_noise"},
                       {{base, amp, rise, fall, t_le, tot, CFD_FRACTION, delay, t_cfd, slope, 1.0 / slope}},
                       "pulse_shape", "Pulse shape (ROOT)");

  gStyle->SetOptStat(0);
  TCanvas c("c", "pulse", 900, 500);
  TGraph gy(int(T.size()), T.data(), Y.data()), gs(int(T.size()), T.data(), s.data());
  gy.SetTitle(Form("rise %.2f ns, fall %.1f ns, CFD %.2f ns;t [ns];amplitude [mV]", rise, fall, t_cfd));
  gy.SetLineWidth(2);
  gy.Draw("AL");
  gy.GetYaxis()->SetRangeUser(std::min(0.0, *std::min_element(s.begin(), s.end())) * 1.1, amp * 1.1);
  gs.SetLineColor(kAzure + 1);
  gs.Draw("L same");
  TLine lc(t_cfd, gy.GetYaxis()->GetXmin(), t_cfd, amp);
  lc.SetLineStyle(2);
  lc.SetLineColor(kAzure + 1);
  lc.Draw();
  detforge::save_canvas(&c, "pulse_shape");

  char buf[1024];
  std::snprintf(buf, sizeof buf,
                "# Pulse shape (ROOT)\n\n| quantity | value |\n|---|---|\n| amplitude | %.2f mV |\n"
                "| rise time 10–90 %% | %.3f ns |\n| fall time 90–10 %% | %.2f ns |\n"
                "| LE @ %.1f mV | %.3f ns, ToT %.2f ns |\n| CFD (f = %.2f, d = %.2f ns) | %.3f ns |\n"
                "| CFD jitter per 1 mV RMS noise | %.4f ns |",
                amp, rise, fall, thr, t_le, tot, CFD_FRACTION, delay, t_cfd, 1.0 / slope);
  detforge::report(buf);
  detforge::progress(1, 1);
  std::printf("rise %.4f ns fall %.4f ns cfd %.4f ns amp %.3f mV\n", rise, fall, t_cfd, amp);
}
