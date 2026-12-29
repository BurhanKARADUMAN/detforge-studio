# PCB Editor — User Guide

This page takes the editor in the **PCB Design** tab from an empty board to fabrication files. The flow in steps 1–8 is run from start to end with mouse and keyboard by `tools/playwright_pcb_e2e.py`, which also compares the contents of the exported files with the document.

> **Maturity:** `df-pcb` is an experimental engine. Before you order a board, open the Gerber files in an independent viewer and enter the rules of your manufacturer.

Related pages: [Interactive PCB design and board preview](pcb.md) · [Board simulation](pcb-simulation.md) · [Türkçe](../pcb-editor.md)

## Overview

| Area | Contents |
|---|---|
| Top bar | Board / Schematic / Both view, document, Open, Save, undo / redo, Pour, DRC, net highlight, Import, Export, Preview |
| Left bar | Drawing tools and actions for the selection |
| Right panel | Layers (visibility, opacity, active layer) and properties of the selected item |
| Bottom bar | Pointer position, unit (mm / mil), grid step, snap, active layer, track and via size |

The number on the DRC button is the sum of active DRC and ERC errors. A dashed outline means the board has changed since that count and a new audit is on its way.

## 1. New board

Choose *Empty Board (2-Layer)* in the **Document** list. The board is 60 × 40 mm. Change its edge with **Edit board edge** in the left bar. The editor asks first if there are unsaved changes.

## 2. Find components

`A` opens the component search.

1. Choose a **source**: local library, KiCad, JLCSearch or EasyEDA/LCSC.
2. Type and press `Enter`, then click a result. You see the symbol, the footprint with dimensions, the parameters and the pin–pad consistency.
3. Press **Download and Add to Project** (**Add to Project** for a local part). The part is stored in `library/user_parts/` on your computer and opens without a network from then on.
4. In the board view the part follows the pointer: click to drop, `R` to rotate, `F` for the other side, `Esc` to cancel. `Esc` does not remove the part from the library.

- **JLCSearch only searches;** it has no drawings.
- **EasyEDA/LCSC is off by default.** Its terms allow personal, non-commercial use and forbid redistribution. These parts are left out of shared KiCad files.
- A part whose pins and pads do not match is added only after you accept it explicitly.

## 3. Schematic and nets

Define the nets in the **Schematic** view:

- `A` puts a part on the schematic, `W` draws a wire, `L` adds a net label, `P` a power symbol (GND, VCC, …).
- Two labels with the same name are the same net; no wire is needed.
- **Annotate** gives numbers to designators such as `U?` and `R?`.
- **Update board…** lists the differences. Only ticked rows are applied; `Ctrl+Z` takes them back in one step.

New parts wait to the right of the board edge.

## 4. Placement and ratsnest

Go back to the **Board** view. `M` moves a part (tracks stay), `G` drags it with its tracks, `L` locks it. The thin grey lines are the **ratsnest**: connections that have no copper yet. They disappear once connected.

## 5. Routing on two layers

1. Press `X` and click a pad.
2. Click to add corners. `/` flips the corner side, `C` switches between 45° and arc corners. `Backspace` takes back one step.
3. `V` places a via and changes to the other copper layer.
4. Clicking a pad of the same net completes the track; `Enter` ends it in the open.

| Mode | Behaviour |
|---|---|
| Shove (default) | Pushes foreign tracks aside; walks around when it cannot |
| Walk-around | Passes around obstacles |
| Free | Allows clearance violations; the DRC finds them |

`D` routes a differential pair, `E` tunes the track length.

## 6. GND pour

1. Press `Z`, click the corners, finish with `Enter`.
2. Choose net, layer, clearance and thermal sizes, then press **Create & Fill**.
3. After changes on the board, `B` refills every zone.

The pour keeps its clearance from foreign copper and joins pads of its own net with thermal spokes. **It does not refill by itself when a track changes;** press `B` before you export.

## 7. DRC / ERC

The **DRC** button opens the panel, **Run Audit** checks the whole board. Every row gives the rule code, the nets, the measured value and the limit; **Locate** zooms to the violation.

Example: `DRC-CLR-TP`, a track–pad clearance between VCC and FB of 0.075 mm where the limit is 0.150 mm.

- **To repair it,** select the track, press `U` to extend the selection along the same copper, press `Del`, draw it again and press `B`.
- Set the limits of your manufacturer under **Rules & Net Classes**.
- **Waive** writes the finding and your rationale into the document; it is not deleted and stays visible under *Waivers*.
- **ERC** looks at the schematic. `ERC-UNCONN-PIN` reports an open pin or a net with a single pin.
- The drawing of a downloaded footprint may itself break a rule, for example a silkscreen dot too close to a pad. That is a real finding.

## 8. Board simulation

The **Simulation** button opens a panel on the right with five tabs:

