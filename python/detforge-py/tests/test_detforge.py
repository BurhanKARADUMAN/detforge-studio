import math
import pathlib
import time
import pytest
import detforge

REPO_ROOT = pathlib.Path(__file__).resolve().parents[3]


def test_version():
    assert detforge.version() == "1.0.0"
    assert detforge.__version__ == "1.0.0"


def test_simulate_optics_deterministic_and_fast():
    t0 = time.perf_counter()
    a = detforge.simulate_optics(crystal="lyso", finish="esr", photons=200_000, grease=True, seed=77)
    dt = time.perf_counter() - t0
    b = detforge.simulate_optics(crystal="lyso", finish="esr", photons=200_000, grease=True, seed=77)
    assert a["detected"] == b["detected"]
    assert a["detected"] + a["absorbed"] + a["escaped"] + a["lost"] == a["emitted"] == 200_000
    assert 0.0 < a["lce"] <= 1.0
    assert a["mean_arrival_ns"] > 0.0
    assert dt < 5.0


def test_imaging_fbp_osem_muon():
    fbp = detforge.reconstruct_fbp2d(n=64, n_angles=90, filter="shepp_logan")
    assert len(fbp["image"]) == 64 * 64
    assert math.isfinite(fbp["psnr_db"]) and fbp["psnr_db"] > 10.0

    osem = detforge.reconstruct_osem2d(n=128, n_angles=180, iterations=15, n_subsets=8)
    assert len(osem["image"]) == 128 * 128
    assert osem["psnr_db"] > 20.0

    mu = detforge.reconstruct_muon3d(n=20, tracks=1000, iterations=5)
    assert mu["dims"] == [20, 20, 20]
    assert len(mu["density"]) == 20**3


def test_spectro_analyze_identifies_cs137_co60():
    res = detforge.spectro_analyze(isotopes=["Cs-137", "Co-60"], seed=101)
    assert res["n_channels"] == 2048
    assert len(res["peaks"]) >= 3
    names = [x["name"] for x in res["identifications"][:3]]
    assert "Cs-137" in names or "Co-60" in names


def test_daq_dsp_and_neutron_and_physics_helpers():
    sig = [0.0] * 100 + [math.exp(-i / 30.0) for i in range(400)]
    trap = detforge.daq_trapezoid(sig, rise_samples=16, flat_top_samples=8, fall_samples=16)
    assert len(trap) == len(sig)
    assert max(trap) > 0.3

    trigs = detforge.daq_dcfd(sig, fraction=0.3, threshold=0.1)
    assert len(trigs) >= 1

    chains = detforge.neutron_scattering(e_in_mev=2.0, n_chains=10_000, seed=5)
    assert len(chains) == 10_000
    assert all(0.0 <= e <= 2.0 for e in chains)

    fom = detforge.neutron_fom([0.35 + 0.01 * (i % 5) for i in range(200)], [0.12 + 0.01 * (i % 5) for i in range(200)])
    assert fom is not None and fom > 1.0

    assert math.isclose(detforge.hecht_cce(1.0, 2.0, float("inf"), float("inf")), 1.0, rel_tol=1e-9)
    assert math.isclose(detforge.compton_edge_kev(661.657), 477.33, rel_tol=1e-2)

    cs = detforge.sample_compton_cos_theta(1.0e9, n=1000, seed=1)
    assert len(cs) == 1000 and all(-1.0 <= c <= 1.0 for c in cs)


def test_run_project_full_lod0():
    proj = REPO_ROOT / "examples" / "lyso_sipm_tia.dfproj.json"
    lib = REPO_ROOT / "library"
    rep = detforge.run_project(str(proj), str(lib), lod="lod0", spice="behavioral", events=50_000)
    assert rep["resolved_lod"] == "lod0"


def test_mesh_optics_inverse_design_and_step_export():
    mopt = detforge.simulate_mesh_optics(
        shape="hex",
        crystal="lyso",
        finish="lut_davis",
        lut_profile="polished_esr_air",
        photons=20_000,
        grease=True,
        seed=2026,
    )
    assert mopt["detected"] + mopt["absorbed"] + mopt["escaped"] + mopt["lost"] == 20_000
    assert mopt["lce"] > 0.10

    inv = detforge.inverse_design(
        energy_kev=511.0,
        max_ctr_ps=140.0,
        max_fwhm_pct=12.0,
        min_efficiency_pct=40.0,
        max_budget_usd=350.0,
    )
    assert inv["evaluated_count"] > 500
    assert inv["feasible_count"] > 0
    assert inv["best"]["feasible"] is True
    assert len(inv["pareto_front"]) >= 1

    step = detforge.export_step(shape="hex", x_mm=6.0, z_mm=20.0, name="LYSO_Hex")
    assert step.startswith("ISO-10303-21;")
    assert "FACETED_BREP('LYSO_Hex'" in step
    assert step.strip().endswith("END-ISO-10303-21;")


def test_invalid_inputs_raise_value_error():
    with pytest.raises(ValueError):
        detforge.simulate_optics(crystal="unobtanium")
    with pytest.raises(ValueError):
        detforge.sample_compton_cos_theta(-10.0)
