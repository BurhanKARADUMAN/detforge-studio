// Sweep comparison plots — ROOT version.
//
// Plots photopeak, FWHM, resolution and near-rail fraction against the swept parameter,
// computes the log-log sensitivity S = d ln y / d ln x (central differences) and marks the best
// resolution among the unclipped points (no SPICE clipping and at most MAX_NEAR_RAIL_PCT of the
// peaks near the rail). COMPARE_RUNS overlays other sweep runs from the same runs/ directory.
// Output: sweep_summary.csv, sweep_compare.png/svg, report.md.
#include "detforge.h"

#include <TGraph.h>
#include <TLegend.h>
#include <TMultiGraph.h>
#include <TStyle.h>

#include <algorithm>
#include <cmath>
#include <cstdio>
#include <numeric>
#include <vector>

namespace {
const std::vector<std::string> COMPARE_RUNS = {};  // e.g. {"20261206-110322-000"}
const double MAX_NEAR_RAIL_PCT = 1.0;

struct Points {
  std::string id;
  std::vector<double> x, peak, fwhm, res, near;
  std::vector<bool> clipped;
};

Points load(const detforge::Run& run) {
  auto t = run.table("sweep.csv");
  std::vector<double> x = t.column("value");
  std::vector<size_t> order(x.size());
  std::iota(order.begin(), order.end(), 0);
  std::sort(order.begin(), order.end(), [&](size_t a, size_t b) { return x[a] < x[b]; });
  std::vector<double> pk = t.column("photopeak_mv"), fw = t.column("fwhm_mv"), rs = t.column("resolution_pct"),
                      ce = t.column("clipped_events");
  std::vector<double> nr = t.index("clipped_fraction_pct") >= 0 ? t.column("clipped_fraction_pct")
                                                                : std::vector<double>(x.size(), 0.0);
  Points p;
  p.id = run.run_id();
  for (size_t i : order) {
    p.x.push_back(x[i]);
    p.peak.push_back(pk[i]);
    p.fwhm.push_back(fw[i]);
    p.res.push_back(rs[i]);
    p.near.push_back(nr[i]);
    p.clipped.push_back(ce[i] > 0 || nr[i] > MAX_NEAR_RAIL_PCT);
  }
  return p;
}

std::vector<double> log_slope(const std::vector<double>& x, const std::vector<double>& y) {
  const size_t n = x.size();
  std::vector<double> s(n, NAN);
  if (n < 2) return s;
  for (size_t i = 0; i < n; ++i) {
    size_t a = i == 0 ? 0 : i - 1, b = i + 1 == n ? n - 1 : i + 1;
    if (x[a] > 0 && x[b] > 0 && y[a] > 0 && y[b] > 0 && a != b)
      s[i] = (std::log(y[b]) - std::log(y[a])) / (std::log(x[b]) - std::log(x[a]));
  }
  return s;
}
}  // namespace

void analysis() {
  auto run = detforge::Run::current();
  const std::string meta = detforge::read_text(run.path("sweep.json"));
  const std::string param = detforge::json_string(meta, "parameter"), unit = detforge::json_string(meta, "unit");
  std::vector<Points> series = {load(run)};
  const std::string runs_dir = run.dir().substr(0, run.dir().find_last_of('/'));
  for (const auto& id : COMPARE_RUNS) {
    try {
      detforge::Run o(runs_dir + "/" + id);
      if (!o.has("sweep.json") || detforge::json_string(detforge::read_text(o.path("sweep.json")), "parameter") != param) {
        std::printf("skipping %s: not a sweep of %s\n", id.c_str(), param.c_str());
        continue;
      }
      series.push_back(load(o));
    } catch (const std::exception& e) {
      std::printf("skipping %s: %s\n", id.c_str(), e.what());
    }
  }
  const Points& p = series[0];
  const auto s_peak = log_slope(p.x, p.peak), s_fwhm = log_slope(p.x, p.fwhm), s_res = log_slope(p.x, p.res);

  int best = -1;
  bool any_clean = std::find(p.clipped.begin(), p.clipped.end(), false) != p.clipped.end();
  for (size_t i = 0; i < p.x.size(); ++i) {
    if (std::isnan(p.res[i]) || (any_clean && p.clipped[i])) continue;
    if (best < 0 || p.res[i] < p.res[best]) best = int(i);
  }

  std::vector<std::vector<double>> rows;
  for (size_t i = 0; i < p.x.size(); ++i)
    rows.push_back({p.x[i], p.peak[i], p.fwhm[i], p.res[i], s_peak[i], s_fwhm[i], s_res[i], p.near[i],
                    p.clipped[i] ? 1.0 : 0.0});
  detforge::save_table({"value", "photopeak_mv", "fwhm_mv", "resolution_pct", "S_photopeak_mv", "S_fwhm_mv",
                        "S_resolution_pct", "near_rail_pct", "clipped"},
                       rows, "sweep_summary", "Sweep points and log-log sensitivities (ROOT)");

  gStyle->SetOptStat(0);
  TCanvas c("c", "sweep", 1200, 800);
  c.Divide(2, 2);
  const char* labels[4] = {"photopeak [mV]", "FWHM [mV]", "resolution [%]", "peaks near the rail [%]"};
  const int colors[] = {kAzure + 2, kOrange + 7, kGreen + 2, kMagenta + 1, kGray + 2};
  TLegend* leg = new TLegend(0.15, 0.7, 0.5, 0.88);
  for (int k = 0; k < 4; ++k) {
    c.cd(k + 1);
    auto* mg = new TMultiGraph();
    for (size_t sidx = 0; sidx < series.size(); ++sidx) {
      const Points& q = series[sidx];
      const std::vector<double>& y = k == 0 ? q.peak : k == 1 ? q.fwhm : k == 2 ? q.res : q.near;
      auto* g = new TGraph(int(q.x.size()), q.x.data(), y.data());
      g->SetMarkerStyle(20);
      g->SetMarkerColor(colors[sidx % 5]);
      g->SetLineColor(colors[sidx % 5]);
      mg->Add(g, "LP");
      if (k == 0) leg->AddEntry(g, q.id.c_str(), "lp");
    }
    mg->SetTitle(Form(";%s [%s];%s", param.c_str(), unit.c_str(), labels[k]));
    mg->Draw("A");
    if (k == 0) leg->Draw();
  }
  detforge::save_canvas(&c, "sweep_compare");

  std::string text = "# Sweep of " + param + " (ROOT)\n\n| " + param + " [" + unit +
                     "] | photopeak [mV] | resolution [%] | S(photopeak) | near rail [%] | clipped |\n"
                     "|---|---|---|---|---|---|\n";
  char buf[512];
  for (size_t i = 0; i < p.x.size(); ++i) {
    std::snprintf(buf, sizeof buf, "| %g | %.2f | %.3f | %.3f | %.1f | %s |\n", p.x[i], p.peak[i], p.res[i],
                  s_peak[i], p.near[i], p.clipped[i] ? "yes" : "no");
    text += buf;
  }
  if (best >= 0) {
    std::snprintf(buf, sizeof buf, "\nBest resolution%s: **%.3f %%** at %s = %g %s.",
                  any_clean ? " without clipping" : " (every point clipped)", p.res[best], param.c_str(),
                  p.x[best], unit.c_str());
    text += buf;
  }
  detforge::report(text);
  detforge::progress(1, 1);
  std::printf("points %zu best %g res %.4f\n", p.x.size(), best >= 0 ? p.x[best] : NAN,
              best >= 0 ? p.res[best] : NAN);
}
