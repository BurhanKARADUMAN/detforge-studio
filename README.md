# DetForge Studio

**Design your SiPM detector and its circuit board together, and see how the board changes the signal.**

DetForge Studio is a free, open-source program that runs on your own computer. Pick a crystal and a SiPM, draw the board, and get the pulse, the energy spectrum, the board temperature and the effect of that heat on gain, dark counts and timing.

[![Download for Windows](https://img.shields.io/badge/Download-Windows%20(zip)-1f6feb?style=for-the-badge)](https://github.com/BurhanKARADUMAN/detforge-studio/releases/latest/download/detforge-windows-x86_64.zip) [![Linux](https://img.shields.io/badge/Linux-x86__64-555?style=for-the-badge)](https://github.com/BurhanKARADUMAN/detforge-studio/releases/latest/download/detforge-linux-x86_64.tar.gz) [![macOS](https://img.shields.io/badge/macOS-arm64-555?style=for-the-badge)](https://github.com/BurhanKARADUMAN/detforge-studio/releases/latest/download/detforge-macos-arm64.tar.gz) [![DOI](https://img.shields.io/badge/DOI-10.5281%2Fzenodo.25344484-1682D4?style=for-the-badge)](https://doi.org/10.5281/zenodo.25344484)

[![DetForge Studio in 48 seconds](docs/img/demo.gif)](docs/media/detforge-demo.mp4)

[Watch the 48-second film with sound](docs/media/detforge-demo.mp4). The board, its temperature map and the numbers come from the built-in example; the film renders and the light in the crystal are an illustration.

[Watch the 70-second program tour](docs/media/program-tour.mp4): screens and results from the program itself, including the timing warning.

## Try it in one minute

1. **Windows:** download the zip above and extract it to a folder.
2. Double-click `DetForge-Studio.bat`. The browser opens with the workbench. Nothing is installed.
3. Choose an example in **Gallery** at the top and press **Run example**.

The program is not code-signed, so Windows may show "Windows protected your PC": choose *More info*, then *Run anyway*. Each release also has a SHA-256 file to check the download. Everything runs on `127.0.0.1`; no account is needed and your designs stay on your computer.

**Linux:** extract and run `./detforge-studio.sh`. **macOS (Apple silicon):** extract and open `DetForge-Studio.command`; the first time, macOS asks you to allow it under *Privacy & Security*. **No download:** [open it in GitHub Codespaces](https://codespaces.new/BurhanKARADUMAN/detforge-studio?quickstart=1) (GitHub account needed, see [CODESPACES.md](CODESPACES.md)).

## Three examples to start with

| | Gallery entry | What you see |
| :---: | --- | --- |
| ![LYSO and SiPM spectrum](docs/img/example-lyso.png) | **LYSO + SiPM + TIA (511 keV)** | The full chain from gamma to pulse height: light yield, SiPM response, amplifier, spectrum and resolution. |
| ![Board temperature and SiPM effect](docs/img/example-heated-board.png) | **SiPM board that heats up** | A 2-layer SiPM + amplifier board: where it gets hot, and what that does to overvoltage, gain, dark counts and timing. |
| ![Muon telescope](docs/img/example-muon.png) | **Cosmic muon telescope** | Two scintillator plates: solid angle, expected muon rate, accidental rate and time of flight. |

The part power and SiPM coefficients of the heated board are labelled *illustrative* in the program. Replace them with your datasheet values.

## How far can you trust it?

The comparisons are public, and failed ones stay in the list. "Blind" means the prediction was locked before the measured value was opened.

| Compared with | Result | Verdict |
| --- | --- | --- |
| Measured LYSO coincidence time, 2×2×3 mm³ ([Yakymenko 2025](https://doi.org/10.26565/2312-4334-2025-4-71)) | 230.3 ps against 226.9 ps | Pass |
| Two **blind** timing tests against published LYSO and LGSO measurements ([1](https://doi.org/10.1088/1361-6560/ab63b4), [2](https://doi.org/10.1109/trpms.2024.3518479)) | Predicted times too good: typically by 20 %, at worst by 24 % and 30 % | **Fail** |
| Third **blind** timing test, ten LYSO:Ce,Mg points ([data](https://doi.org/10.1088/1361-6560/ace8ee)) | Median error 7 %, worst 16 %. Still up to 16 % too good for 3 mm crystals; the ratio between 20 mm and 3 mm crystals is off by up to 23 % | **Fail** |
| Fourth **blind** timing test, eight LYSO and LGSO points read out with the FastIC+ chip ([data](https://arxiv.org/abs/2506.11655)) | Median error 14 %, worst 28 %. Within 9 % for 3 mm crystals on a 3×3 mm² SiPM; 11 to 28 % too poor for 20 mm crystals | **Fail** |
| Measured BGO resolution at 662 keV, **blind** ([data](https://doi.org/10.5281/zenodo.23512976)) | 11.2 % against 15.3 % | **Fail** |
| Measured SiPM dark count against temperature ([data](https://doi.org/10.5281/zenodo.10639136)) | Fit misses the χ² limit | **Fail** |
| Measured neutron/gamma separation, EJ299-33 ([data](https://doi.org/10.5281/zenodo.7754573)) | 2.6 % below the published figure of merit | Pass |
| Geant4 11.2.2, energy deposit in LYSO | Within 1.1 percentage points | Pass |
| KiCad 10 design-rule check of exported boards | 0 errors, 0 unconnected nets | Pass |

In short: energy deposit, circuit and board checks are in good shape. **Absolute timing is not reliable yet**: all four blind tests failed, mostly too good for small crystals and, in the last one, too poor for long ones. Use it to compare designs, not to promise a number. The board heating example has not been checked against a measurement. All tests, criteria and limits: [docs/VALIDATION.md](docs/VALIDATION.md) (in Turkish), blind tests in [`validation/ks1`](validation/ks1), [`validation/ks4`](validation/ks4), [`validation/ks6`](validation/ks6) and [`validation/ks9`](validation/ks9).

Do you have a measurement of a SiPM detector? [Open an issue](https://github.com/BurhanKARADUMAN/detforge-studio/issues): a comparison with real hardware is the most useful contribution.

## What else is inside

- **PCB editor:** schematic, routing, copper pours, design-rule check, KiCad import and export, and a one-click fabrication package (Gerber, drill, BOM, placement).
- **Board simulation:** voltage drop, temperature, power tree, and their effect on the SiPM.
- **3D view and assembly:** the board with its parts and solder; crystal, SiPM, board and enclosure checked for fit and optical coupling.
- **Detector physics:** gamma transport, optical photons, coincidence and time of flight, semiconductor detectors, spectroscopy, neutron discrimination.
- **Your own data:** spectrum files (`.chn`, `.spe`, `.mca`, N42.42, CSV) next to the simulation, with an uncertainty budget.

Some modules are marked *experimental* in the program. The full list with maturity levels is in [docs/architecture.md](docs/architecture.md). User manuals: [English](docs/manual/en/README.md), [Türkçe](docs/manual/README.md). The interface is available in both languages.

## Build from source

```bash
git clone https://github.com/BurhanKARADUMAN/detforge-studio.git
cd detforge-studio
cargo build --release
./target/release/df-server --open
```

Geant4, CERN ROOT, ngspice and LTspice are optional and installed separately. Command line, Python bindings and optional solvers: [docs/getting-started.md](docs/getting-started.md).

## Limits

- The fast transport model does not replace Geant4 for complex geometries or secondary cascades.
- Behavioural amplifier models are simpler than a full circuit simulation.
- File formats and the HTTP API may change between releases.

## How it was made

Large parts of the code were written with AI coding tools under the author's direction; the details are in [docs/AI_KULLANIMI.md](docs/AI_KULLANIMI.md) (in Turkish). That is why the comparisons with measurements above matter, including the failed ones.

## Citing

> Karaduman, B. (2026). *DetForge Studio* (v1.1.0) [Computer software]. Zenodo. https://doi.org/10.5281/zenodo.25344484

This DOI always leads to the latest release; the Zenodo page lists a separate DOI for each version. Metadata: [CITATION.cff](CITATION.cff).

## License and author

AGPL-3.0-or-later ([LICENSE](LICENSE)); for commercial licensing, contact the author. Component data under `library/` is CC-BY-4.0 ([DATA_LICENSE.md](DATA_LICENSE.md)); third-party licenses are in [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md).

**Burhan Karaduman**, B.Sc. Physics, Middle East Technical University (METU) · [GitHub](https://github.com/BurhanKARADUMAN) · [LinkedIn](https://www.linkedin.com/in/burhan-karaduman-57b348362)

Related: [PhysForge](https://github.com/BurhanKARADUMAN/physforge), browser-based physics lab tools by the same author.
