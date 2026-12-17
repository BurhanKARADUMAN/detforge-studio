"""Quick look at the Hamburg #1 corner file: photocurrent vs wheel transmission. WSL detforge env."""
import sys

import h5py
import numpy as np

path, wheel = sys.argv[1], sys.argv[2]
w = np.loadtxt(wheel)
print("wheel", w.shape, w[:3, 1], w[-3:, 1])
with h5py.File(path, "r") as f:
    g = f["measurements/temperature00/biasvoltage01/timedelta00"]
    print({k: float(g[k][()]) for k in ("biasvoltage", "temperature", "timedelta")})
    print("integration step", g["integration step"][:])
    cur = g["current/laser only mean"][:]
    err = g["current/laser only std"][:]
    led = float(g["current/led only mean"][()])
    print("led only", led)
    for i in (0, 1, 50, 100, 150, 200, 250, 260):
        print(i, w[i, 1], cur[i], err[i])
    pa = g["peakamp laser only"]
    print("peakamp[0] mean", float(np.mean(pa[0])), "peakamp[260] mean", float(np.mean(pa[260])))
    print("tagger[0]", g["tagger laser only"][0][:5])
    print("scale", g["oscilloscope scale"][:3])
