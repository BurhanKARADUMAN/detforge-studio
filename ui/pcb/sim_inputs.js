// Inputs of the board simulation: how they are kept in the document, how the typed text becomes a
// request, and which field a server message is about. No DOM here.
//
// The inputs live in `doc.raw.simulation` (an extra field of `detforge.pcb/v2`, which every reader of
// the format keeps), as the text the user typed. So they are saved with the board and undone with it.

import { pcbT } from "./i18n.js";

export const SIM_INPUT_SCHEMA = "detforge.pcb-sim-inputs/v1";

export const emptyRail = () => ({ net: "", sources: [{ pad: "", voltage_v: "" }], loads: [{ pad: "", current_a: "" }] });

const EMPTY = {
  schema: SIM_INPUT_SCHEMA,
  rails: [emptyRail()],
  copper: { temperature_c: "", via_plating_mm: "" },
  thermal: { use_rails: false, parts: [] },
  power: { sources: [], regulators: [], loads: [] },
  sipm: { heat: true, drop: true, parasitics: true, input_net: "", temp: { kind: "" }, drops: [] },
  advice: { dc: true, rail: 0, thermal: false, power: false, buck: {} },
};

const isObject = (v) => Boolean(v) && typeof v === "object" && !Array.isArray(v);

/** Inputs of a document, complete even when the file holds only a part of them. */
export function simInputs(raw) {
  const kept = isObject(raw?.simulation) ? raw.simulation : {};
  const out = {};
  for (const [k, v] of Object.entries(EMPTY)) {
    if (Array.isArray(v)) out[k] = Array.isArray(kept[k]) ? kept[k] : v;
    else if (isObject(v)) out[k] = isObject(kept[k]) ? { ...v, ...kept[k] } : v;
    else out[k] = v;
  }
  return out;
}

export const getAt = (obj, path) => path.split(".").reduce((o, k) => o?.[k], obj);

/** Copy of `obj` with `value` at `path` ("rails.0.net"); everything else is shared. */
export function setAt(obj, path, value) {
  const [head, ...rest] = path.split(".");
  const out = Array.isArray(obj) ? [...obj] : { ...obj };
  out[head] = rest.length ? setAt(obj?.[head] ?? {}, rest.join("."), value) : value;
  return out;
}

/** Board without the inputs of the simulation and of the detector assembly: what the solvers get. */
export function boardOnly(raw) {
  const { simulation, assembly, ...board } = raw;
  return board;
}

/** "0.05", "0,05" or "0.03..0.05" -> number, `[min, max]`, null (empty) or undefined (not a number). */
export function parseRange(text) {
  const s = String(text ?? "").trim().replaceAll("−", "-");
  if (!s) return null;
  const parts = s.split("..").map((p) => p.trim().replace(",", "."));
  const nums = parts.map((p) => (/^[+-]?(\d+\.?\d*|\.\d+)(e[+-]?\d+)?$/i.test(p) ? Number(p) : NaN));
  if (nums.length > 2 || !nums.every(Number.isFinite)) return undefined;
  return nums.length === 1 ? nums[0] : nums;
}

const LABELS = {
  net: "simNet", pad: "simPad", voltage_v: "simVoltage", current_a: "simCurrent", temperature_c: "simCopperT",
  via_plating_mm: "simPlating", ambient_c: "simAmbient", convection_top_w_m2k: "simHTop",
  convection_bottom_w_m2k: "simHBottom", emissivity_top: "simEpsTop", emissivity_bottom: "simEpsBottom",
  copper_k_w_mk: "simKCu", dielectric_k_in_plane_w_mk: "simKIn", dielectric_k_through_w_mk: "simKThrough",
  refdes: "simPart", power_w: "simPower", theta_jb_k_w: "simTheta", id: "simId", upstream: "simUpstream",
  max_current_a: "simImax", kind: "simKind", vout_v: "simVout", quiescent_current_a: "simIq",
  dropout_v: "simDropout", efficiency: "simEff", theta_ja_k_w: "simThetaJa", min_voltage_v: "simVmin",
  upstream_drop_mv: "simLineDrop", input_net: "simInputNet", temp: "simTempFrom", drops: "simDrops",
  value_c: "simValueC", source: "simOrigin", loss_mv: "simLoss", load: "simLoad", rail: "simDropKind",
  vbr: "simVbrCoeff", vbr_source: "simOrigin", dcr: "simDcrDouble", dcr_source: "simOrigin",
  sources: "simSources", loads: "simLoads", regulators: "simRegs", parts: "simParts", rails: "simRails",
  battery: "simIsBattery", capacity_mah: "simBatCap", usable_fraction: "simBatUsable", energy_wh: "simBatEnergy",
  self_discharge_a: "simBatSelfDis", profile: "simBatProfile", name: "simBatStateName", duty_fraction: "simBatDuty",
  default_scale: "simBatScale", disabled_regulators: "simBatDisRegs",
};
const POWER_GROUPS = { sources: "simTreeSource", regulators: "simTreeReg", loads: "simTreeLoad", profile: "simBatState" };
const GROUPS = {
  rails: "simRail", parts: "simPart", sources: "simSource", loads: "simLoad", drops: "simLoss",
};

