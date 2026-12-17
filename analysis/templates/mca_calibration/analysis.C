// MCA energy calibration (pulse height [mV] -> deposited energy [keV]) — ROOT version.
//
// Direct response fits on the unclipped events: pol1 (gain, offset) and pol2 (non-linearity).
// INL: largest deviation of the per-energy-bin mean response (TProfile) from the line, relative to
// full scale. Line calibration: median pulse height of the events near the source energy plus
// the origin (what a measurement with one known line would do).
// Output: calibration.csv, calibrated_spectrum.csv, calibration.png/svg, report.md.
#include "detforge.h"

#include <TF1.h>
#include <TGraph.h>
#include <TProfile.h>
#include <TStyle.h>

#include <algorithm>
#include <cmath>
#include <cstdio>
#include <iostream>
#include <vector>

namespace {
const double BIN_KEV = 5.0;          // calibrated spectrum bin width
const double CLIP_MARGIN = 0.995;    // peak >= CLIP_MARGIN * rail counts as clipped
const double LINE_WINDOW_KEV = 15;   // events within this distance of the line define its position
}  // namespace

void analysis() {
  auto run = detforge::Run::current();
  auto ev = run.table("events.csv");
  std::vector<double> e = ev.column("edep_kev"), v = ev.column("peak_mv");
  std::string rep = detforge::read_text(run.path("report.json"));
  const double rail_mv = 1000.0 * detforge::json_number(rep, "rail_v", rep.find("\"sample_waveform\""));
  const double line = detforge::json_number(run.manifest(), "source_energy_kev");

  std::vector<double> eo, vo;
  int clipped = 0;
  for (size_t i = 0; i < e.size(); ++i) {
    if (std::isnan(v[i]) || std::isnan(e[i])) continue;
    if (v[i] >= CLIP_MARGIN * rail_mv) { ++clipped; continue; }
    if (e[i] > 0) { eo.push_back(e[i]); vo.push_back(v[i]); }
  }
  if (eo.size() < 20) { std::cerr << "fewer than 20 unclipped events" << std::endl; gSystem->Exit(2); }
  const double emax = *std::max_element(eo.begin(), eo.end());

  TGraph g(int(eo.size()), eo.data(), vo.data());
  TF1 lin("lin", "pol1", 0, emax), quad("quad", "pol2", 0, emax);
  g.Fit(&lin, "Q0");
  g.Fit(&quad, "Q0");
  const double offset = lin.GetParameter(0), gain = lin.GetParameter(1);

  TProfile prof("prof", ";deposited energy [keV];mean pulse height [mV]", 20, 0, emax);
  for (size_t i = 0; i < eo.size(); ++i) prof.Fill(eo[i], vo[i]);
  const double full_scale = gain * emax + offset;
  double inl = 0;
  for (int b = 1; b <= prof.GetNbinsX(); ++b) {
    if (prof.GetBinEntries(b) < 5) continue;
    inl = std::max(inl, std::fabs(prof.GetBinContent(b) - lin.Eval(prof.GetBinCenter(b))));
  }
  const double inl_pct = 100.0 * inl / full_scale;

  // line calibration: median near the source energy, through the origin
  std::vector<double> near;
  for (size_t i = 0; i < eo.size(); ++i)
    if (std::fabs(eo[i] - line) < LINE_WINDOW_KEV) near.push_back(vo[i]);
  if (near.size() < 10) { std::cerr << "fewer than 10 events near the line" << std::endl; gSystem->Exit(2); }
  std::nth_element(near.begin(), near.begin() + near.size() / 2, near.end());
  const double line_gain = near[near.size() / 2] / line;  // two points: (0,0) and (line, median)
  double line_err = 0;
  for (int k = 0; k <= 50; ++k) {
    double et = emax * k / 50.0;
    line_err = std::max(line_err, std::fabs(quad.Eval(et) / line_gain - et));
  }

  detforge::save_table({"gain_mv_per_kev", "offset_mv", "quad_c2_mv_per_kev2", "inl_pct", "line_gain_mv_per_kev",
                        "line_cal_max_error_kev", "events_used", "events_clipped"},
                       {{gain, offset, quad.GetParameter(2), inl_pct, line_gain, line_err, double(eo.size()),
                         double(clipped)}},
                       "calibration", "Energy calibration (ROOT)");

  TH1D hk("hk", ";calibrated energy [keV];counts", int(std::ceil((emax * 1.1) / BIN_KEV)), 0,
          std::ceil((emax * 1.1) / BIN_KEV) * BIN_KEV);
  for (double x : v)
    if (!std::isnan(x)) hk.Fill((x - offset) / gain);
  std::vector<std::vector<double>> rows;
  for (int b = 1; b <= hk.GetNbinsX(); ++b) rows.push_back({hk.GetBinCenter(b), hk.GetBinContent(b)});
  detforge::save_table({"energy_kev", "counts"}, rows, "calibrated_spectrum", "Calibrated spectrum (keV)");

  gStyle->SetOptStat(0);
  TCanvas c("c", "calibration", 1200, 450);
  c.Divide(2, 1);
  c.cd(1);
  g.SetTitle(Form("gain %.4f mV/keV, INL %.2f %%;deposited energy [keV];pulse height [mV]", gain, inl_pct));
  g.SetMarkerStyle(1);
  g.Draw("AP");
  lin.SetLineColor(kRed + 1);
  lin.Draw("same");
  quad.SetLineColor(kBlue + 1);
  quad.SetLineStyle(2);
  quad.Draw("same");
  c.cd(2);
  hk.SetLineColor(kGray + 2);
  hk.Draw("hist");
  detforge::save_canvas(&c, "calibration");

  char buf[1024];
  std::snprintf(buf, sizeof buf,
                "# Energy calibration (ROOT)\n\n| quantity | value |\n|---|---|\n"
                "| gain (linear fit) | %.5f mV/keV |\n| offset | %.3f mV |\n| quadratic term | %.3e mV/keV² |\n"
                "| INL | %.2f %% of full scale |\n| line calibration (%.1f keV + origin) | %.5f mV/keV |\n"
                "| max energy error of the line calibration | %.1f keV |\n| events used / clipped | %zu / %d |",
                gain, offset, quad.GetParameter(2), inl_pct, line, line_gain, line_err, eo.size(), clipped);
  detforge::report(buf);
  detforge::progress(1, 1);
  std::printf("gain %.6f mV/keV offset %.4f mV INL %.3f %% line_gain %.6f\n", gain, offset, inl_pct, line_gain);
}
