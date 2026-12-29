// Interactive editing tools: move, drag with attached tracks, rotate, flip, delete, box and multi
// selection, copy, align, lock, place from library, text, board edge editing and the ruler.
// Every change goes through `PcbDocument.commit`, so all of them can be undone.

import { copperIssues } from "./checks.js";
import { buildRatsnest, EDA_THEME, PcbDocument } from "./doc.js";
import { drawLiveViolations, liveCheckFragment } from "./drc.js";
import {
  alignEntities, appendItems, copyItems, countItems, emptyItems, expandAlongCopper, followingTracks,
  idAllocator, instantiate, itemUids, KINDS, moveOutlineEdge, moveOutlineVertex, moveTrack, normDeg,
  outlineIsValid, outlinePoints, pickItems, polyBox, removeItems, removeOutlineVertex, replaceItems,
  rigid, splitOutlineEdge, trackLength, transformItems,
} from "./edit.js";
import { pcbT } from "./i18n.js";
import { PcbDiffPairTool, PcbLengthTuneTool } from "./adv_route.js";
import { PcbRouter, TrackDragSession } from "./route.js";
import { PcbZoneTool } from "./zone.js";

const FONT = "600 11px ui-monospace, Consolas, monospace";

function anchorOf(items) {
  const at = items.parts[0] || items.vias[0] || items.texts[0];
  if (at) return [at.x, at.y];
  return items.tracks[0]?.a || items.zones[0]?.poly[0] || items.dims[0]?.a || [0, 0];
}

/** Points that describe where the items are, for the centre of a group. */
function originsOf(items) {
  return [
    ...[...items.parts, ...items.vias, ...items.texts].map((i) => [i.x, i.y]),
    ...[...items.tracks, ...items.dims].flatMap((k) => [k.a, k.b]),
    ...items.zones.flatMap((z) => z.poly),
  ];
}

function segmentMeetsBox(a, b, [x0, y0, x1, y1]) {
  let t0 = 0;
  let t1 = 1;
  for (const [p, d, lo, hi] of [[a[0], b[0] - a[0], x0, x1], [a[1], b[1] - a[1], y0, y1]]) {
    if (Math.abs(d) < 1e-12) {
      if (p < lo || p > hi) return false;
      continue;
    }
    const [u, v] = [(lo - p) / d, (hi - p) / d];
    t0 = Math.max(t0, Math.min(u, v));
    t1 = Math.min(t1, Math.max(u, v));
  }
  return t0 <= t1;
}

/**
 * Items following the pointer. `drag` keeps connected tracks attached; `isNew` items are not in
 * the document yet. The document itself changes only on commit.
 */
class MoveSession {
  constructor(tools, { items, label, drag = false, isNew = false, footprints = null, start = null, byPointer = false, next = null }) {
    this.tools = tools;
    this.doc = tools.doc;
    this.view = tools.view;
    Object.assign(this, { items, label, isNew, footprints, byPointer, next });
    this.anchor = anchorOf(items);
    this.pivot = tools.pivotOf(items);
    this.start = isNew ? this.anchor : start;
    this.op = { theta: 0, flip: false, dx: 0, dy: 0 };
    this.dirty = true;
    this.liveViolations = [];

    // While dragging, tracks are handled by their ends and the other items as rigid bodies
    this.follow = drag ? followingTracks(this.doc, items) : [];
    this.bodies = drag ? { ...items, tracks: [] } : items;

    const { raw } = this.doc;
    this.fragBase = {
      board: { stackup: raw.board?.stackup },
      footprints: footprints ? { ...raw.footprints, ...footprints } : raw.footprints,
    };
    const hide = new Set(isNew ? [] : itemUids(items));
    const nets = new Set();
    for (const p of items.parts) for (const n of Object.values(p.pad_nets || {})) nets.add(n);
    for (const k of [...items.tracks, ...items.vias, ...items.zones]) nets.add(k.net);
    for (const f of this.follow) {
      hide.add(`track:${f.track.id}`);
      nets.add(f.track.net);
    }
    nets.delete("");
    nets.delete(undefined);
    this.nets = nets;
    this.view.beginGhost(hide, nets);

    const still = (e) => nets.has(e.net) && !this.view.isHidden(e);
    this.still = {
      pads: this.doc.pads.filter(still),
      tracks: this.doc.tracks.filter(still),
      vias: this.doc.vias.filter(still),
      zones: this.doc.zones.filter(still),
    };
    const c = this.view.cursorWorld;
    if (c.inside || byPointer) this.track([c.rawX, c.rawY]);
    this.hud();
  }

  track(world) {
    if (!this.start) this.start = world;
    const { view, anchor, start } = this;
    // An item off the grid is not pulled onto it before the pointer has moved
    const still = !this.isNew && Math.hypot(world[0] - start[0], world[1] - start[1]) * view.cam.pxPerMm < 2;
    this.op.dx = still ? 0 : view.snapCoord(anchor[0] + world[0] - start[0]) - anchor[0];
    this.op.dy = still ? 0 : view.snapCoord(anchor[1] + world[1] - start[1]) - anchor[1];
    this.touch();
  }

  rotate() {
    this.op.theta = normDeg(this.op.theta + 90);
    this.touch();
  }

  flip() {
    // Mirroring after a rotation by theta equals rotating by -theta after the mirroring
    this.op.theta = normDeg(-this.op.theta);
    this.op.flip = !this.op.flip;
    this.touch();
  }

  touch() {
    this.dirty = true;
    this.view.requestRender();
    this.hud();
  }