/** Name of a field for a message: "Rail 1 › Load pad 2 › Current". */
export function fieldName(path) {
  const keys = path.split(".");
  const out = [];
  const tab = { thermal: "simTab_thermal", power: "simTab_power", sipm: "simTab_sipm" }[keys[0]];
  if (tab) out.push(pcbT(tab));
  if (keys[0] === "advice") out.push(pcbT("simBuck"));
  keys.forEach((k, i) => {
    if (!/^\d+$/.test(k)) return;
    const group = keys[i - 1];
    const n = Number(k) + 1;
    const power = keys[0] === "power";
    if (group === "rails") out.push(pcbT("simRail", { n }));
    else out.push(`${pcbT((power ? POWER_GROUPS : GROUPS)[group] || group)} ${n}`);
  });
  const last = keys[keys.length - 1];
  if (!/^\d+$/.test(last)) out.push(pcbT(LABELS[last] || last));
  return out.join(" › ");
}

/** "config.loads[0].pad" -> "loads.0.pad" */
const plain = (path) => String(path || "").replace(/\[(\d+)\]/g, ".$1").replace(/^config\./, "");

const railField = (i) => (p) => (/^(temperature_c|via_plating_mm)$/.test(p) ? `copper.${p}` : `rails.${i}.${p}`);
const thermalField = (p) => (p === "via_plating_mm" ? `copper.${p}` : p.startsWith("dc_nets.") ? p.replace("dc_nets.", "rails.") : `thermal.${p}`);
const powerField = (p) => `power.${p.replace(/current_a_or_power_w$/, "current_a").replace(/\.load_scales\.[^.]+$/, ".default_scale")}`;

/** Collects the numbers of one request; `bad` lists fields whose text is not a number. */
class Reader {
  constructor(inputs) {
    this.inputs = inputs;
    this.bad = [];
  }

  text(path) {
    return String(getAt(this.inputs, path) ?? "").trim();
  }

  num(path, single = false) {
    const v = parseRange(getAt(this.inputs, path));
    if (v === undefined || (single && Array.isArray(v))) {
      this.bad.push({ path, text: this.text(path), single: v !== undefined });
      return null;
    }
    return v;
  }

  /** Only the optional fields that are filled in. */
  given(entries) {
    return Object.fromEntries(entries.filter(([, v]) => v !== null && v !== ""));
  }

  terminals(i) {
    const rail = this.inputs.rails[i] || emptyRail();
    return {
      net: this.text(`rails.${i}.net`),
      sources: rail.sources.map((_, k) => ({
        pad: this.text(`rails.${i}.sources.${k}.pad`), voltage_v: this.num(`rails.${i}.sources.${k}.voltage_v`, true),
      })),
      loads: rail.loads.map((_, k) => ({
        pad: this.text(`rails.${i}.loads.${k}.pad`), current_a: this.num(`rails.${i}.loads.${k}.current_a`),
      })),
    };
  }

  dc(i) {
    return {
      ...this.terminals(i), temperature_c: this.num("copper.temperature_c"), via_plating_mm: this.num("copper.via_plating_mm"),
    };
  }

  thermal() {
    const keys = [
      "ambient_c", "convection_top_w_m2k", "convection_bottom_w_m2k", "emissivity_top", "emissivity_bottom",
      "copper_k_w_mk", "dielectric_k_in_plane_w_mk", "dielectric_k_through_w_mk",
    ];
    const t = this.inputs.thermal;
    return {
      ...Object.fromEntries(keys.map((k) => [k, this.num(`thermal.${k}`)])),
      via_plating_mm: this.num("copper.via_plating_mm"),
      parts: (t.parts || []).map((_, i) => ({
        refdes: this.text(`thermal.parts.${i}.refdes`), power_w: this.num(`thermal.parts.${i}.power_w`),
        ...this.given([["theta_jb_k_w", this.num(`thermal.parts.${i}.theta_jb_k_w`)]]),
      })),
      dc_nets: t.use_rails ? this.inputs.rails.map((_, i) => this.terminals(i)) : [],
    };
  }

