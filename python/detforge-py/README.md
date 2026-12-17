# DetForge Studio — Python SDK (`detforge`)

Native Rust-accelerated Python bindings (PyO3 + Maturin, `abi3-py39`) for DetForge Studio's radiation and particle detector physics engines. All compute-intensive kernels release Python's GIL (`allow_threads`) and leverage DetForge's Rayon parallelism.

## Install from Source / Wheel

```bash
# Build & install locally (requires Rust + maturin)
cd python/detforge-py
maturin build --release
pip install target/wheels/detforge-*.whl
```

## Quickstart

```python
import detforge

# 1. Parallel 3D optical photon ray-tracing (~1.9M photons/s)
opt = detforge.simulate_optics(crystal="lyso", finish="esr", photons=500_000, grease=True)
print(f"LCE = {opt['lce']:.4f}, mean arrival = {opt['mean_arrival_ns']:.2f} ns")

# 2. Sparse-CSR 2D OSEM tomographic reconstruction
osem = detforge.reconstruct_osem2d(n=128, n_angles=180, iterations=20, n_subsets=8)
print(f"OSEM PSNR = {osem['psnr_db']:.2f} dB, SSIM = {osem['ssim']:.3f}")

# 3. Gamma spectroscopy & nuclide identification
spec = detforge.spectro_analyze(isotopes=["Cs-137", "Co-60"])
print("Identified:", spec["top_isotope"], "peaks:", len(spec["peaks"]))

# 4. Full .dfproj.json LOD-0 detector simulation (~5M events/s)
rep = detforge.run_project("../../examples/lyso_sipm_tia.dfproj.json", "../../library", events=200_000)
print("Resolved LOD:", rep["resolved_lod"])
```