  hud() {
    const { fmt } = this.tools;
    const liveWarn = this.liveViolations?.length
      ? ` · ⚠ ${pcbT("drcLiveCount", { n: this.liveViolations.length, first: this.liveViolations[0].label })}`
      : "";
    this.tools.ui.setHud(`${this.label} · dX ${fmt(this.op.dx)} · dY ${fmt(this.op.dy)}`
      + `${this.op.theta ? ` · ${this.op.theta}°` : ""}${liveWarn} — ${pcbT(this.byPointer ? "hudDrag" : "hudMove")}`);
  }

  /** Items at their current place: rigid bodies plus attached tracks. */
  placed() {
    const t = rigid(this.pivot, this.op);
    const cu = this.doc.copperLayers;
    const out = transformItems(this.bodies, t, cu);
    if (this.follow.length) out.tracks = this.follow.map((f) => moveTrack(f.track, t, f.a, f.b));
    return out;
  }

  refresh() {
    if (!this.dirty) return;
    this.dirty = false;
    const frag = new PcbDocument().loadFragment({ ...this.fragBase, ...this.placed() });

    const netMap = new Map();
    for (const name of this.nets) netMap.set(name, { name, pads: [] });
    for (const p of [...this.still.pads, ...frag.pads]) netMap.get(p.net)?.pads.push(p);
    const airwires = buildRatsnest(
      netMap,
      [...this.still.tracks, ...frag.tracks],
      [...this.still.vias, ...frag.vias],
      [...this.still.zones, ...frag.zones],
      this.doc.copperLayers,
    );
    this.liveViolations = liveCheckFragment(this.doc, frag, this.view.hidden?.uids, {
      componentClearanceMm: this.tools.drc?.componentClearanceMm ?? 0.5,
    });
    this.view.setGhost(frag, airwires);
    this.hud();
  }

  draw(ctx) {
    drawLiveViolations(ctx, this.view, this.liveViolations);
  }

  commit() {
    const { doc } = this;
    const placed = this.placed();
    if (this.isNew) {
      doc.commit(this.label, appendItems(doc.raw, placed, this.footprints), itemUids(placed), []);
      return true;
    }
    const { theta, flip, dx, dy } = this.op;
    if (!theta && !flip && !dx && !dy) return false;
    const known = new Set(doc.raw.tracks.map((k) => k.id));
    const pieces = { ...emptyItems(), tracks: placed.tracks.filter((k) => !known.has(k.id)) };
    const gone = { ...emptyItems(), tracks: placed.tracks.filter((k) => trackLength(k) < 1e-6) };
    const after = appendItems(replaceItems(doc.raw, placed), pieces);
    doc.commit(this.label, removeItems(after, gone), itemUids(this.items));
    return true;
  }
}

export class PcbTools {
  /** `ui`: `setHud(text)`, `message(text)`, `openText({ x, y, item })`, `closeForms()`, `openParts()`. */
  constructor(doc, view, ui) {
    this.doc = doc;
    this.view = view;
    this.ui = ui;
    this.clipboard = null;
    this.drc = null;
    this.router = new PcbRouter(doc, view, ui);
    this.diffPair = new PcbDiffPairTool(doc, view, ui, this.router);
    this.tuneTool = new PcbLengthTuneTool(doc, view, ui, this.router);
    this.zoneTool = new PcbZoneTool(doc, view, ui);
    this.reset();
    view.controller = this;
  }

  fmt = (mm) => (this.view.unit === "mil" ? `${((mm * 1000) / 25.4).toFixed(1)} mil` : `${mm.toFixed(2)} mm`);

  /** Forget unfinished gestures (a new document was loaded). */
  reset() {
    this.session = null;
    this.box = null;
    this.ruler = this.view.tool === "measure" ? {} : null;
    this.edge = this.view.tool === "edge" ? {} : null;
    this.router?.reset();
    this.diffPair?.reset();
    this.tuneTool?.reset();
    this.zoneTool?.reset();
    this.ui.closeForms();
    this.toolHud();
  }

  get cursor() {
    return [this.view.cursorWorld.rawX, this.view.cursorWorld.rawY];
  }

  // --- Unfinished gestures ---------------------------------------------------------------------

  cancelSession() {
    if (!this.session) return false;
    this.session = null;
    this.toolHud();
    this.view.refreshDocument();
    return true;
  }

  commitSession() {
    const s = this.session;
    const res = s.commit();
    if (res === "blocked") {
      if (s.byPointer) this.cancelSession();
      else this.view.requestRender();
      return;
    }
    this.session = null;
    this.ui.setHud("");
    if (!res) this.view.refreshDocument();
    else if (s.next) s.next();
  }

  /** Esc: undo the innermost unfinished step. Returns false when there was nothing to cancel. */
  escape() {
    if (this.router?.cancel()) return true;
    if (this.diffPair?.cancel()) return true;
    if (this.tuneTool?.cancel()) return true;
    if (this.zoneTool?.cancel()) return true;
    if (this.cancelSession()) return true;
    const open = this.ui.closeForms();
    const busy = this.box || this.ruler?.a || this.edge?.preview || this.edge?.vertex >= 0;
    this.box = null;
    if (this.ruler) this.ruler = {};
    if (this.edge) this.edge = {};
    this.toolHud();
    this.view.requestRender();
    return Boolean(open || busy);
  }

