// KiCad import/export, manufacturing ZIP bundle (Gerber RS-274X + Excellon + CPL + BOM),
// pre-export DRC warning gate, and unsupported-element report UI for the PCB EDA editor (PE.10).

import { violationText } from "./drc.js";
import { currentPcbLang, pcbT } from "./i18n.js";

function triggerDownload(blob, filename) {
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = filename;
  document.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

function safeFileStem(name) {
  const cleaned = String(name || "detforge_board")
    .replace(/[^A-Za-z0-9._-]+/g, "_")
    .replace(/^[._]+|[._]+$/g, "");
  return (cleaned || "detforge_board").slice(0, 64);
}

export class PcbIoController {
  constructor(host, { getDoc, applyDoc, setTopMessage }) {
    this.host = host;
    this.getDoc = getDoc;
    this.applyDoc = applyDoc;
    this.setTopMessage = setTopMessage;
    this.$ = (id) => host.querySelector(`#${id}`);
    this.lastPreflight = null;
    this.lastImportReport = null;
    this._bind();
  }

  _bind() {
    this.$("pcbEdImportBtn")?.addEventListener("click", () => {
      const inp = this.$("pcbEdImportInput");
      if (inp) {
        inp.value = "";
        inp.click();
      }
    });
    this.$("pcbEdImportInput")?.addEventListener("change", async (e) => {
      const file = e.target.files?.[0];
      if (!file) return;
      try {
        const text = await file.text();
        await this.importText(text, file.name);
      } catch (err) {
        this.setTopMessage(pcbT("ioImportErr", { err: err?.message || String(err) }));
      }
    });

    this.$("pcbEdFabZipBtn")?.addEventListener("click", () => this.quickFabZip());
    this.$("pcbEdExportBtn")?.addEventListener("click", () => this.openExportModal());
    this.$("pcbEdExportClose")?.addEventListener("click", () => this.closeExportModal());
    this.$("pcbEdExportModal")?.addEventListener("click", (e) => {
      if (e.target === this.$("pcbEdExportModal")) this.closeExportModal();
    });
    this.$("pcbEdExportForceDrc")?.addEventListener("change", () => {
      const wrap = this.$("pcbEdExportReasonWrap");
      const checked = Boolean(this.$("pcbEdExportForceDrc")?.checked);
      wrap?.classList.toggle("hidden", !checked);
      if (checked) this.$("pcbEdExportReason")?.focus();
      this._syncExportButtons();
    });
    this.$("pcbEdExportReason")?.addEventListener("input", () => this._syncExportButtons());
    this.$("pcbEdExportReason")?.addEventListener("keydown", (e) => {
      if (e.key !== "Escape") e.stopPropagation();
    });
    this.$("pcbEdExportRefreshDrc")?.addEventListener("click", () => this.runPreflight());

    this.$("pcbEdIoReportClose")?.addEventListener("click", () => this.closeImportReport());
    this.$("pcbEdIoReportModal")?.addEventListener("click", (e) => {
      if (e.target === this.$("pcbEdIoReportModal")) this.closeImportReport();
    });

    this.$("pcbEdExpZip")?.addEventListener("click", () => this.exportZip());
    for (const [btnId, fmt] of [
      ["pcbEdExpKicadPcb", "kicad_pcb"],
      ["pcbEdExpKicadSch", "kicad_sch"],
      ["pcbEdExpKicadSym", "kicad_sym"],
      ["pcbEdExpKicadMod", "kicad_mod"],
      ["pcbEdExpCpl", "cpl_csv"],
      ["pcbEdExpBom", "bom_csv"],
      ["pcbEdExpIpc356", "ipc356"],
    ]) {
      this.$(btnId)?.addEventListener("click", () => this.exportSingle(fmt));
    }
  }

  refreshTexts() {
    if (this.lastPreflight && !this.$("pcbEdExportModal")?.classList.contains("hidden")) {
      this._renderPreflight(this.lastPreflight);
    }
    if (this.lastImportReport && !this.$("pcbEdIoReportModal")?.classList.contains("hidden")) {
      this._renderImportReport(this.lastImportReport);
    }
  }

  async importText(content, filename = "import.kicad_pcb", format = "auto") {
    this.setTopMessage(pcbT("ioImporting", { name: filename }));
    const res = await fetch("/api/pcb-io/import", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ format, filename, content }),
    });
    const data = await res.json();
    if (!res.ok) {
      const msg = data?.error || `HTTP ${res.status}`;
      this.setTopMessage(pcbT("ioImportErr", { err: msg }));
      return { ok: false, error: msg };
    }

    const doc = this.getDoc();
    if (data.format === "kicad_pcb" && data.doc) {
      this.applyDoc(data.doc);
    } else if (data.format === "kicad_mod" && data.footprint && doc?.raw) {
      const next = structuredClone(doc.raw);
      next.footprints = next.footprints || {};
      next.footprints[data.footprint.name] = data.footprint;
      this.applyDoc(next);
    } else if (data.format === "kicad_sch" && data.schematic && doc?.raw) {
      const next = structuredClone(doc.raw);
      next.schematic = data.schematic;
      for (const p of next.parts || []) delete p.sch_id; // links belong to the replaced schematic
      this.applyDoc(next);
    }

    const unsup = Array.isArray(data.unsupported) ? data.unsupported : [];
    const warns = Array.isArray(data.warnings) ? data.warnings : [];
    const summaryText = pcbT("ioImportOk", {
      fmt: data.format,
      ver: data.format_version || "—",
      unsup: unsup.length,
    });
    this.setTopMessage(summaryText);

    this.lastImportReport = {
      filename,
      format: data.format,
      version: data.format_version || "—",
      generator: data.generator || "—",
      unsupported: unsup,
      warnings: warns,
      symbolCount: data.symbol_lib?.symbols?.length ?? null,
      footprintName: data.footprint?.name ?? null,
    };
    if (unsup.length > 0 || warns.length > 0 || data.format !== "kicad_pcb") {
      this._renderImportReport(this.lastImportReport);
      this.$("pcbEdIoReportModal")?.classList.remove("hidden");
    }
    return { ok: true, data };
  }

  closeImportReport() {
    this.$("pcbEdIoReportModal")?.classList.add("hidden");
  }

  _renderImportReport(rep) {
    const body = this.$("pcbEdIoReportBody");
    if (!body) return;
    body.textContent = "";

    const meta = document.createElement("div");
    meta.className = "pcb-ed-io-meta";
    meta.textContent = pcbT("ioReportMeta", {
      file: rep.filename,
      fmt: rep.format,
      ver: rep.version,
    });
    body.appendChild(meta);

    if (rep.footprintName) {
      const fpLine = document.createElement("div");
      fpLine.className = "pcb-ed-io-ok";
      fpLine.textContent = pcbT("ioReportFpAdded", { name: rep.footprintName });
      body.appendChild(fpLine);
    }
    if (rep.symbolCount !== null) {
      const symLine = document.createElement("div");
      symLine.className = "pcb-ed-io-ok";
      symLine.textContent = pcbT("ioReportSymLoaded", { count: rep.symbolCount });
      body.appendChild(symLine);
    }

    const uHead = document.createElement("div");
    uHead.className = "pcb-ed-io-sec-head";
    uHead.textContent = pcbT("ioReportUnsupHead", { count: rep.unsupported.length });
    body.appendChild(uHead);

    if (rep.unsupported.length === 0) {
      const ok = document.createElement("div");
      ok.className = "pcb-ed-io-ok";
      ok.textContent = pcbT("ioReportUnsupNone");
      body.appendChild(ok);
    } else {
      const ul = document.createElement("ul");
      ul.className = "pcb-ed-io-list";
      for (const item of rep.unsupported) {
        const li = document.createElement("li");
        const tagEl = document.createElement("code");
        tagEl.textContent = `${item.tag} (×${item.count})`;
        const ctxEl = document.createElement("span");
        ctxEl.className = "pcb-ed-io-ctx";
        ctxEl.textContent = ` [${item.context}] ${item.sample}`;
        li.appendChild(tagEl);
        li.appendChild(ctxEl);
        ul.appendChild(li);
      }
      body.appendChild(ul);
    }

    if (rep.warnings.length > 0) {
      const wHead = document.createElement("div");
      wHead.className = "pcb-ed-io-sec-head";
      wHead.textContent = pcbT("ioReportWarnHead", { count: rep.warnings.length });
      body.appendChild(wHead);
      const ul = document.createElement("ul");
      ul.className = "pcb-ed-io-list";
      for (const w of rep.warnings) {
        const li = document.createElement("li");
        li.textContent = w;
        ul.appendChild(li);
      }
      body.appendChild(ul);
    }
  }

  async openExportModal(preflightOverride = null) {
    const modal = this.$("pcbEdExportModal");
    if (!modal) return;
    const chk = this.$("pcbEdExportForceDrc");
    if (chk) chk.checked = false;
    const reasonIn = this.$("pcbEdExportReason");
    if (reasonIn) reasonIn.value = "";
    this.$("pcbEdExportReasonWrap")?.classList.add("hidden");
    const status = this.$("pcbEdExportStatus");
    if (status) status.textContent = "";
    modal.classList.remove("hidden");
    if (preflightOverride) {
      this.lastPreflight = preflightOverride;
      this._renderPreflight(preflightOverride);
      this._syncExportButtons();
    } else {
      await this.runPreflight();
    }
  }

  /** One-click manufacturing package ZIP from the top bar. Runs full DRC preflight first;
   *  downloads immediately if full DRC passes, or blocks and opens the dialog requiring rationale. */
  async quickFabZip() {
    const doc = this.getDoc();
    if (!doc?.raw) return;
    const btn = this.$("pcbEdFabZipBtn");
    if (btn) btn.disabled = true;
    this.setTopMessage(pcbT("ioFabZipBuilding"));
    try {
      const preRes = await fetch("/api/pcb-io/preflight", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ doc: doc.raw }),
      });
      const preData = await preRes.json().catch(() => ({}));
      if (!preRes.ok) {
        this.setTopMessage(pcbT("ioDrcErr", { err: preData?.error || `HTTP ${preRes.status}` }));
        return;
      }
      if (preData.has_drc_errors) {
        this.setTopMessage(pcbT("ioFabZipBlocked", { errors: preData.error_count || 0 }));
        await this.openExportModal(preData);
        return;
      }
      const res = await fetch("/api/pcb-io/export-zip", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          doc: doc.raw,
          version: this._selectedVersion(),
          ignore_drc_errors: false,
          include_kicad: true,
        }),
      });
      if (!res.ok) {
        const data = await res.json().catch(() => ({}));
        if (data?.requires_drc_override) {
          const pre = this._preflightFromGate(data);
          this.setTopMessage(pcbT("ioFabZipBlocked", { errors: pre.error_count }));
          await this.openExportModal(pre);
          return;
        }
        this.setTopMessage(pcbT("ioExportErr", { err: data?.error || `HTTP ${res.status}` }));
        return;
      }
      const blob = await res.blob();
      const fname = `${safeFileStem(doc.name)}_fab_package.zip`;
      triggerDownload(blob, fname);
      const missing = preData.fab_unsupported?.length || 0;
      this.setTopMessage(
        missing
          ? pcbT("ioFabZipDoneMissing", { file: fname, count: missing })
          : pcbT("ioFabZipDone", { file: fname })
      );
    } catch (err) {
      this.setTopMessage(pcbT("ioExportErr", { err: err?.message || String(err) }));
    } finally {
      if (btn) btn.disabled = false;
    }
  }

  _preflightFromGate(data) {
    return {
      has_drc_errors: true,
      error_count: data.error_count || 0,
      raw_error_count: data.raw_error_count || data.error_count || 0,
      waived_drc_count: data.waived_drc_count || 0,
      waived_drc_findings: data.waived_drc_findings || [],
      warning_count: data.warning_count || 0,
      drc_warning_tr: data.drc_warning_tr,
      drc_warning_en: data.drc_warning_en,
      easyeda_excluded: data.easyeda_excluded || [],
      fab_unsupported: data.fab_unsupported || [],
      bom_excluded: data.bom_excluded || [],
      cpl_excluded: data.cpl_excluded || [],
      drc: data.drc,
    };
  }

  closeExportModal() {
    this.$("pcbEdExportModal")?.classList.add("hidden");
  }

  /** Close the open dialog, if any. Returns false when there was nothing to close. */
  closeOpen() {
    const open = ["pcbEdExportModal", "pcbEdIoReportModal"].some((id) => this.$(id) && !this.$(id).classList.contains("hidden"));
    this.closeExportModal();
    this.closeImportReport();
    return open;
  }

  async runPreflight() {
    const doc = this.getDoc();
    if (!doc?.raw) return null;
    const box = this.$("pcbEdExportDrcBox");
    if (box) {
      box.className = "pcb-ed-io-drc";
      box.textContent = pcbT("ioDrcChecking");
    }
    this.lastPreflight = null;
    this._syncExportButtons();

    try {
      const res = await fetch("/api/pcb-io/preflight", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ doc: doc.raw }),
      });
      const data = await res.json();
      if (!res.ok) throw new Error(data?.error || `HTTP ${res.status}`);
      this.lastPreflight = data;
      this._renderPreflight(data);
      this._syncExportButtons();
      return data;
    } catch (err) {
      if (box) {
        box.className = "pcb-ed-io-drc warn";
        box.textContent = pcbT("ioDrcErr", { err: err?.message || String(err) });
      }
      return null;
    }
  }

  _renderPreflight(pre) {
    const box = this.$("pcbEdExportDrcBox");
    const forceWrap = this.$("pcbEdExportForceWrap");
    const eeBox = this.$("pcbEdExportEasyedaNote");
    if (!box) return;

    box.textContent = "";
    const lang = currentPcbLang();
    if (pre.has_drc_errors) {
      box.className = "pcb-ed-io-drc error";
      const title = document.createElement("div");
      title.className = "pcb-ed-io-drc-title";
      title.textContent =
        (lang === "tr" ? pre.drc_warning_tr : pre.drc_warning_en) ||
        pcbT("ioDrcFailSummary", { errors: pre.error_count, warnings: pre.warning_count });
      box.appendChild(title);

      const viols = (pre.drc?.violations || []).slice(0, 5);
      if (viols.length > 0) {
        const ul = document.createElement("ul");
        ul.className = "pcb-ed-io-list";
        for (const v of viols) {
          const li = document.createElement("li");
          li.textContent = `[${v.code}] ${violationText(v)}`;
          ul.appendChild(li);
        }
        box.appendChild(ul);
      }
      forceWrap?.classList.remove("hidden");
      const checked = Boolean(this.$("pcbEdExportForceDrc")?.checked);
      this.$("pcbEdExportReasonWrap")?.classList.toggle("hidden", !checked);
    } else {
      box.className = "pcb-ed-io-drc ok";
      box.textContent = pcbT("ioDrcPassSummary", { warnings: pre.warning_count || 0 });
      forceWrap?.classList.add("hidden");
      this.$("pcbEdExportReasonWrap")?.classList.add("hidden");
    }
    if ((pre.waived_drc_count || 0) > 0) {
      const wn = document.createElement("div");
      wn.className = "pcb-ed-io-note";
      wn.textContent = pcbT("ioDrcWaivedNote", { count: pre.waived_drc_count });
      box.appendChild(wn);
    }
    this._renderFabNotes(box, pre);

    if (eeBox) {
      const ee = Array.isArray(pre.easyeda_excluded) ? pre.easyeda_excluded : [];
      if (ee.length > 0) {
        eeBox.textContent = pcbT("ioEasyedaNote", { parts: ee.join(", ") });
        eeBox.classList.remove("hidden");
      } else {
        eeBox.textContent = "";
        eeBox.classList.add("hidden");
      }
    }
  }

  // What the fabrication files leave out: undrawable elements and parts excluded by attribute
  _renderFabNotes(box, pre) {
    const line = (text) => {
      const div = document.createElement("div");
      div.className = "pcb-ed-io-note";
      div.textContent = text;
      box.appendChild(div);
    };
    const missing = pre.fab_unsupported || [];
    if (missing.length > 0) {
      line(pcbT("ioFabMissing", { count: missing.reduce((n, m) => n + m.count, 0) }));
      const ul = document.createElement("ul");
      ul.className = "pcb-ed-io-list";
      for (const m of missing) {
        const li = document.createElement("li");
        li.textContent = `${m.tag} [${m.context}] ×${m.count}: ${m.sample}`;
        ul.appendChild(li);
      }
      box.appendChild(ul);
    }
    if (pre.bom_excluded?.length) line(pcbT("ioBomExcluded", { parts: pre.bom_excluded.join(", ") }));
    if (pre.cpl_excluded?.length) line(pcbT("ioCplExcluded", { parts: pre.cpl_excluded.join(", ") }));
  }

  _overrideReason() {
    return (this.$("pcbEdExportReason")?.value || "").trim();
  }

  _syncExportButtons() {
    const hasErr = Boolean(this.lastPreflight?.has_drc_errors);
    const forced = Boolean(this.$("pcbEdExportForceDrc")?.checked);
    const hasReason = this._overrideReason().length > 0;
    const lockFab = hasErr && !(forced && hasReason);
    for (const id of [
      "pcbEdExpZip",
      "pcbEdExpKicadPcb",
      "pcbEdExpCpl",
      "pcbEdExpBom",
      "pcbEdExpIpc356",
    ]) {
      const btn = this.$(id);
      if (btn) btn.disabled = lockFab;
    }
    const fpCount = Object.keys(this.getDoc()?.raw?.footprints || {}).length;
    const modBtn = this.$("pcbEdExpKicadMod");
    if (modBtn) modBtn.disabled = fpCount === 0;
  }

  _selectedVersion() {
    return this.$("pcbEdExportVer")?.value || "kicad8";
  }

  _ignoreDrcErrors() {
    return Boolean(this.$("pcbEdExportForceDrc")?.checked);
  }

  async exportSingle(format) {
    const doc = this.getDoc();
    if (!doc?.raw) return;
    const status = this.$("pcbEdExportStatus");
    const ignore = this._ignoreDrcErrors();
    const reason = this._overrideReason();
    if (this.lastPreflight?.has_drc_errors && ignore && !reason) {
      if (status) status.textContent = pcbT("ioOverrideReasonReq");
      return;
    }
    if (status) status.textContent = pcbT("ioExporting");

    const res = await fetch("/api/pcb-io/export", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        format,
        version: this._selectedVersion(),
        doc: doc.raw,
        ignore_drc_errors: ignore,
        drc_override_reason: reason || null,
      }),
    });
    const data = await res.json();
    if (!res.ok) {
      if (data?.requires_drc_override) {
        this.lastPreflight = this._preflightFromGate(data);
        this._renderPreflight(this.lastPreflight);
        this._syncExportButtons();
      }
      if (status) status.textContent = pcbT("ioExportErr", { err: data?.error || `HTTP ${res.status}` });
      return;
    }

    const content = typeof data.content === "string" ? data.content : JSON.stringify(data.gerber, null, 2);
    const mime = format.endsWith("_csv") ? "text/csv;charset=utf-8" : "text/plain;charset=utf-8";
    triggerDownload(new Blob([content], { type: mime }), data.filename || `export_${format}.txt`);
    const shared = data.shared_board_drc;
    const notice = shared ? ` ${currentPcbLang() === "tr" ? shared.notice_tr : shared.notice_en}` : "";
    if (status) status.textContent = pcbT("ioExportDone", { file: data.filename }) + notice;
  }

  async exportZip() {
    const doc = this.getDoc();
    if (!doc?.raw) return;
    const status = this.$("pcbEdExportStatus");
    const ignore = this._ignoreDrcErrors();
    const reason = this._overrideReason();
    if (this.lastPreflight?.has_drc_errors && ignore && !reason) {
      if (status) status.textContent = pcbT("ioOverrideReasonReq");
      return;
    }
    if (status) status.textContent = pcbT("ioExporting");

    const res = await fetch("/api/pcb-io/export-zip", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        doc: doc.raw,
        version: this._selectedVersion(),
        ignore_drc_errors: ignore,
        drc_override_reason: reason || null,
        include_kicad: true,
      }),
    });
    if (!res.ok) {
      const data = await res.json().catch(() => ({}));
      if (data?.requires_drc_override) {
        this.lastPreflight = this._preflightFromGate(data);
        this._renderPreflight(this.lastPreflight);
        this._syncExportButtons();
      }
      if (status) status.textContent = pcbT("ioExportErr", { err: data?.error || `HTTP ${res.status}` });
      return;
    }

    const blob = await res.blob();
    const fname = `${safeFileStem(doc.name)}_fab_package.zip`;
    triggerDownload(blob, fname);
    if (status) status.textContent = pcbT("ioExportDone", { file: fname });
  }
}
