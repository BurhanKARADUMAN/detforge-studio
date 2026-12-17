# Data License

DetForge Studio source code is licensed under `AGPL-3.0-or-later` (`LICENSE`). The component parameter tables listed below are licensed separately under **Creative Commons Attribution 4.0 International (CC-BY-4.0)** (<https://creativecommons.org/licenses/by/4.0/>).

| Path | Content | Attribution |
| --- | --- | --- |
| `library/**/tables/*.csv`, `library/**/component.json` | Component parameters and curves (PDE/QE, emission spectra) transcribed or digitized from public manufacturer datasheets and CC-BY-4.0 open records | Cite the datasheet or DOI named in each component's `datasheet_ref`. CC-BY-4.0 covers the DetForge transcription/digitization only; underlying specifications belong to their respective publishers. |

Third-party open experimental datasets used for local calibration are not redistributed in this repository; see `scripts/fetch_and_calibrate.py` for fetching open-license datasets directly from their upstream DOIs.