  toolChanged(tool) {
    this.router?.cancel();
    this.diffPair?.cancel();
    this.tuneTool?.cancel();
    this.zoneTool?.cancel();
    this.cancelSession();
    this.box = null;
    this.ruler = tool === "measure" ? {} : null;
    this.edge = tool === "edge" ? {} : null;
    this.ui.closeForms();
    this.toolHud(tool);
  }

  toolHud(tool = this.view.tool) {
    if (tool === "route") {
      this.router?._refreshHud(true);
      return;
    }
    if (tool === "diffpair") {
      this.diffPair?.refreshHud(true);
      return;
    }
    if (tool === "tune") {
      this.tuneTool?.refreshHud(true);
      return;
    }
    if (tool === "zone") {
      this.zoneTool?.refreshHud();
      return;
    }
    const key = { measure: "hudMeasure", edge: "hudEdge", text: "hudText" }[tool];
    let text = key ? pcbT(key) : "";
    if (tool === "edge" && this.doc.raw) {
      const b = polyBox(outlinePoints(this.edge?.preview || this.doc.raw.board.outline));
      text = `${this.fmt(b[2] - b[0])} × ${this.fmt(b[3] - b[1])} — ${text}`;
    }
    if (tool === "measure" && this.ruler?.a) text = this.rulerText() || text;
    this.ui.setHud(text);
  }

  // --- Commands on the selection ---------------------------------------------------------------

  /** Items of the selection; says so when locked parts were left out or nothing is selected. */
  take(opts) {
    const { items, locked } = pickItems(this.doc.raw, this.view.selection, opts);
    if (locked) this.ui.message(pcbT("msgLocked", { n: locked }));
    else if (!countItems(items)) this.ui.message(pcbT("msgNothing"));
    return countItems(items) ? items : null;
  }

  pivotOf(items) {
    const single = countItems(items) === 1 && !items.tracks.length && !items.zones.length;
    if (single) return anchorOf(items);
    const b = polyBox(originsOf(items));
    return [this.view.snapCoord(0.5 * (b[0] + b[2])), this.view.snapCoord(0.5 * (b[1] + b[3]))];
  }

  startMove({ drag = false, byPointer = false, start = null } = {}) {
    if (this.session || this.router?.isRouting) return;
    const items = this.take();
    if (!items) return;
    const at = this.view.cursorWorld.inside ? this.cursor : null;
    const tracksOnly =
      drag &&
      items.tracks.length > 0 &&
      !items.parts.length &&
      !items.vias.length &&
      !items.zones.length &&
      !items.texts.length &&
      !items.dims.length;
    if (tracksOnly) {
      this.session = new TrackDragSession(this, this.router, {
        tracks: items.tracks,
        start: start || at,
        byPointer,
      });
      return;
    }
    const session = new MoveSession(this, {
      items, drag, byPointer, start: start || at, label: pcbT(drag ? "cmdDrag" : "cmdMove"),
    });
    if (drag && !countItems(session.bodies) && !session.follow.some((f) => f.a || f.b)) {
      this.session = session;
      this.cancelSession();
      this.ui.message(pcbT("msgPinned"));
      return;
    }
    this.session = session;
  }

  transformSelection(label, op) {
    const items = this.take();
    if (!items) return;
    const t = rigid(this.pivotOf(items), op);
    this.doc.commit(label, replaceItems(this.doc.raw, transformItems(items, t, this.doc.copperLayers)), itemUids(items));
  }

  rotate() {
    if (this.session) this.session.rotate();
    else this.transformSelection(pcbT("cmdRotate"), { theta: 90 });
  }

  flip() {
    if (this.session) this.session.flip();
    else this.transformSelection(pcbT("cmdFlip"), { flip: true });
  }

  remove() {
    if (this.session) return;
    if (this.edge) {
      this.removeVertex();
      return;
    }
    if (this.zoneTool?.tryRemoveVertex()) return;
    const sel = this.view.selection;
    if (sel.length && sel.every((e) => e.entityType === "pad")) {
      // A pad is part of its footprint: select the part, and delete only when asked again
      this.view.setSelection([...new Set(sel.map((e) => this.doc.find(`part:${e.partId}`)))]);
      this.ui.message(pcbT("msgPadDelete"));
      return;
    }
    const items = this.take();
    if (items) this.doc.commit(pcbT("cmdDelete"), removeItems(this.doc.raw, items), [], itemUids(items));
  }

  toggleLock() {
    if (this.session) return;
    const { parts } = pickItems(this.doc.raw, this.view.selection, { skipLocked: false }).items;
    if (!parts.length) {
      this.ui.message(pcbT("msgNoPart"));
      return;
    }
    const locked = parts.some((p) => !p.locked);
    const items = { ...emptyItems(), parts: parts.map((p) => ({ ...p, locked })) };
    this.doc.commit(pcbT(locked ? "cmdLock" : "cmdUnlock"), replaceItems(this.doc.raw, items), itemUids(items));
  }

  align(mode) {
    if (this.session) return;
    const sel = this.view.selection.map((e) => (e.entityType === "pad" ? this.doc.find(`part:${e.partId}`) : e));
    const after = alignEntities(this.doc.raw, sel, mode);
    if (after) this.doc.commit(pcbT("cmdAlign"), after, sel.map((e) => e.uid));
    else this.ui.message(pcbT("msgAlignNone"));
  }

  copy() {
    const items = this.session ? null : this.take({ skipLocked: false });
    if (!items) return false;
    this.clipboard = copyItems(this.doc.raw, items);
    this.ui.message(pcbT("msgCopied", { n: countItems(items) }));
    return true;
  }