| Tab | Gives |
|---|---|
| Drop | Voltage drop, copper loss and current density of a supply rail |
| Heat | Steady-state temperature of the board and the parts |
| Power tree | Voltage, current, loss and current margin of sources, regulators and loads |
| SiPM | Effect of heat, voltage drop and parasitics on the SiPM pulse, noise and CTR |
| Advice | Changes that were tried on a copy of the board and solved again |

1. Type the inputs: one value (`0.05`) or an interval (`0.03..0.05`). Fields start empty; a missing input is named, the program does not put a number in its place.
2. Press **Compute**. Choose voltage, current density or temperature in the **Map** list. The value under the pointer is written beside the pointer and in the colour scale.
3. With **Preview** open the same map is shown on the realistic 2D view and on the 3D board. In 3D the top face is F.Cu and the bottom face B.Cu; parts are drawn see-through.
4. When an input or the board changes, the result becomes **OUT OF DATE**. Compute again or undo the change.
5. **Apply** on a recommendation writes the change to the board in one step. **Undo** or `Ctrl+Z` restores the earlier board exactly.

The scale of the current density ends at the 99th percentile, because the maximum at a sharp inner corner grows as the grid is refined. The inputs are saved with the board (`simulation` field). The SiPM tab takes crystal, sensor and preamplifier inputs from the **Flow** strip above.

> The results are calculations and are **not validated by measurement**. The timing model failed all four blind tests; CTR values are mostly optimistic for small crystals. The panel has no battery life input. For physics equations, the end-to-end SiPM + TIA acceptance flow, and the complete assumptions and limits lists, see the [Board Simulation Guide](pcb-simulation.md).

## 9. Detector assembly (3D)

The **Assembly** button inside **Preview** (key `4`) shows crystal, coupling, SiPM, board, board parts and box in one 3D scene. The check runs again after every change.

| Tab | Use |
|---|---|
| Result | Collisions, smallest clearances, optical alignment, connector opening, standoffs, light path. A click on a row brings the view there. |
| Sizes | Positions, rotations and sizes are typed as numbers. **Example assembly** puts a representative box, crystal and SiPM around this board. **Download STL** writes the box as body, lid or one piece. |
| View | Hide and fade each kind of body, exploded view, section plane, distance between two points. |

- Colliding bodies are red. `Ctrl+Z` / `Ctrl+Y` undo / redo changes of sizes and positions. A locked part has to be opened with **Unlock** first.
- Bodies of representative size are hatched and listed at the bottom of the view. A part height that was not entered is estimated from the footprint and counts as representative.
- A missing size is named; the program does not put a number in its place. The inputs are saved with the board (`assembly` field).
- The STL is given only when its mesh is closed. The unit is mm.
- The temperature, voltage or current density chosen in the **Map** list is drawn on the board of this view, too; the other bodies become see-through meanwhile.
- Without WebGL a message says so; the result list and the sizes keep working.

> The overlap depth is a sampled **lower bound**. The light check looks only for direct paths; reflections and transmission of materials are left out, so the result does not mean "light-tight". The page has no upload of your own box STL (the server accepts one).

## 10. Export and import

**Export** runs the DRC first. **While there are DRC errors, the ZIP, `.kicad_pcb`, CPL and BOM buttons are disabled** unless you tick "Export anyway despite DRC errors". ERC errors do not stop the export.

| Path in the ZIP | Contents |
|---|---|
| `gerber/*.g??` | Copper, mask, paste, silkscreen and board edge (RS-274X, mm) |
| `gerber/drill.drl` | Holes (Excellon, metric) |
| `assembly/CPL.csv`, `BOM.csv` | Placement list and bill of materials |
| `kicad/` | `.kicad_pcb`, `.kicad_sch`, `.kicad_sym`, `.kicad_mod` |
| `drc_report.json` | DRC result at the time of export |
| `MANIFEST_SHA256.txt` | SHA-256 of every file |

**Import** opens KiCad files. If something is not supported, a report lists what was skipped; nothing disappears silently.

## Shortcuts

`?` shows the full list while the canvas has the focus.

| Key | Action | Key | Action |
|---|---|---|---|
| `A` | Find component | `S` / `P` / `H` | Select / pan / highlight net |
| `X` | Route track | `V` | Via, change layer |
| `Z` / `B` | Draw / refill zones | `D` / `E` | Differential pair / length |
| `M` / `G` | Move / drag with tracks | `R` / `F` / `L` | Rotate / flip / lock |
| `U` | Extend selection along copper | `Del` | Delete |
| `+` / `−` | Active layer | `Home` | Fit board |
| `Ctrl+Z` / `Ctrl+Y` | Undo / redo | `Ctrl+S` / `Ctrl+O` | Save / open |
| `Ctrl+M` | Ruler | `Alt+3` | [2D / 3D preview](pcb.md) |

## Limits

- The editor has no autorouter; tracks are drawn by hand.
- Arc tracks are written to Gerber as short straight segments (no `G02`/`G03`).
- Opening the exported files in KiCad itself is **NOT MEASURED** by this test; it checks the `.kicad_pcb` file with an independent reader and opens it again in the editor.
- A real fabrication order and a manufactured board: **NOT MEASURED**.
