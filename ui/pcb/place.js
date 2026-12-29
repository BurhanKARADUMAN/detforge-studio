// From the component panel (parts.js) to the board: the document part of a library part and the BOM
// of a document. The BOM is always derived from the placed parts, so undo, delete and copy keep it
// right and it is saved with the document.

import { emptyItems } from "./edit.js";

const text = (v) => (v === null || v === undefined ? "" : String(v).trim());

/** Designator prefix from the symbol (`U?` -> `U`). A source without one gets the neutral `U`. */
export function refdesPrefix(reference) {
  const stem = text(reference).replace(/[?*\d]+$/, "");
  return /^[A-Za-z][A-Za-z_]{0,7}$/.test(stem) ? stem : "U";
}

/**
 * Clip for `PcbTools.startPlacing`: one part with its footprint body, value, MPN, datasheet and
 * origin. Fields the source does not have are left out.
 */
export function clipFromLibraryPart(p) {
  const ref = text(p.footprint.name) || p.local_id;
  const library = { id: p.local_id, provider: p.provider };
  const more = {
    source_id: p.source_id, license: p.license, manufacturer: p.manufacturer, package: p.package, lcsc: p.bom.lcsc,
  };
  for (const [k, v] of Object.entries(more)) if (text(v)) library[k] = text(v);
  if (p.mismatch_accepted) library.mismatch_accepted = true;
  const part = {
    id: "", refdes: refdesPrefix(p.symbol?.reference), value: text(p.value), mpn: text(p.mpn), footprint_ref: ref,
    x: 0, y: 0, rot: 0, side: "top", locked: false, pad_nets: {}, library,
  };
  if (text(p.datasheet)) part.datasheet = text(p.datasheet);
  if (p.model3d?.downloaded_bytes) part.model3d = `library/user_parts/${p.local_id}/model.${p.model3d.format}`;
  const body = { ...p.footprint.doc_body, source: { provider: p.provider, license: text(p.license) } };
  return { items: { ...emptyItems(), parts: [part] }, footprints: { [ref]: body } };
}

/** BOM rows of a document: equal parts share a row, `refs` lists their designators. */
export function bomFromDoc(raw) {
  const rows = new Map();
  for (const p of raw?.parts || []) {
    const lib = p.library || {};
    const key = JSON.stringify([lib.id || "", p.value || "", p.mpn || "", p.footprint_ref]);
    const row = rows.get(key) || {
      key, qty: 0, refs: [], value: p.value, mpn: p.mpn, manufacturer: lib.manufacturer,
      package: lib.package || p.footprint_ref, lcsc: lib.lcsc, source: lib.provider, library_id: lib.id, datasheet: p.datasheet,
    };
    row.qty += 1;
    row.refs.push(p.refdes);
    rows.set(key, row);
  }
  const order = new Intl.Collator("en", { numeric: true }).compare;
  for (const r of rows.values()) r.refs.sort(order);
  return [...rows.values()].sort((a, b) => order(a.refs[0], b.refs[0]));
}

/** True when the document carries footprints whose source does not allow passing them on. */
export function hasPersonalUseParts(raw) {
  return Object.values(raw?.footprints || {}).some((f) => f.source?.provider === "easyeda");
}
