// DetForge Studio analysis helpers for ROOT macros (Cling) and plain C++17.
//
// Inside a Studio analysis job ROOT_INCLUDE_PATH points here, so a macro `analysis.C` can do:
//
//   #include "detforge.h"
//   void analysis() {
//     auto run = detforge::Run::current();          // DETFORGE_RUN_DIR
//     auto spec = run.table("spectrum.csv");         // header + rows
//     TH1D* h = detforge::spectrum_hist(run);        // MCA spectrum as TH1D
//     TTree* t = detforge::events_tree(run);         // numeric columns of events.csv
//     TCanvas c; h->Draw(); detforge::save_canvas(&c, "spectrum");
//     detforge::save_table({"mean_mv"}, {{h->GetMean()}}, "stats");
//     detforge::progress(1, 1);
//   }
//
// Format reference: docs/manual/veri-bicimi.md. Only CSV and the manifest's file list are
// parsed here (no JSON library needed); fit parameters live in report.json.
#pragma once

#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <fstream>
#include <limits>
#include <sstream>
#include <stdexcept>
#include <string>
#include <utility>
#include <vector>

namespace detforge {

inline std::string env_or(const char* name, const std::string& fallback) {
  const char* v = std::getenv(name);
  return (v && *v) ? std::string(v) : fallback;
}

/// Output directory of the current job (results listed, shown and zipped by Studio).
inline std::string out_dir() { return env_or("DETFORGE_OUT_DIR", "detforge_out"); }

/// Splits one CSV line (RFC 4180 quoting).
inline std::vector<std::string> split_csv(const std::string& line) {
  std::vector<std::string> out;
  std::string cur;
  bool quoted = false;
  for (size_t i = 0; i < line.size(); ++i) {
    char c = line[i];
    if (quoted) {
      if (c == '"' && i + 1 < line.size() && line[i + 1] == '"') {
        cur += '"';
        ++i;
      } else if (c == '"') {
        quoted = false;
      } else {
        cur += c;
      }
    } else if (c == '"') {
      quoted = true;
    } else if (c == ',') {
      out.push_back(cur);
      cur.clear();
    } else if (c != '\r') {
      cur += c;
    }
  }
  out.push_back(cur);
  return out;
}

/// Parses a field as double; empty or non-numeric → NaN (the archive writes empty for "no value").
inline double to_number(const std::string& s) {
  if (s.empty()) return std::numeric_limits<double>::quiet_NaN();
  char* end = nullptr;
  double v = std::strtod(s.c_str(), &end);
  return (end && *end == '\0') ? v : std::numeric_limits<double>::quiet_NaN();
}

/// A CSV file held in memory as strings.
struct Table {
  std::vector<std::string> columns;
  std::vector<std::vector<std::string>> rows;

  int index(const std::string& name) const {
    for (size_t i = 0; i < columns.size(); ++i)
      if (columns[i] == name) return static_cast<int>(i);
    return -1;
  }
  size_t size() const { return rows.size(); }

  /// A column as doubles (NaN for empty or non-numeric fields).
  std::vector<double> column(const std::string& name) const {
    int k = index(name);
    if (k < 0) throw std::runtime_error("detforge: no column '" + name + "'");
    std::vector<double> v;
    v.reserve(rows.size());
    for (const auto& r : rows) v.push_back(k < static_cast<int>(r.size()) ? to_number(r[k]) : NAN);
    return v;
  }

  /// True if every non-empty field of the column parses as a number.
  bool numeric(int k) const {
    for (const auto& r : rows) {
      if (k >= static_cast<int>(r.size()) || r[k].empty()) continue;
      if (std::isnan(to_number(r[k]))) return false;
    }
    return true;
  }
};

inline Table read_csv(const std::string& path) {
  std::ifstream in(path);
  if (!in) throw std::runtime_error("detforge: cannot open " + path);
  Table t;
  std::string line;
  if (std::getline(in, line)) t.columns = split_csv(line);
  while (std::getline(in, line)) {
    if (line.empty()) continue;
    t.rows.push_back(split_csv(line));
  }
  return t;
}

/// An archived run directory (runs/<run_id>/).
class Run {
 public:
  explicit Run(std::string dir) : dir_(std::move(dir)) {
    std::ifstream m(dir_ + "/manifest.json");
    if (!m) throw std::runtime_error("detforge: no manifest.json in " + dir_);
    std::stringstream ss;
    ss << m.rdbuf();
    manifest_ = ss.str();
    if (manifest_.find("\"detforge.run/v1\"") == std::string::npos)
      throw std::runtime_error("detforge: unsupported run schema in " + dir_);
  }