  paste() {
    if (!this.clipboard) this.ui.message(pcbT("msgClipEmpty"));
    else this.startPlacing(this.clipboard, pcbT("cmdPaste"));
  }

  duplicate() {
    if (this.copy()) this.paste();
  }

  startPlacing(clip, label, next = null) {
    this.cancelSession();
    if (!["select", "pan"].includes(this.view.tool)) this.view.setTool("select");
    const { items, footprints, skipped } = instantiate(this.doc.raw, clip, this.doc.copperLayers);
    if (skipped) this.ui.message(pcbT("msgSkippedLayer", { n: skipped }));
    if (!countItems(items)) return;
    this.view.setSelection([]);
    this.session = new MoveSession(this, { items, footprints, isNew: true, label, next });
  }

  /** Place parts with this footprint, one per click, until Esc. */
  placeFootprint(ref, body, { prefix, value }) {
    const part = {
      id: "", refdes: prefix, value, footprint_ref: ref, x: 0, y: 0, rot: 0, side: "top", locked: false, pad_nets: {},
    };
    this.placeClip({ items: { ...emptyItems(), parts: [part] }, footprints: { [ref]: body } });
  }

  /** Load a clip on the pointer; every click places a copy, until Esc. */
  placeClip(clip) {
    const again = () => this.startPlacing(clip, pcbT("cmdPlace"), again);
    again();
  }

  selectAll() {
    const { parts, tracks, vias, zones, texts } = this.doc;
    this.view.setSelection([...zones, ...tracks, ...vias, ...texts, ...parts]);
  }

  expandSelection() {
    const sel = this.view.selection;
    const more = expandAlongCopper(this.doc, sel);
    if (more.length) this.view.setSelection([...sel, ...more]);
    else this.ui.message(pcbT("msgNoCopper"));
  }

  undo() {
    if (this.router?.isRouting) this.router.stepBack();
    else if (this.diffPair?.isRouting) this.diffPair.stepBack();
    else if (this.session) this.cancelSession();
    else this.step("undo", "msgUndone", "msgNoUndo");
  }

  redo() {
    if (!this.session && !this.router?.isRouting && !this.diffPair?.isRouting) this.step("redo", "msgRedone", "msgNoRedo");
  }

  step(dir, doneKey, noneKey) {
    const list = this.doc.commands[`${dir}List`];
    const label = list[list.length - 1]?.label;
    if (this.edge) this.edge = {};
    this.ui.message(this.doc.commands[dir]() ? pcbT(doneKey, { cmd: label }) : pcbT(noneKey));
    this.toolHud();
  }

  /** Change fields of one part, text, or zone from the inspector. */
  setFields(type, id, patch) {
    const k = KINDS[type];
    const it = this.doc.raw[k].find((x) => x.id === id);
    if (!it) return;
    if (type === "zone") {
      const next = { ...it };
      let changed = false;
      for (const [f, v] of Object.entries(patch)) {
        if (f === "thermal_gap") {
          const cur = Number(it.thermal?.gap) || 0.25;
          if (Math.abs(cur - v) > 1e-9) {
            next.thermal = { ...(it.thermal || { gap: 0.25, spoke: 0.3 }), gap: v };
            changed = true;
          }
        } else if (f === "thermal_spoke") {
          const cur = Number(it.thermal?.spoke) || 0.3;
          if (Math.abs(cur - v) > 1e-9) {
            next.thermal = { ...(it.thermal || { gap: 0.25, spoke: 0.3 }), spoke: v };
            changed = true;
          }
        } else if ((it[f] ?? "") !== v) {
          next[f] = v;
          changed = true;
        }
      }
      if (!changed) return;
      delete next.fill;
      this.cancelSession();
      const items = { ...emptyItems(), zones: [next] };
      this.doc.commit(pcbT("cmdZoneEdit"), replaceItems(this.doc.raw, items), [`zone:${id}`]);
      this.ui.message(pcbT("msgZoneStale"));
      return;
    }
    if (Object.entries(patch).every(([f, v]) => (it[f] ?? "") === v)) return;
    if (patch.refdes !== undefined) {
      const wanted = patch.refdes.trim();
      const taken = this.doc.raw.parts.some((p) => p.id !== id && p.refdes.toLowerCase() === wanted.toLowerCase());
      if (!wanted || taken) {
        this.ui.message(pcbT("msgRefdesTaken", { ref: wanted || "—" }));
        this.view.setSelection(this.view.selection); // show the stored value again
        return;
      }
      patch.refdes = wanted;
    }
    this.cancelSession();
    const items = { ...emptyItems(), [k]: [{ ...it, ...patch }] };
    this.doc.commit(pcbT("cmdEdit"), replaceItems(this.doc.raw, items), [`${type}:${id}`]);
  }

  /** Create a text at `(x, y)`, or change `item`. */
  putText({ x, y, item }, fields) {
    if (item) {
      this.setFields("text", item.id, fields);
      return;
    }
    const id = idAllocator(this.doc.raw)("txt");
    const text = { id, x, y, rot: 0, thickness: Math.round(fields.size * 150) / 1000, ...fields };
    this.doc.commit(pcbT("cmdText"), appendItems(this.doc.raw, { ...emptyItems(), texts: [text] }), [`text:${id}`], []);
    this.view.setTool("select");
  }

  // --- Pointer ---------------------------------------------------------------------------------

  beforeRender() {
    this.session?.refresh();
  }

