"""Type stubs for detforge._detforge native Rust extension."""

from typing import Any, Optional, Sequence, Tuple

def version() -> str: ...
def simulate_optics(
    crystal: str = "lyso",
    finish: str = "esr",
    photons: int = 100_000,
    half_sizes: Tuple[float, float, float] = (3.0, 3.0, 20.0),
    grease: bool = False,
    pde: float = 0.35,
    reflectivity: float = 0.98,
    sigma_alpha_rad: float = 0.1,
    time_bins: int = 40,
    max_tracks: int = 100,
    seed: int = 2026,
) -> dict[str, Any]: ...
def simulate_mesh_optics(
    shape: str = "hex",
    r_bottom_mm: float = 3.0,
    r_top_mm: float = 3.0,
    length_mm: float = 20.0,
    crystal: str = "lyso",
    finish: str = "lut_davis",
    lut_profile: str = "polished_esr_air",
    photons: int = 50_000,
    grease: bool = True,
    pde: float = 0.35,
    enable_rayleigh: bool = True,
    seed: int = 2026,
) -> dict[str, Any]: ...
def reconstruct_fbp2d(
    n: int = 64,
    n_angles: int = 90,
    filter: str = "shepp_logan",
) -> dict[str, Any]: ...
def reconstruct_osem2d(
    n: int = 64,
    n_angles: int = 90,
    iterations: int = 20,
    n_subsets: int = 8,
    method: str = "osem",
) -> dict[str, Any]: ...
def reconstruct_muon3d(
    n: int = 24,
    tracks: int = 2000,
    voxel_mm: float = 5.0,
    momentum_mev_c: float = 3000.0,
    iterations: int = 10,
    seed: int = 42,
) -> dict[str, Any]: ...
def spectro_analyze(
    counts: Optional[Sequence[float]] = None,
    isotopes: Optional[Sequence[str]] = None,
    n_channels: int = 2048,
    kev_per_channel: float = 0.75,
    total_peak_counts: float = 200_000.0,
    background_counts: float = 20_000.0,
    compton_counts: float = 20_000.0,
    seed: int = 42,
) -> dict[str, Any]: ...
def daq_trapezoid(
    signal: Sequence[float],
    rise_samples: int = 16,
    flat_top_samples: int = 8,
    fall_samples: int = 16,
) -> list[float]: ...
def daq_dcfd(
    signal: Sequence[float],
    fraction: float = 0.3,
    threshold: float = 0.1,
) -> list[float]: ...
def neutron_scattering(
    e_in_mev: float = 2.0,
    n_chains: int = 50_000,
    seed: int = 42,
) -> list[float]: ...
def neutron_fom(
    neutron_vals: Sequence[float],
    gamma_vals: Sequence[float],
) -> Optional[float]: ...
def hecht_cce(
    z_um: float,
    thick_um: float,
    lambda_e_um: float,
    lambda_h_um: float,
    anode_at_top: bool = True,
) -> float: ...
def compton_edge_kev(energy_kev: float) -> float: ...
def sample_compton_cos_theta(
    energy_kev: float,
    n: int = 1000,
    seed: int = 42,
) -> list[float]: ...
def run_project(
    project_json_or_path: str,
    library_dir: str,
    lod: str = "lod0",
    spice: str = "behavioral",
    events: Optional[int] = None,
) -> dict[str, Any]: ...
def inverse_design(
    energy_kev: float = 511.0,
    max_ctr_ps: float = 150.0,
    max_fwhm_pct: float = 12.0,
    min_efficiency_pct: float = 35.0,
    max_budget_usd: float = 400.0,
    max_length_mm: float = 30.0,
) -> dict[str, Any]: ...
def export_step(
    shape: str = "hex",
    x_mm: float = 6.0,
    y_mm: float = 6.0,
    z_mm: float = 20.0,
    name: str = "DetForge_Crystal",
) -> str: ...
