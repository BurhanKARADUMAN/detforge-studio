# Analysis templates

Built-in, read-only templates. Each directory is one template:

```
<id>/
  template.json   metadata (id = directory name, title, description, applies_to, requires,
                  languages, outputs, settings)
  analysis.py     Python version (WSL conda env `detforge`, module `detforge`)
  analysis.C      ROOT macro version (defines `void analysis()`, includes "detforge.h")
```

| id | run kind | what it does |
|---|---|---|
| `photopeak_fwhm` | study | Gaussian + linear background fit of the photopeak, FWHM, resolution, χ²/ndf |
| `mca_calibration` | study | mV → keV calibration (linear/quadratic response, INL, one-line calibration) |
| `pulse_shape` | study | rise/fall time, LE/ToT, CFD timing and jitter slope of the sample pulse |
| `light_collection` | study | light yield, p.e. yield, LCE × PDE, Poisson limit, excess noise factor |
| `sweep_compare` | sweep | sweep quantities vs. parameter, log-log sensitivities, best unclipped point |

Settings are plain variables at the top of each script (documented in `template.json` →
`settings`). To change a template, open it in the Studio Analysis tab and save a copy: copies go
to `analysis/user/<id>/` with the same layout; files here are never overwritten.

Run one from the command line on an archived run:

```
df-studio analyze <run_id> analysis/templates/photopeak_fwhm/analysis.py
df-studio analyze <run_id> analysis/templates/photopeak_fwhm/analysis.C
```

`cargo test -p df-analysis templates` checks the metadata; the ignored test
`real_wsl_all_templates_run_on_real_archives` runs every template in both languages on a real
LOD-0 study and sweep and requires the Python and ROOT results to agree.
