// Photopeak Gaussian fit and energy resolution (FWHM) — ROOT version.
//
// Input : spectrum.csv (locates the peak), events.csv (peak_mv, histogrammed with
//         BINS_PER_SIGMA bins per sigma for the fit), report.json. Model: gaus + pol1
//         background, Poisson likelihood fit (option "L") inside mu +/- WINDOW_SIGMA * sigma,
//         three passes (rebinned around the current estimate each time).
// Output: photopeak_fit.csv, photopeak.png/svg, report.md.
#include "detforge.h"

#include <TF1.h>
#include <TStyle.h>

#include <cmath>
#include <cstdio>
#include <iostream>
#include <vector>

namespace {
const double WINDOW_SIGMA = 2.5;       // fit window half-width in sigma
const double MIN_PEAK_FRACTION = 0.2;  // candidate must reach this fraction of the tallest bin
const double BINS_PER_SIGMA = 4.0;     // fit histogram resolution
const double FWHM_FACTOR = 2.0 * std::sqrt(2.0 * std::log(2.0));
}  // namespace

void analysis() {
  auto run = detforge::Run::current();
  TH1D* h = detforge::spectrum_hist(run);
  const int n = h->GetNbinsX();
  const double bw = h->GetBinWidth(1);  // coarse MCA bin width (peak search only)

  // Highest-energy local maximum of the 3-bin smoothed spectrum.
  std::vector<double> ys(n + 2, 0.0);
  double ymax = 0;
  for (int i = 1; i <= n; ++i) {
    double s = h->GetBinContent(i);
    int k = 1;
    if (i > 1) { s += h->GetBinContent(i - 1); ++k; }
    if (i < n) { s += h->GetBinContent(i + 1); ++k; }
    ys[i] = s / k;
    ymax = std::max(ymax, ys[i]);
  }
  int peak = -1;
  for (int i = 2; i < n; ++i)
    if (ys[i] >= ys[i - 1] && ys[i] >= ys[i + 1] && ys[i] >= MIN_PEAK_FRACTION * ymax) peak = i;
  if (peak < 0) { std::cerr << "no photopeak candidate found" << std::endl; gSystem->Exit(2); }
  int lo = peak, hi = peak;
  while (lo > 1 && ys[lo] > ys[peak] / 2) --lo;
  while (hi < n && ys[hi] > ys[peak] / 2) ++hi;
  double mu = h->GetBinCenter(peak);
  double sigma = std::max((h->GetBinCenter(hi) - h->GetBinCenter(lo)) / FWHM_FACTOR, bw);

  const std::vector<double> peaks = run.table("events.csv").column("peak_mv");
  TF1 f("photopeak", "gaus(0) + pol1(3)", mu - WINDOW_SIGMA * sigma, mu + WINDOW_SIGMA * sigma);
  TH1D* hf = nullptr;
  double width = 0;
  for (int pass = 0; pass < 3; ++pass) {
    width = sigma / BINS_PER_SIGMA;
    const int nb = int(std::lround(12.0 * BINS_PER_SIGMA));
    delete hf;
    hf = new TH1D(Form("fine%d", pass), "", nb, mu - 6 * sigma, mu - 6 * sigma + nb * width);
    for (double v : peaks)
      if (!std::isnan(v)) hf->Fill(v);
    if (pass == 0) f.SetParameters(hf->GetMaximum(), mu, sigma, 0.0, 0.0);
    f.SetRange(mu - WINDOW_SIGMA * sigma, mu + WINDOW_SIGMA * sigma);
    hf->Fit(&f, "RLQ0");
    mu = f.GetParameter(1);
    sigma = std::fabs(f.GetParameter(2));
  }
  const double mu_err = f.GetParError(1), sigma_err = f.GetParError(2);
  const double fwhm = FWHM_FACTOR * sigma, fwhm_err = FWHM_FACTOR * sigma_err;
  const double res = 100.0 * fwhm / mu;
  const double res_err = res * std::hypot(sigma_err / sigma, mu_err / mu);
  const double chi2 = f.GetChisquare();
  const int ndf = f.GetNDF();

  detforge::save_table({"mean_mv", "mean_err", "sigma_mv", "sigma_err", "fwhm_mv", "fwhm_err",
                        "resolution_pct", "resolution_err", "chi2", "ndf"},
                       {{mu, mu_err, sigma, sigma_err, fwhm, fwhm_err, res, res_err, chi2, double(ndf)}},
                       "photopeak_fit", "Photopeak fit (ROOT)");

  gStyle->SetOptStat(0);
  TCanvas c("c", "photopeak", 800, 550);
  hf->SetLineColor(kGray + 2);
  hf->SetTitle(Form("photopeak: FWHM %.1f mV, R = %.2f %%;pulse height [mV];counts / %.2f mV", fwhm, res, width));
  hf->Draw("hist");
  f.SetLineColor(kRed + 1);
  f.SetLineWidth(2);
  f.Draw("same");
  detforge::save_canvas(&c, "photopeak");

  std::string rep = detforge::read_text(run.path("report.json"));
  size_t fit_pos = rep.find("\"fit\"");
  double eng_res = detforge::json_number(rep, "resolution_pct", fit_pos);
  char buf[1024];
  std::snprintf(buf, sizeof buf,
                "# Photopeak fit (ROOT)\n\n| quantity | value |\n|---|---|\n"
                "| mean | %.3f ± %.3f mV |\n| sigma | %.3f ± %.3f mV |\n| FWHM | %.3f ± %.3f mV |\n"
                "| resolution | %.3f ± %.3f %% |\n| chi2 / ndf | %.1f / %d |",
                mu, mu_err, sigma, sigma_err, fwhm, fwhm_err, res, res_err, chi2, ndf);
  std::string text = buf;
  if (!std::isnan(eng_res)) {
    std::snprintf(buf, sizeof buf, "\n\nEngine fit: R = %.3f %% (difference %+.3f points).", eng_res, res - eng_res);
    text += buf;
  }
  detforge::report(text);
  detforge::progress(1, 1);
  std::printf("mean %.4f mV  FWHM %.4f mV  R %.4f %%  chi2/ndf %.1f/%d\n", mu, fwhm, res, chi2, ndf);
}