  /** Returns true when a tool follows the pointer and hovering is off. */
  pointerMove() {
    if (this.session) this.session.track(this.cursor);
    else if (this.view.tool === "route") this.router.pointerMove(this.cursor);
    else if (this.view.tool === "diffpair") this.diffPair.pointerMove(this.cursor);
    else if (this.view.tool === "tune") this.tuneTool.pointerMove(this.cursor);
    else if (this.view.tool === "zone") this.zoneTool.pointerMove(this.cursor);
    else if (this.ruler) {
      if (this.ruler.a && !this.ruler.b) this.toolHud();
      this.view.requestRender();
    } else if (this.edge) {
      const hot = this.pickEdge(this.cursor);
      if (JSON.stringify(hot) !== JSON.stringify(this.edge.hot)) {
        this.edge.hot = hot;
        this.view.requestRender();
      }
    } else {
      this.zoneTool?.pointerMove(this.cursor);
      return false;
    }
    return true;
  }

  click(world, e) {
    const { view } = this;
    if (this.session) {
      this.session.track(world);
      this.commitSession();
      return;
    }
    if (view.tool === "route") {
      this.router.click(world);
      return;
    }
    if (view.tool === "diffpair") {
      this.diffPair.click(world);
      return;
    }
    if (view.tool === "tune") {
      this.tuneTool.click(world);
      return;
    }
    if (view.tool === "zone") {
      this.zoneTool.click(world);
      return;
    }
    if (view.tool === "measure") {
      const p = this.snapPoint(world);
      this.ruler = this.ruler?.a && !this.ruler.b ? { a: this.ruler.a, b: p } : { a: p };
      this.toolHud();
      view.requestRender();
      return;
    }
    if (view.tool === "text") {
      this.ui.openText({ x: view.snapCoord(world[0]), y: view.snapCoord(world[1]) });
      return;
    }
    if (view.tool === "edge") {
      const hit = this.pickEdge(world);
      this.edge = { vertex: hit?.vertex ?? -1, hot: hit };
      view.requestRender();
      return;
    }
    if (view.tool === "select" && !e.shiftKey && !e.ctrlKey && !e.metaKey) {
      if (this.zoneTool?.tryClickVertex(world)) return;
    }
    const hit = view.hitTest(...world);
    if (view.tool === "highlight" || e.shiftKey) {
      const net = hit?.net || null;
      view.setHighlightedNet(view.highlightedNet === net ? null : net);
      if (hit) view.selectEntity(hit);
    } else if (e.ctrlKey || e.metaKey) {
      if (!hit) return;
      const rest = view.selection.filter((s) => s !== hit);
      view.setSelection(rest.length < view.selection.length ? rest : [...rest, hit]);
    } else {
      view.selectEntity(hit);
    }
  }

  doubleClick() {
    if (this.session) return;
    if (this.view.tool === "route") {
      this.router.doubleClick();
      return;
    }
    if (this.view.tool === "diffpair") {
      this.diffPair.doubleClick();
      return;
    }
    if (this.zoneTool?.doubleClick(this.cursor)) return;
    if (this.edge) {
      const hot = this.pickEdge(this.cursor);
      if (hot?.edge === undefined) return;
      const { view } = this;
      const at = [view.snapCoord(this.cursor[0]), view.snapCoord(this.cursor[1])];
      const outline = splitOutlineEdge(this.doc.raw.board.outline, hot.edge, at);
      if (outline) this.commitOutline(outline, hot.edge + 1);
      else this.ui.message(pcbT("msgArcSplit"));
      return;
    }
    if (this.view.tool !== "select") return;
    const hit = this.view.hitTest(...this.cursor);
    if (hit?.entityType === "text") this.ui.openText({ item: hit });
  }

  dragStart(world, e) {
    const { view } = this;
    if (this.session || view.tool === "route" || view.tool === "diffpair" || view.tool === "tune" || view.tool === "zone") return;
    if (view.tool === "measure") {
      this.ruler = { a: this.snapPoint(world) };
      return;
    }
    if (view.tool === "edge") {
      const hit = this.pickEdge(world);
      this.edge = { ...hit, hot: hit, start: world, vertex: hit?.vertex ?? -1 };
      return;
    }
    if (view.tool !== "select") return;
    if (!e.ctrlKey && this.zoneTool?.tryDragStart(world)) return;
    const hit = view.hitTest(...world);
    const owner = hit?.entityType === "pad" ? this.doc.find(`part:${hit.partId}`) : hit;
    const chosen = Boolean(hit) && (view.selection.includes(hit) || view.selection.includes(owner));
    // The inside of a zone starts a selection box, unless that zone is already selected
    if (!hit || e.ctrlKey || (hit.entityType === "zone" && !chosen)) {
      this.box = { a: world, b: world, add: e.ctrlKey };
      return;
    }
    if (!chosen) view.selectEntity(owner);
    const copperOnly = view.selection.every((s) => s.entityType === "track" || s.entityType === "via");
    this.startMove({ drag: copperOnly, byPointer: true, start: world });
  }

  dragMove() {
    if (this.session) this.session.track(this.cursor);
    else if (this.zoneTool?.isDraggingVertex) this.zoneTool.dragMove(this.cursor);
    else if (this.view.tool === "route") this.router.pointerMove(this.cursor);
    else if (this.box) this.box.b = this.cursor;
    else if (this.edge?.start) this.dragEdge();
    else if (this.ruler?.a) this.toolHud();
    this.view.requestRender();
  }

