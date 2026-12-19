# DetForge Studio in GitHub Codespaces

DetForge Studio starts automatically in the background on port **7878** when the Codespace boots and opens in the **preview pane on the right**.

## If the preview does not open automatically

1. Open the **Ports** tab in the bottom panel.
2. Find port **7878 (`DetForge Studio`)**.
3. Click the **Preview in Editor** icon (or **Open in Browser** to launch a full browser tab).

## Useful commands

- View server log: `cat /tmp/detforge.log`
- Restart server manually: `bash .devcontainer/post-start.sh`

> **Note:** Optional external solvers (Geant4, CERN ROOT, ngspice, COMSOL) are not installed in this cloud container; pure-Rust simulation engines, optics, DAQ, imaging, spectroscopy, neutron PSD, radiation aging, and optimization run directly out of the box.