  /// The run of the current Studio job.
  static Run current() {
    std::string d = env_or("DETFORGE_RUN_DIR", "");
    if (d.empty()) throw std::runtime_error("detforge: DETFORGE_RUN_DIR is not set");
    return Run(d);
  }

  const std::string& dir() const { return dir_; }
  /// Run id: the directory name (also correct for runs opened besides the job's own run).
  std::string run_id() const {
    std::string d = dir_;
    while (d.size() > 1 && d.back() == '/') d.pop_back();
    return d.substr(d.find_last_of('/') + 1);
  }
  /// Raw manifest JSON text.
  const std::string& manifest() const { return manifest_; }

  /// True if the manifest lists `name`.
  bool has(const std::string& name) const {
    return manifest_.find("\"name\": \"" + name + "\"") != std::string::npos ||
           manifest_.find("\"name\":\"" + name + "\"") != std::string::npos;
  }

  std::string path(const std::string& name) const {
    if (!has(name)) throw std::runtime_error("detforge: '" + name + "' is not part of this run");
    return dir_ + "/" + name;
  }

  Table table(const std::string& name) const { return read_csv(path(name)); }

 private:
  std::string dir_;
  std::string manifest_;
};

/// Reports progress to the Studio job (atomic write).
inline void progress(long done, long total) {
  std::string target = env_or("DETFORGE_PROGRESS", "");
  if (target.empty()) return;
  std::string tmp = target + ".tmp";
  {
    std::ofstream f(tmp);
    f << done << " " << total << "\n";
  }
  std::rename(tmp.c_str(), target.c_str());
}

inline void ensure_out_dir() {
  std::string cmd = "mkdir -p '" + out_dir() + "'";
  if (std::system(cmd.c_str()) != 0) throw std::runtime_error("detforge: cannot create " + out_dir());
}

/// Appends a markdown paragraph to `<out>/report.md` (part of the analysis zip).
inline void report(const std::string& text) {
  ensure_out_dir();
  std::ofstream f(out_dir() + "/report.md", std::ios::app);
  f << text << "\n\n";
}

/// Reads a whole text file.
inline std::string read_text(const std::string& path) {
  std::ifstream in(path);
  std::stringstream ss;
  ss << in.rdbuf();
  return ss.str();
}

/// First number stored under `"key":` at or after `from` in a JSON text; NaN if absent or null.
/// A deliberately small helper (no JSON library under Cling): use `from` to skip to an object,
/// e.g. `json_number(t, "mean_mv", t.find("\"fit\""))`.
inline double json_number(const std::string& text, const std::string& key, size_t from = 0) {
  if (from == std::string::npos) return std::numeric_limits<double>::quiet_NaN();
  size_t k = text.find("\"" + key + "\"", from);
  if (k == std::string::npos) return std::numeric_limits<double>::quiet_NaN();
  size_t colon = text.find(':', k);
  if (colon == std::string::npos) return std::numeric_limits<double>::quiet_NaN();
  const char* p = text.c_str() + colon + 1;
  while (*p == ' ' || *p == '\n' || *p == '\t' || *p == '\r') ++p;
  char* end = nullptr;
  double v = std::strtod(p, &end);
  return end == p ? std::numeric_limits<double>::quiet_NaN() : v;
}

/// First string stored under `"key":` at or after `from` (no escape handling beyond \"); "" if absent.
inline std::string json_string(const std::string& text, const std::string& key, size_t from = 0) {
  if (from == std::string::npos) return "";
  size_t k = text.find("\"" + key + "\"", from);
  if (k == std::string::npos) return "";
  size_t colon = text.find(':', k);
  size_t q = colon == std::string::npos ? colon : text.find_first_not_of(" \t\r\n", colon + 1);
  if (q == std::string::npos || text[q] != '"') return "";
  std::string out;
  for (size_t i = q + 1; i < text.size() && text[i] != '"'; ++i) {
    if (text[i] == '\\' && i + 1 < text.size()) ++i;
    out += text[i];
  }
  return out;
}

/// Writes `<out>/<name>.csv` and registers it in tables.json (shown in the UI).
inline std::string save_table(const std::vector<std::string>& columns,
                              const std::vector<std::vector<double>>& rows, const std::string& name,
                              const std::string& title = "") {
  ensure_out_dir();
  std::string file = name + ".csv";
  std::ofstream f(out_dir() + "/" + file);
  for (size_t i = 0; i < columns.size(); ++i) f << (i ? "," : "") << columns[i];
  f << "\n";
  f.precision(17);
  for (const auto& r : rows) {
    for (size_t i = 0; i < r.size(); ++i) {
      if (i) f << ",";
      if (std::isfinite(r[i])) f << r[i];
    }
    f << "\n";
  }
  // tables.json: rewrite with this entry appended (simple list, no JSON library).
  std::string idx = out_dir() + "/tables.json";
  std::string entries;
  {
    std::ifstream in(idx);
    std::stringstream ss;
    ss << in.rdbuf();
    entries = ss.str();
  }
  std::string entry = "{\"file\": \"" + file + "\", \"title\": \"" + (title.empty() ? name : title) + "\"}";
  size_t close = entries.rfind(']');
  if (close == std::string::npos || entries.find('{') == std::string::npos) {
    entries = "[" + entry + "]\n";
  } else {
    entries = entries.substr(0, close) + ", " + entry + "]\n";
  }
  std::ofstream(idx) << entries;
  return out_dir() + "/" + file;
}

}  // namespace detforge