  dragEnd() {
    if (this.session) {
      this.session.track(this.cursor);
      this.commitSession();
    } else if (this.zoneTool?.isDraggingVertex) {
      this.zoneTool.dragEnd();
    } else if (this.box) {
      const { a, add } = this.box;
      this.box = null;
      this.selectBox(a, this.cursor, add);
    } else if (this.edge?.start) {
      const { preview, vertex } = this.edge;
      this.edge = { vertex };
      if (preview) this.commitOutline(preview, vertex);
    } else if (this.ruler?.a) {
      this.ruler.b = this.snapPoint(this.cursor);
      this.toolHud();
    }
    this.view.requestRender();
  }

  dragCancel() {
    if (this.zoneTool?.isDraggingVertex) this.zoneTool.cancel();
    if (!this.session?.byPointer) this.box = null;
    else this.cancelSession();
    if (this.edge) this.edge = {};
    this.view.requestRender();
  }

  /** Left to right takes what lies inside; right to left also takes what the box touches. */
  selectBox(a, b, add) {
    const { view, doc } = this;
    const box = [Math.min(a[0], b[0]), Math.min(a[1], b[1]), Math.max(a[0], b[0]), Math.max(a[1], b[1])];
    const crossing = b[0] < a[0];
    const inside = (r) => r[0] >= box[0] && r[1] >= box[1] && r[2] <= box[2] && r[3] <= box[3];
    const meets = (r) => r[0] <= box[2] && r[2] >= box[0] && r[1] <= box[3] && r[3] >= box[1];
    const shown = (e) => (e.layer ? view.layers[e.layer]?.visible : true);
    const picked = add ? [...view.selection] : [];
    for (const list of [doc.zones, doc.tracks, doc.vias, doc.texts, doc.parts]) {
      for (const e of list) {
        if (!shown(e) || (add && picked.includes(e))) continue;
        const r = e.entityType === "part" ? polyBox(e.hullPoly) : e.bbox;
        const touching = e.entityType === "track"
          ? e.pts.some((p, i) => i > 0 && segmentMeetsBox(e.pts[i - 1], p, box))
          : e.entityType !== "zone" && meets(r);
        if (inside(r) || (crossing && touching)) picked.push(e);
      }
    }
    view.setSelection(picked);
  }

  // --- Board edge ------------------------------------------------------------------------------

  pickEdge(world) {
    const { view } = this;
    const outline = this.doc.raw?.board?.outline || [];
    const near = (p, px) => Math.hypot(p[0] - world[0], p[1] - world[1]) * view.cam.pxPerMm <= px;
    const vertex = outline.findIndex((s) => near(s.a, 9));
    if (vertex >= 0) return { vertex };
    const tol = 7 / view.cam.pxPerMm;
    const edge = this.doc.outlineSegments.findIndex((pts) => pts.some((p, i) => i > 0
      && segmentMeetsBox(pts[i - 1], p, [world[0] - tol, world[1] - tol, world[0] + tol, world[1] + tol])));
    return edge >= 0 ? { edge } : null;
  }

  dragEdge() {
    const { view } = this;
    const { outline } = this.doc.raw.board;
    const { start, vertex, edge } = this.edge;
    const [cx, cy] = this.cursor;
    if (vertex >= 0) {
      this.edge.preview = moveOutlineVertex(outline, vertex, [view.snapCoord(cx), view.snapCoord(cy)]);
    } else if (edge >= 0) {
      const s = outline[edge];
      const len = Math.hypot(s.b[0] - s.a[0], s.b[1] - s.a[1]);
      const n = [-(s.b[1] - s.a[1]) / len, (s.b[0] - s.a[0]) / len];
      let d = [(cx - start[0]) * n[0] * n[0] + (cy - start[1]) * n[0] * n[1],
        (cx - start[0]) * n[0] * n[1] + (cy - start[1]) * n[1] * n[1]];
      // Edges along an axis land on the grid; slanted ones move in whole grid steps
      if (Math.abs(n[1]) < 1e-9) d = [view.snapCoord(s.a[0] + d[0]) - s.a[0], 0];
      else if (Math.abs(n[0]) < 1e-9) d = [0, view.snapCoord(s.a[1] + d[1]) - s.a[1]];
      else {
        const m = view.snapCoord(d[0] * n[0] + d[1] * n[1]);
        d = [m * n[0], m * n[1]];
      }
      this.edge.preview = moveOutlineEdge(outline, edge, ...d);
    }
    this.toolHud();
  }

  commitOutline(outline, vertex = -1) {
    const { raw } = this.doc;
    if (JSON.stringify(outline) !== JSON.stringify(raw.board.outline)) {
      if (outlineIsValid(outline)) {
        this.doc.commit(pcbT("cmdEdge"), { ...raw, board: { ...raw.board, outline } });
        this.edge = { vertex };
      } else {
        this.edge = {};
        this.ui.message(pcbT("msgBadOutline"));
      }
    }
    this.toolHud();
    this.view.requestRender();
  }

  removeVertex() {
    if (!(this.edge.vertex >= 0)) {
      this.ui.message(pcbT("msgPickCorner"));
      return;
    }
    const outline = removeOutlineVertex(this.doc.raw.board.outline, this.edge.vertex);
    if (outline) this.commitOutline(outline);
    else this.ui.message(pcbT("msgBadOutline"));
  }

  // --- Ruler -----------------------------------------------------------------------------------