  power() {
    const p = this.inputs.power;
    const at = (list, i, k) => `power.${list}.${i}.${k}`;
    return {
      sources: p.sources.map((src, i) => {
        const s = {
          id: this.text(at("sources", i, "id")), voltage_v: this.num(at("sources", i, "voltage_v")),
          max_current_a: this.num(at("sources", i, "max_current_a"), true),
        };
        if (src.is_battery) {
          const bAt = `${at("sources", i, "battery")}`;
          const states = Array.isArray(src.battery?.profile) ? src.battery.profile : [];
          s.battery = {
            ...this.given([
              ["capacity_mah", this.num(`${bAt}.capacity_mah`)],
              ["usable_fraction", this.num(`${bAt}.usable_fraction`)],
              ["energy_wh", this.num(`${bAt}.energy_wh`)],
              ["self_discharge_a", this.num(`${bAt}.self_discharge_a`)],
            ]),
            profile: states.map((_, k) => {
              const sp = `${bAt}.profile.${k}`;
              const dis = this.text(`${sp}.disabled_regulators`).split(",").map((x) => x.trim()).filter(Boolean);
              return {
                name: this.text(`${sp}.name`),
                ...this.given([
                  ["duty_fraction", this.num(`${sp}.duty_fraction`, true)],
                  ["default_scale", this.num(`${sp}.default_scale`, true)],
                ]),
                ...(dis.length ? { disabled_regulators: dis } : {}),
              };
            }),
          };
        }
        return s;
      }),
      regulators: p.regulators.map((_, i) => {
        const n = (k, single) => [k, this.num(at("regulators", i, k), single)];
        return {
          id: this.text(at("regulators", i, "id")), upstream: this.text(at("regulators", i, "upstream")),
          ...this.given([
            ["kind", this.text(at("regulators", i, "kind"))], n("vout_v"), n("max_current_a", true),
            n("quiescent_current_a"), n("dropout_v"), n("efficiency"), n("theta_ja_k_w"),
          ]),
        };
      }),
      loads: p.loads.map((_, i) => {
        const n = (k, single) => [k, this.num(at("loads", i, k), single)];
        return {
          id: this.text(at("loads", i, "id")), upstream: this.text(at("loads", i, "upstream")),
          ...this.given([n("current_a"), n("power_w"), n("upstream_drop_mv"), n("min_voltage_v", true)]),
        };
      }),
      ...this.given([["ambient_c", this.num("power.ambient_c")]]),
    };
  }

  sipm(board, chain) {
    const s = this.inputs.sipm;
    const body = {
      chain, contributions: { heat: Boolean(s.heat), drop: Boolean(s.drop), parasitics: Boolean(s.parasitics) },
    };
    let heated = false;
    if (s.heat && s.temp.kind) {
      const t = { kind: s.temp.kind };
      if (t.kind === "given") Object.assign(t, { value_c: this.needed("sipm.temp.value_c"), source: this.text("sipm.temp.source") });
      else t[t.kind === "pad" ? "pad" : "refdes"] = this.text(`sipm.temp.${t.kind === "pad" ? "pad" : "refdes"}`);
      heated = t.kind !== "given";
      body.sipm_temperature = t;
    }
    if (s.drop) {
      body.supply_drop = s.drops.map((d, i) => {
        if (d.kind === "given") {
          return { kind: "given", loss_mv: this.needed(`sipm.drops.${i}.loss_mv`), source: this.text(`sipm.drops.${i}.source`) };
        }
        const rail = Number(d.rail) || 0;
        const common = { load: this.text(`sipm.drops.${i}.load`), rail: d.role === "return" ? "return" : "supply" };
        if (d.kind === "thermal_net") {
          heated = true;
          return { kind: "thermal_net", net: this.text(`rails.${rail}.net`), ...common };
        }
        return { kind: "dc", config: this.dc(rail), ...common };
      });
    }
    if (s.heat) {
      for (const [key, name] of [["breakdown_coeff", "vbr"], ["dark_rate_doubling_k", "dcr"]]) {
        const value = this.num(`sipm.${name}`, name === "dcr");
        if (value !== null) body[key] = { value, source: this.text(`sipm.${name}_source`) };
      }
    }
    if (heated) body.thermal = this.thermal();
    // The heat and drop solvers read the board from the chain as well
    if (s.parasitics || heated || (body.supply_drop || []).some((d) => d.kind === "dc")) {
      const net = this.text("sipm.input_net");
      if (s.parasitics && !net) this.bad.push({ path: "sipm.input_net", missing: true });
      body.chain = { ...chain, pcb: { doc: board, input_net: net } };
    }
    return body;
  }

