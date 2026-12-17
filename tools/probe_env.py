#!/usr/bin/env python3
"""
DetForge Studio — Hardware & Multiphysics Solver Probe.
Detects CPU/RAM capacity and installed physics/CAD/SPICE backends across
Windows PATH, common installation folders, Conda environments, and WSL2.
Zero external dependencies (Python 3 standard library only).
"""
import ctypes
import glob
import json
import os
import platform
import shutil
import subprocess
from pathlib import Path


def get_ram_gb():
    if os.name == "nt":
        class MEMORYSTATUSEX(ctypes.Structure):
            _fields_ = [
                ("dwLength", ctypes.c_ulong),
                ("dwMemoryLoad", ctypes.c_ulong),
                ("ullTotalPhys", ctypes.c_ulonglong),
                ("ullAvailPhys", ctypes.c_ulonglong),
                ("ullTotalPageFile", ctypes.c_ulonglong),
                ("ullAvailPageFile", ctypes.c_ulonglong),
                ("ullTotalVirtual", ctypes.c_ulonglong),
                ("ullAvailVirtual", ctypes.c_ulonglong),
                ("ullAvailExtendedVirtual", ctypes.c_ulonglong),
            ]

        st = MEMORYSTATUSEX()
        st.dwLength = ctypes.sizeof(MEMORYSTATUSEX)
        if ctypes.windll.kernel32.GlobalMemoryStatusEx(ctypes.byref(st)):
            return (
                round(st.ullTotalPhys / (1024 ** 3), 2),
                round(st.ullAvailPhys / (1024 ** 3), 2),
            )
    else:
        try:
            mem = {}
            for ln in Path("/proc/meminfo").read_text().splitlines():
                k, v = ln.split(":", 1)
                mem[k.strip()] = int(v.strip().split()[0])
            tot = round(mem.get("MemTotal", 0) / (1024 ** 2), 2)
            avail = round(mem.get("MemAvailable", 0) / (1024 ** 2), 2)
            return tot, avail
        except Exception:
            pass
    return None, None


def run_cmd(cmd, timeout=8):
    try:
        cp = subprocess.run(
            cmd,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            timeout=timeout,
            shell=False,
        )
        raw = cp.stdout if cp.stdout else cp.stderr
        text = raw.replace(b"\x00", b"").decode("utf-8", errors="ignore").strip()
        return cp.returncode == 0, text
    except Exception as exc:
        return False, str(exc)


def probe_windows_tools():
    checks = {
        "git": ["git"],
        "rust_cargo": ["cargo"],
        "python": ["python", "py"],
        "node": ["node"],
        "cmake": ["cmake"],
        "cpp_compiler": ["g++", "clang++", "cl"],
        "geant4": ["geant4-config"],
        "root": ["root", "root-config"],
        "ngspice": ["ngspice", "ngspice_con"],
        "ltspice": ["LTspice", "XVIIx64"],
        "kicad": ["kicad-cli"],
        "freecad": ["FreeCADCmd", "freecadcmd"],
        "gmsh": ["gmsh"],
        "elmer": ["ElmerSolver"],
        "comsol": ["comsol"],
        "docker": ["docker"],
        "wsl": ["wsl"],
        "conda_mamba": ["mamba", "conda"],
    }
    found = {}
    for label, binaries in checks.items():
        hit = None
        for b in binaries:
            p = shutil.which(b)
            if p:
                hit = p
                break
        found[label] = hit
    return found


def probe_common_windows_dirs():
    if os.name != "nt":
        return {}
    home = str(Path.home())
    patterns = {
        "geant4_dirs": [
            "C:/geant4*", "C:/Geant4*", "C:/Program Files/Geant4*",
            f"{home}/geant4*", f"{home}/Geant4*",
        ],
        "root_dirs": [
            "C:/root*", "C:/ROOT*", "C:/Program Files/root*",
            f"{home}/root*",
        ],
        "ngspice_dirs": [
            "C:/Spice64*", "C:/ngspice*", "C:/Program Files/ngspice*",
            f"{home}/ngspice*",
        ],
        "ltspice_dirs": [
            "C:/Program Files/ADI/LTspice*", "C:/Program Files/LTC/LTspice*",
            f"{home}/AppData/Local/Programs/ADI/LTspice*",
        ],
        "kicad_dirs": ["C:/Program Files/KiCad/*"],
        "freecad_dirs": ["C:/Program Files/FreeCAD*"],
        "comsol_dirs": ["C:/Program Files/COMSOL/*"],
        "elmer_dirs": ["C:/Program Files/Elmer*"],
    }
    results = {}
    for key, pats in patterns.items():
        hits = []
        for pat in pats:
            hits.extend(glob.glob(pat))
        if hits:
            results[key] = sorted(set(hits))
    return results