  /** Centre of a pad or via or a board corner near the pointer, else the grid point. */
  snapPoint(world) {
    const { view, doc } = this;
    const tol = 9 / view.cam.pxPerMm;
    let best = null;
    let bestD = tol;
    const spots = [
      ...view._spatial.query(...world, tol).filter((e) => ["pad", "via"].includes(e.entityType)).map((e) => [e.x, e.y]),
      ...(doc.raw?.board?.outline || []).map((s) => s.a),
    ];
    for (const p of spots) {
      const d = Math.hypot(p[0] - world[0], p[1] - world[1]);
      if (d < bestD) [best, bestD] = [p, d];
    }
    return best || [view.snapCoord(world[0]), view.snapCoord(world[1])];
  }

  rulerText() {
    const { a, b } = this.ruler;
    const end = b || this.snapPoint(this.cursor);
    const [dx, dy] = [end[0] - a[0], end[1] - a[1]];
    const deg = normDeg((Math.atan2(dy, dx) * 180) / Math.PI);
    return `${this.fmt(Math.hypot(dx, dy))} · dX ${this.fmt(dx)} · dY ${this.fmt(dy)} · ${deg.toFixed(1)}°`;
  }

  // --- Overlays (canvas in CSS pixels) ---------------------------------------------------------

  draw(ctx) {
    ctx.save();
    if (this.session?.draw) this.session.draw(ctx);
    if (!this.session) {
      this.drawShorts(ctx);
      this.drc?.draw(ctx);
    }
    if (this.view.tool === "route") this.router.draw(ctx);
    if (this.view.tool === "diffpair") this.diffPair.draw(ctx);
    if (this.view.tool === "tune") this.tuneTool.draw(ctx);
    this.zoneTool?.draw(ctx);
    if (this.box) this.drawBox(ctx);
    if (this.edge) this.drawEdge(ctx);
    if (this.ruler) this.drawRuler(ctx);
    ctx.restore();
  }

  /** Rings where copper joins things that must stay apart. */
  drawShorts(ctx) {
    ctx.strokeStyle = EDA_THEME.violation;
    ctx.lineWidth = 2;
    for (const p of copperIssues(this.doc).shorts.flatMap((s) => s.at)) {
      const [x, y] = this.view.worldToScreen(...p);
      ctx.beginPath();
      ctx.arc(x, y, 9, 0, Math.PI * 2);
      ctx.stroke();
    }
  }

  drawBox(ctx) {
    const [x0, y0] = this.view.worldToScreen(...this.box.a);
    const [x1, y1] = this.view.worldToScreen(...this.box.b);
    const color = x1 < x0 ? "74, 222, 128" : "56, 189, 248";
    ctx.fillStyle = `rgba(${color}, 0.12)`;
    ctx.strokeStyle = `rgba(${color}, 0.9)`;
    ctx.lineWidth = 1;
    if (x1 < x0) ctx.setLineDash([5, 3]);
    ctx.fillRect(x0, y0, x1 - x0, y1 - y0);
    ctx.strokeRect(x0, y0, x1 - x0, y1 - y0);
    ctx.setLineDash([]);
  }

  drawEdge(ctx) {
    const outline = this.edge.preview || this.doc.raw?.board?.outline || [];
    if (!outline.length) return;
    const pts = outlinePoints(outline).map((p) => this.view.worldToScreen(...p));
    ctx.strokeStyle = this.edge.preview && !outlineIsValid(outline) ? "#f87171" : "#38bdf8";
    ctx.lineWidth = 2;
    ctx.beginPath();
    pts.forEach((p, i) => (i ? ctx.lineTo(...p) : ctx.moveTo(...p)));
    ctx.closePath();
    ctx.stroke();
    const { hot } = this.edge;
    if (hot?.edge >= 0 && !this.edge.preview) {
      ctx.strokeStyle = "#ffffff";
      ctx.lineWidth = 3;
      ctx.beginPath();
      this.doc.outlineSegments[hot.edge].forEach((p, i) => {
        const q = this.view.worldToScreen(...p);
        if (i) ctx.lineTo(...q);
        else ctx.moveTo(...q);
      });
      ctx.stroke();
    }
    outline.forEach((s, i) => {
      const [x, y] = this.view.worldToScreen(...s.a);
      const on = i === this.edge.vertex || i === hot?.vertex;
      ctx.fillStyle = i === this.edge.vertex ? "#ffffff" : "#0b0f14";
      ctx.strokeStyle = on ? "#ffffff" : "#38bdf8";
      ctx.lineWidth = 1.5;
      ctx.beginPath();
      ctx.rect(x - 4, y - 4, 8, 8);
      ctx.fill();
      ctx.stroke();
    });
  }

