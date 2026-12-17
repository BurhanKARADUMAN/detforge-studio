// Light collection efficiency and photoelectron statistics — ROOT version.
//
// light yield = sum(n_optical_photons)/sum(edep), p.e. yield = sum(n_pe)/sum(edep),
// detection efficiency = sum(n_pe)/sum(n_optical_photons) = LCE x PDE_eff (LCE from the project).
// Photopeak events: R_stat = 2.355/sqrt(<N_pe>), ENF = var(N_pe)/<N_pe>.
// Output: light_collection.csv, light_by_interaction.csv, light_collection.png/svg, report.md.
#include "detforge.h"

#include <TF1.h>
#include <TGraph.h>
#include <TStyle.h>

#include <cmath>
#include <cstdio>
#include <map>
#include <vector>

namespace {
const double PHOTOPEAK_WINDOW_KEV = 5.0;
}

void analysis() {
  auto run = detforge::Run::current();
  auto ev = run.table("events.csv");
  std::vector<double> e = ev.column("edep_kev"), nph = ev.column("n_optical_photons"), npe = ev.column("n_pe");
  const int k_int = ev.index("interaction");
  const double lce = detforge::json_number(detforge::read_text(run.path("project.dfproj.json")),
                                           "optical_collection_eff");
  const double e_src = detforge::json_number(run.manifest(), "source_energy_kev");

  struct Sums { double e = 0, ph = 0, pe = 0; long n = 0; };
  Sums all;
  std::map<std::string, Sums> by;
  std::vector<double> pk, ge, gpe;
  for (size_t i = 0; i < e.size(); ++i) {
    if (!(e[i] > 0) || std::isnan(nph[i]) || std::isnan(npe[i])) continue;
    Sums& s = by[k_int >= 0 ? ev.rows[i][k_int] : "all"];
    for (Sums* t : {&all, &s}) { t->e += e[i]; t->ph += nph[i]; t->pe += npe[i]; ++t->n; }
    if (std::fabs(e[i] - e_src) < PHOTOPEAK_WINDOW_KEV) pk.push_back(npe[i]);
    ge.push_back(e[i]);
    gpe.push_back(npe[i]);
  }
  if (all.n < 10) { std::cerr << "fewer than 10 events with a deposit" << std::endl; gSystem->Exit(2); }
  const double ly = all.ph / all.e, pey = all.pe / all.e, eps = all.pe / all.ph;
  const double pde_eff = lce > 0 ? eps / lce : NAN;

  double mean = NAN, var = NAN, enf = NAN, r_stat = NAN;
  if (pk.size() >= 10) {
    mean = 0;
    for (double x : pk) mean += x;
    mean /= pk.size();
    var = 0;
    for (double x : pk) var += (x - mean) * (x - mean);
    var /= (pk.size() - 1);
    enf = var / mean;
    r_stat = 100.0 * 2.3548 / std::sqrt(mean);
  }

  detforge::save_table({"light_yield_ph_per_kev", "pe_yield_per_kev", "detection_eff", "lce_project", "pde_eff",
                        "photopeak_events", "photopeak_mean_npe", "excess_noise_factor",
                        "resolution_stat_limit_pct"},
                       {{ly, pey, eps, lce, pde_eff, double(pk.size()), mean, enf, r_stat}}, "light_collection",
                       "Light collection (ROOT)");
  std::vector<std::vector<double>> rows;
  std::vector<std::string> names;
  for (auto& [name, s] : by) {
    names.push_back(name);
    rows.push_back({double(rows.size()), double(s.n), s.ph / s.e, s.pe / s.e, s.pe / s.ph});
  }
  detforge::save_table({"interaction_index", "events", "light_yield_ph_per_kev", "pe_yield_per_kev",
                        "detection_eff"},
                       rows, "light_by_interaction", "Light collection by interaction (index order: see report)");

  gStyle->SetOptStat(0);
  TCanvas c("c", "light", 1200, 450);
  c.Divide(2, 1);
  c.cd(1);
  TGraph g(int(ge.size()), ge.data(), gpe.data());
  g.SetTitle(Form("%.2f p.e./keV, detection eff %.3f;deposited energy [keV];photoelectrons", pey, eps));
  g.SetMarkerStyle(1);
  g.Draw("AP");
  TF1 line("line", "[0]*x", 0, e_src * 1.05);
  line.SetParameter(0, pey);
  line.SetLineColor(kBlack);
  line.Draw("same");
  c.cd(2);
  TH1D h("h", Form("photopeak N_{pe}: ENF %.2f, R_{stat} %.2f %%;photoelectrons;events", enf, r_stat), 40,
         mean - 5 * std::sqrt(var), mean + 5 * std::sqrt(var));
  for (double x : pk) h.Fill(x);
  h.SetLineColor(kAzure + 1);
  h.Draw("hist");
  detforge::save_canvas(&c, "light_collection");

  std::string text;
  char buf[1024];
  std::snprintf(buf, sizeof buf,
                "# Light collection (ROOT)\n\n| quantity | value |\n|---|---|\n| light yield | %.1f photons/keV |\n"
                "| photoelectron yield | %.3f p.e./keV |\n| detection efficiency (LCE × PDE) | %.4f |\n"
                "| effective PDE (project LCE %.3f) | %.4f |\n| photopeak events / mean N_pe | %zu / %.1f |\n"
                "| excess noise factor | %.3f |\n| statistical limit 2.355/√N | %.3f %% |\n\nInteraction index: ",
                ly, pey, eps, lce, pde_eff, pk.size(), mean, enf, r_stat);
  text = buf;
  for (size_t i = 0; i < names.size(); ++i) text += (i ? ", " : "") + std::to_string(i) + " = " + names[i];
  detforge::report(text);
  detforge::progress(1, 1);
  std::printf("ly %.4f pey %.5f eps %.6f enf %.4f rstat %.4f\n", ly, pey, eps, enf, r_stat);
}