def probe_wsl():
    if os.name != "nt" or not shutil.which("wsl"):
        return {"available": False, "distros": [], "tools": {}}

    ok, out = run_cmd(["wsl", "-l", "-q"], timeout=8)
    distros = [ln.strip() for ln in out.splitlines() if ln.strip()] if ok else []
    if not distros:
        return {"available": True, "distros": [], "tools": {}}

    # Probe inside default WSL distro without modifying anything
    bash_probe = (
        "for t in geant4-config root-config root ngspice gmsh ElmerSolver freecadcmd kicad-cli cmake g++ python3 cargo; do "
        "p=$(command -v $t 2>/dev/null || true); "
        "echo \"$t=$p\"; "
        "done; "
        "echo '---SEARCH---'; "
        "find /opt /usr/local \"$HOME\" -maxdepth 3 \\( -iname '*geant4*' -o -iname '*root*' -o -iname '*ngspice*' \\) 2>/dev/null | head -n 25"
    )
    ok_p, p_out = run_cmd(["wsl", "-e", "bash", "-lc", bash_probe], timeout=12)
    wsl_tools = {}
    wsl_hints = []
    if ok_p:
        in_search = False
        for ln in p_out.splitlines():
            if ln.strip() == "---SEARCH---":
                in_search = True
                continue
            if not in_search and "=" in ln:
                k, v = ln.split("=", 1)
                wsl_tools[k.strip()] = v.strip() or None
            elif in_search and ln.strip():
                wsl_hints.append(ln.strip())

    return {
        "available": True,
        "distros": distros,
        "tools": wsl_tools,
        "path_hints": wsl_hints,
    }


def probe_analysis(wsl_info):
    """Interpreters for DetForge analysis scripts (read by df-analysis::script::ScriptEnv).

    Python: the `detforge` conda env from tools/setup_analysis_env.sh; ROOT: `root` in WSL.
    """
    out = {}
    if not wsl_info.get("available"):
        return out
    cmd = (
        "for c in \"${DETFORGE_CONDA_PREFIX:-$HOME/miniforge3}/envs/detforge/bin/python\" "
        "\"$HOME/mambaforge/envs/detforge/bin/python\" \"$HOME/anaconda3/envs/detforge/bin/python\"; do "
        "[ -x \"$c\" ] && PYTHONNOUSERSITE=1 \"$c\" -c 'import numpy, scipy, pandas, matplotlib' 2>/dev/null "
        "&& { echo \"python=$c\"; break; }; done; "
        "echo \"root=$(command -v root 2>/dev/null)\""
    )
    ok, text = run_cmd(["wsl", "-e", "bash", "-lc", cmd], timeout=30)
    if ok or text:
        for ln in text.splitlines():
            if "=" in ln:
                k, v = ln.split("=", 1)
                if v.strip():
                    out[k.strip()] = v.strip()
    return out


def recommend_fidelity(cores, ram_gb, win_tools, wsl_info):
    has_g4 = bool(win_tools.get("geant4") or wsl_info.get("tools", {}).get("geant4-config"))
    has_spice = bool(win_tools.get("ngspice") or wsl_info.get("tools", {}).get("ngspice"))
    if ram_gb is not None and ram_gb >= 24 and cores >= 8 and has_g4 and has_spice:
        return "LOD-2/3 (High Detail / Full Optical + SPICE)"
    if ram_gb is not None and ram_gb >= 12 and has_g4:
        return "LOD-1 (Laptop Balanced: Geant4 E_dep + SPICE Subset)"
    return "LOD-0 (Fast Preview — install/link Geant4 & ngspice for LOD-1+)"


def main():
    cores = os.cpu_count() or 1
    total_ram, avail_ram = get_ram_gb()
    win_tools = probe_windows_tools()
    win_dirs = probe_common_windows_dirs()
    wsl_info = probe_wsl()

    profile = {
        "hardware": {
            "os": f"{platform.system()} {platform.release()}",
            "cpu_logical_cores": cores,
            "ram_total_gb": total_ram,
            "ram_available_gb": avail_ram,
            "recommended_fidelity": recommend_fidelity(cores, total_ram, win_tools, wsl_info),
        },
        "windows_path_tools": win_tools,
        "windows_detected_dirs": win_dirs,
        "wsl2": wsl_info,
    }
    analysis = probe_analysis(wsl_info)
    if analysis:
        profile["analysis"] = analysis

    out_path = Path("env_profile.json")
    out_path.write_text(json.dumps(profile, indent=2) + "\n", encoding="utf-8")

    print("=== DETFORGE STUDIO — DONANIM & MOTOR PROFILI ===")
    hw = profile["hardware"]
    print(f"OS: {hw['os']} | CPU: {hw['cpu_logical_cores']} mantiksal cekirdek | RAM: {hw['ram_total_gb']} GB (Bos: {hw['ram_available_gb']} GB)")
    print(f"Onerilen Detay Seviyesi: {hw['recommended_fidelity']}\n")

    print("[Windows PATH]")
    for k, v in win_tools.items():
        mark = "OK  " if v else "YOK "
        print(f"  [{mark}] {k:<14} -> {v or '-'}")

    if win_dirs:
        print("\n[Windows Klasor Taramasi]")
        for k, vals in win_dirs.items():
            print(f"  {k}: {', '.join(vals)}")

    print("\n[WSL2 Durumu]")
    print(f"  Distrolar: {wsl_info['distros'] or 'Yok'}")
    if wsl_info["tools"]:
        for k, v in wsl_info["tools"].items():
            if v:
                print(f"  [WSL OK] {k:<14} -> {v}")
    print("\n[Analiz ortami]")
    print(f"  Python : {analysis.get('python') or 'YOK (wsl -e bash tools/setup_analysis_env.sh)'}")
    print(f"  ROOT   : {analysis.get('root') or 'YOK'}")
    if wsl_info.get("path_hints"):
        print("  [WSL Klasor Ipuclari]")
        for h in wsl_info["path_hints"][:12]:
            print(f"    - {h}")


if __name__ == "__main__":
    main()