  /** A number the request format itself requires; empty is reported here, not by the server. */
  needed(path) {
    const v = this.num(path);
    if (v === null && !this.bad.some((b) => b.path === path)) this.bad.push({ path, missing: true });
    return v;
  }

  advice() {
    const a = this.inputs.advice;
    const config = {};
    if (a.dc) config.dc = { dc: this.dc(Number(a.rail) || 0) };
    if (a.thermal) config.thermal = { thermal: this.thermal() };
    if (a.power) {
      const n = (k) => [k, this.num(`advice.buck.${k}`)];
      config.power_tree = {
        power_tree: this.power(),
        replacement_buck: {
          ...this.given([n("efficiency"), n("dropout_v"), n("quiescent_current_a")]), source: this.text("advice.buck.source"),
        },
      };
    }
    return config;
  }
}

/** Parts of the document that a solver reads. Edits replace what they change, so identity is enough. */
const BOARD_KEYS = ["board", "rules", "nets", "parts", "footprints", "tracks", "vias", "zones"];

/**
 * Requests of one tab: `{ calls: [{ path, body, field }], bad, stamp }`. `field` turns a path of the
 * server into a path of the inputs; `stamp` tells whether a result still belongs to the inputs.
 */
export function simRequests(tab, raw, chain = null) {
  const inputs = simInputs(raw);
  const r = new Reader(inputs);
  const doc = boardOnly(raw);
  const call = (name, body, field) => ({ path: `/api/pcb/sim/${name}`, body, field: (p) => field(plain(p)) });
  let calls = [];
  let usesBoard = true;
  if (tab === "dc") {
    calls = inputs.rails.map((_, i) => call("dc", { doc, config: { ...r.dc(i), map_cells: 120000 } }, railField(i)));
  } else if (tab === "thermal") {
    calls = [call("thermal", { doc, config: { ...r.thermal(), map_cells: 60000 } }, thermalField)];
  } else if (tab === "power") {
    usesBoard = false;
    calls = [call("power-tree", { config: r.power() }, powerField)];
  } else if (tab === "sipm") {
    calls = [call("detector", r.sipm(doc, chain), (p) => {
      const drop = /^supply_drop\.(\d+)\.config\.(.*)$/.exec(p);
      if (drop) return railField(Number(inputs.sipm.drops[drop[1]]?.rail) || 0)(drop[2]);
      if (p.startsWith("thermal.")) return thermalField(p.slice(8));
      return `sipm.${p}`.replace("sipm.sipm_temperature", "sipm.temp").replace("sipm.supply_drop", "sipm.drops")
        .replace("sipm.chain.pcb.input_net", "sipm.input_net")
        .replace("breakdown_coeff.source", "vbr_source").replace("dark_rate_doubling_k.source", "dcr_source")
        .replace(/breakdown_coeff(\.value)?$/, "vbr").replace(/dark_rate_doubling_k(\.value)?$/, "dcr");
    })];
  } else {
    const config = r.advice();
    usesBoard = Boolean(config.dc || config.thermal);
    calls = [call("advice", usesBoard ? { doc, config } : { config }, (p) => {
      if (p.startsWith("dc.dc.")) return railField(Number(inputs.advice.rail) || 0)(p.slice(6));
      if (p.startsWith("thermal.thermal.")) return thermalField(p.slice(16));
      if (p.startsWith("power_tree.power_tree.")) return powerField(p.slice(22));
      return p.replace("power_tree.replacement_buck", "advice.buck");
    })];
  }
  const text = JSON.stringify([calls.map((c) => c.body), r.bad], (k, v) => (v === doc ? undefined : v));
  return { calls, bad: r.bad, stamp: { text, board: usesBoard ? BOARD_KEYS.map((k) => raw[k]) : [] } };
}

export const sameStamp = (a, b) => Boolean(a && b) && a.text === b.text
  && a.board.length === b.board.length && a.board.every((x, i) => x === b.board[i]);

/** Document with the patch of a recommendation: same ids are replaced, new ones added. */
export function applyPatch(raw, patch) {
  const out = { ...raw };
  for (const k of ["tracks", "vias", "zones"]) {
    if (!patch[k]?.length) continue;
    const byId = new Map(patch[k].map((x) => [x.id, x]));
    const old = raw[k] || [];
    const known = new Set(old.map((x) => x.id));
    out[k] = [...old.map((x) => byId.get(x.id) || x), ...patch[k].filter((x) => !known.has(x.id))];
  }
  if (patch.stackup) out.board = { ...raw.board, stackup: patch.stackup };
  return out;
}