#if defined(__CLING__) || __has_include("TH1D.h")
#include "TCanvas.h"
#include "TH1D.h"
#include "TTree.h"

namespace detforge {

/// The MCA spectrum (spectrum.csv) as a TH1D with the archive's bin centers.
inline TH1D* spectrum_hist(const Run& run, const char* hname = "detforge_spectrum") {
  Table t = run.table("spectrum.csv");
  std::vector<double> c = t.column("bin_center_mv"), n = t.column("counts");
  if (c.size() < 2) throw std::runtime_error("detforge: spectrum has fewer than 2 bins");
  double w = c[1] - c[0];
  auto* h = new TH1D(hname, ";pulse height [mV];counts", static_cast<int>(c.size()), c.front() - w / 2,
                     c.back() + w / 2);
  for (size_t i = 0; i < c.size(); ++i) h->SetBinContent(static_cast<int>(i) + 1, n[i]);
  h->SetEntries(h->Integral());
  return h;
}

/// Numeric columns of a CSV file as a TTree of doubles (text columns are skipped).
inline TTree* csv_tree(const Run& run, const std::string& file, const char* tname) {
  Table t = run.table(file);
  auto* tree = new TTree(tname, file.c_str());
  std::vector<int> keep;
  for (size_t k = 0; k < t.columns.size(); ++k)
    if (t.numeric(static_cast<int>(k))) keep.push_back(static_cast<int>(k));
  std::vector<double> buf(keep.size());
  for (size_t i = 0; i < keep.size(); ++i)
    tree->Branch(t.columns[keep[i]].c_str(), &buf[i], (t.columns[keep[i]] + "/D").c_str());
  for (const auto& r : t.rows) {
    for (size_t i = 0; i < keep.size(); ++i)
      buf[i] = keep[i] < static_cast<int>(r.size()) ? to_number(r[keep[i]]) : NAN;
    tree->Fill();
  }
  tree->ResetBranchAddresses();
  return tree;
}

/// events.csv as a TTree (edep_kev, n_pe, charge_pc, peak_mv, …).
inline TTree* events_tree(const Run& run) { return csv_tree(run, "events.csv", "events"); }

/// Saves a canvas as PNG and SVG into the output directory.
inline void save_canvas(TCanvas* c, const std::string& name) {
  ensure_out_dir();
  c->SaveAs((out_dir() + "/" + name + ".png").c_str());
  c->SaveAs((out_dir() + "/" + name + ".svg").c_str());
}

}  // namespace detforge
#endif
