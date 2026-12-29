# Interactive Front-End PCB Design (`df-pcb`, Experimental)

> **Maturity note:** `df-pcb` is an experimental engine. Parasitics are extracted from analytical microstrip/via models and the TIA pulse impact uses a behavioral model; results are not yet validated against physical board measurements.

For the editor (schematic, routing, pour, DRC, export) see the [PCB Editor guide](pcb-editor.md).

## Workflow in the PCB Design Tab

1. **Choose Board & Stackup:**
   - **Carrier board:** 35 × 25 mm SiPM + Fast TIA front-end carrier (`J_BIAS`, `D_SIPM`, `X_TIA`, `R_F`, `C_F`, `J_OUT`, bias/decoupling network).
   - **Stackup:** Switch between **2-layer FR-4** and **4-layer FR-4 (dedicated inner GND plane)**. The 4-layer ground return lowers `det_in` trace inductance and reduces CFD timing shift.
   - **Faulty DRC demo:** Deliberately broken board illustrating copper shorts, clearance violations, opens, and minimum width/drill errors.
2. **Sync Electronics Parameters:**
   - Click **Sync Project** to pull `R_f`, `BW_tia`, and active study pulse charge `Q (pC)` directly from the currently loaded `.dfproj.json` project.
3. **Interactive Drag-and-Drop Component Placement:**
   - **Drag any component directly on the board layout SVG** with your mouse (snaps to a `0.5 mm` grid with live coordinate preview and instant re-route on drop), or select a component and edit `X (mm)` / `Y (mm)` numerically and click **Move & Re-Route**. Click **Reset Layout** to return to the template.
4. **Inspect Nets & Pulse Impact:**
   - Click any net in the parasitic table or directly on the board copper to isolate and highlight it.
   - Compare the ideal TIA pulse vs 2-layer and 4-layer parasitic-loaded pulses, including the zoomed 50% CFD leading-edge inset.
5. **Fabrication & KiCad Export:**
   - Click **Gerber ZIP** (`POST /api/pcb/export-gerber-zip`) to download a fabrication-ready `.zip` containing all RS-274X Gerber copper/outline/mask/silk layers, Excellon `drill.drl`, `board.kicad_pcb`, `board_preview.svg`, and `MANIFEST_SHA256.txt`.
   - Click **KiCad (.kicad_pcb)** (`POST /api/pcb/export-kicad`) to export an editable KiCad 7/8 S-expression board file reflecting the selected 2-layer or 4-layer stackup and all component placement overrides.
   - Click **SVG** to save the routed vector board preview.

## Detector-to-Board Chain (`POST /api/chain/v1`)

Joins the crystal, SiPM, coupling and preamplifier with the input net of an optional `detforge.pcb/v2` document; returns the single-cell pulse, rise time, noise and CTR. Every result carries its unit, source and engine.

- **Board model:** `L C y'' + R C y' + y = x`. `C` is the SiPM terminal capacitance plus half of the net capacitance.
- **Without a board** the result equals that of the existing engines.
- **Timing** sees the board only as an equivalent rise time. The KS.1, KS.4, KS.6 and KS.9 blind tests **FAILED**; for small crystals the CTR mostly comes out too good, and in KS.9 it came out too poor for 20 mm crystals.
- **Rise time does not grow steadily with inductance:** a small `L` steepens the edge through ringing and shortens it, a large `L` lengthens it. The shortened range is not a timing gain: the response carries a note, and the placement advice in the PCB tab shows a warning for its own boards.
- **Timing uncertainty:** `ctr_leading_edge_fwhm` and `ctr_cfd_fwhm` are computed by `df-engine-lod0 (6_timing)` (`timing::spread`) as `√2 · 2.3548 · σ` from the iteratively 5σ-clipped sample standard deviation (not histogram half-maximum). `ctr_leading_edge_stat_sigma` and `ctr_cfd_stat_sigma` report the distribution-free (leave-one-out jackknife) 1σ MC counting statistical uncertainty over those 5σ-clipped timestamps, capturing sample kurtosis on skewed/tailed distributions while excluding systematic model error (reported separately in the blind-test warning).
- **Workbench flow strip (ZN.2):** sits below the tab bar without adding new tabs and steps through **Detector → Preamplifier → Board → Result**. Every step shows where its inputs originate (active project, catalog, or upstream step). Editing a trace in the PCB editor (including track width in the Properties panel) marks Result as **Stale** with one-click refresh. Result shows bare and board timing side-by-side with difference and statistical uncertainty alongside the permanent blind-test warning.
- Effect of the board on noise: **NOT MEASURED**.

## Board Preview (PCB Editor)

**Preview** in the editor's top bar (or `Alt+3` on the canvas) shows the open document; edits and undo appear at once. `Esc` returns to the editor.

- **2D (`2`):** mask color, pad finish, silkscreen and holes. The bottom side is mirrored, as seen from below. Drag to pan, wheel to zoom.
- **3D (`3`):** drag to rotate, right button or `Shift` to pan, wheel to zoom, `F` for the other side, `Home` for the whole board. Without WebGL a message appears instead and the 2D view still works.
- **Mask and pad finish** are display choices kept in the browser; they do not change the document or the Gerber files. "Document" uses the finish written in the document.
- **Part bodies:** the list on the right says where each one comes from. A *downloaded model* is the OBJ file stored with the part in the local library. A *generated body* is a block whose base comes from the F.Fab outline (otherwise the courtyard); footprints state no height, so its height is only representative. Do not use generated bodies for enclosure or clearance checks.

Limits: via rings are drawn under the mask because the document has no tenting data; inner layers are not shown; only OBJ models are read. The rotation and height data of EasyEDA models were checked by eye on two surface-mount parts; through-hole parts: **NOT MEASURED**.
