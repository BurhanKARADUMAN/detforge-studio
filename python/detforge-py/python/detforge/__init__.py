"""DetForge Studio — Native Rust-accelerated Python SDK.

Provides GIL-free, Rayon-parallel access to DetForge's radiation and particle
detector physics engines directly from Python, Jupyter, NumPy, and PyTorch.
"""

from ._detforge import (
    compton_edge_kev,
    daq_dcfd,
    daq_trapezoid,
    export_step,
    hecht_cce,
    inverse_design,
    neutron_fom,
    neutron_scattering,
    reconstruct_fbp2d,
    reconstruct_muon3d,
    reconstruct_osem2d,
    run_project,
    sample_compton_cos_theta,
    simulate_mesh_optics,
    simulate_optics,
    spectro_analyze,
    version,
)

__version__ = version()

__all__ = [
    "__version__",
    "version",
    "simulate_optics",
    "simulate_mesh_optics",
    "reconstruct_fbp2d",
    "reconstruct_osem2d",
    "reconstruct_muon3d",
    "spectro_analyze",
    "daq_trapezoid",
    "daq_dcfd",
    "neutron_scattering",
    "neutron_fom",
    "hecht_cce",
    "compton_edge_kev",
    "sample_compton_cos_theta",
    "run_project",
    "inverse_design",
    "export_step",
]