  drawRuler(ctx) {
    const { view } = this;
    const { a, b } = this.ruler;
    const end = b || (view.cursorWorld.inside ? this.snapPoint(this.cursor) : null);
    ctx.strokeStyle = "#fde047";
    ctx.lineWidth = 1.4;
    const cross = (p) => {
      const [x, y] = view.worldToScreen(...p);
      ctx.beginPath();
      ctx.moveTo(x - 6, y);
      ctx.lineTo(x + 6, y);
      ctx.moveTo(x, y - 6);
      ctx.lineTo(x, y + 6);
      ctx.stroke();
      return [x, y];
    };
    const q = end && cross(end);
    if (!a) return;
    const p = cross(a);
    if (!q) return;
    const len = Math.hypot(q[0] - p[0], q[1] - p[1]);
    if (len < 1) return;
    const u = [(q[0] - p[0]) / len, (q[1] - p[1]) / len];
    ctx.beginPath();
    ctx.moveTo(...p);
    ctx.lineTo(...q);
    // Ticks at a round spacing of at least 7 px, every fifth one longer
    const unit = view.unit === "mil" ? 0.254 : 1;
    let step = unit / 10;
    for (let i = 0; step * view.cam.pxPerMm < 7; i++) step *= [5, 2][i % 2];
    const px = step * view.cam.pxPerMm;
    for (let i = 0; i * px <= len && i < 2000; i++) {
      const h = i % 5 ? 4 : 8;
      const [x, y] = [p[0] + u[0] * i * px, p[1] + u[1] * i * px];
      ctx.moveTo(x, y);
      ctx.lineTo(x + u[1] * h, y - u[0] * h);
    }
    ctx.stroke();

    const text = this.fmt(Math.hypot(end[0] - a[0], end[1] - a[1]));
    ctx.font = FONT;
    ctx.textAlign = "center";
    ctx.textBaseline = "middle";
    const w = ctx.measureText(text).width + 10;
    // The label sits on the side without ticks and stays inside the canvas
    const cx = Math.max(w / 2 + 2, Math.min(view.cssW - w / 2 - 2, 0.5 * (p[0] + q[0]) - u[1] * (w / 2 + 8)));
    const cy = Math.max(11, Math.min(view.cssH - 11, 0.5 * (p[1] + q[1]) + u[0] * 16));
    ctx.fillStyle = "rgba(11, 15, 20, 0.9)";
    ctx.fillRect(cx - w / 2, cy - 9, w, 18);
    ctx.fillStyle = "#fde047";
    ctx.fillText(text, cx, cy);
  }

  // --- Keyboard (only while the canvas has focus) ----------------------------------------------

  /** Runs the shortcut of a key event. Returns false when the key is not an editing shortcut. */
  key(e) {
    const k = e.key.toLowerCase();
    if (e.altKey) return false;
    if (e.ctrlKey || e.metaKey) {
      const run = {
        z: () => (e.shiftKey ? this.redo() : this.undo()),
        y: () => this.redo(),
        c: () => this.copy(),
        v: () => this.paste(),
        d: () => this.duplicate(),
        a: () => this.selectAll(),
        m: () => this.view.setTool("measure"),
        s: () => this.ui.save(),
        o: () => this.ui.open(),
      }[k];
      if (!run || (this.session && !["z", "y"].includes(k))) return Boolean(run);
      run();
      return true;
    }
    if (this.view.tool === "route") {
      if (k === "v") {
        this.router.placeViaAndSwitchLayer();
        return true;
      }
      if (e.key === "/") {
        this.router.flipPosture();
        return true;
      }
      if (k === "c") {
        this.router.toggleCornerMode();
        return true;
      }
      if (k === "w") {
        this.router.stepWidth(e.shiftKey ? -0.05 : 0.05);
        return true;
      }
      if (k === "enter" && this.router.isRouting) {
        this.router.finish();
        return true;
      }
      if (k === "backspace" && this.router.isRouting) {
        this.router.stepBack();
        return true;
      }
      if (k === "x" && !this.router.isRouting && this.view.cursorWorld.inside) {
        this.router.startAt(this.cursor);
        return true;
      }
      if (this.router.isRouting) return k !== "escape";
    }
    if (this.view.tool === "diffpair") {
      if (k === "v") {
        this.diffPair.placeViaPairAndSwitchLayer();
        return true;
      }
      if (e.key === "/") {
        this.router.flipPosture();
        this.diffPair._recomputePreview();
        return true;
      }
      if (k === "c") {
        this.router.toggleCornerMode();
        this.diffPair._recomputePreview();
        return true;
      }
      if (e.key === "[") {
        this.diffPair.stepGap(-0.05);
        return true;
      }
      if (e.key === "]") {
        this.diffPair.stepGap(0.05);
        return true;
      }
      if (k === "enter" && this.diffPair.isRouting) {
        this.diffPair.finish();
        return true;
      }
      if (k === "backspace" && this.diffPair.isRouting) {
        this.diffPair.stepBack();
        return true;
      }
      if (k === "d" && !this.diffPair.isRouting && this.view.cursorWorld.inside) {
        this.diffPair.startAt(this.cursor);
        return true;
      }
      if (this.diffPair.isRouting) return k !== "escape";
    }
    if (this.view.tool === "tune") {
      if (e.key === "[") {
        this.tuneTool.stepAmplitude(-0.25);
        return true;
      }
      if (e.key === "]") {
        this.tuneTool.stepAmplitude(0.25);
        return true;
      }
      if (k === "enter") {
        this.tuneTool.applyCurrent();
        return true;
      }
    }
    if (this.view.tool === "zone" && this.zoneTool?.isDrawing) {
      if (k === "enter") {
        this.zoneTool.finishDrawing();
        return true;
      }
      if (k === "backspace") {
        this.zoneTool.stepBack();
        return true;
      }
      return k !== "escape";
    }
    const run = {
      x: () => this.view.setTool("route"),
      d: () => this.view.setTool("diffpair"),
      e: () => this.view.setTool("tune"),
      z: () => this.view.setTool("zone"),
      b: () => {
        this.zoneTool.refillAll();
      },
      m: () => this.startMove(),
      g: () => this.startMove({ drag: true }),
      r: () => this.rotate(),
      f: () => this.flip(),
      l: () => this.toggleLock(),
      u: () => this.expandSelection(),
      t: () => this.view.setTool("text"),
      a: () => this.ui.openParts(),
      delete: () => this.remove(),
      backspace: () => this.remove(),
    }[k];
    if (!run) return false;
    if (this.session && !["r", "f"].includes(k)) return true;
    run();
    return true;
  }
}
