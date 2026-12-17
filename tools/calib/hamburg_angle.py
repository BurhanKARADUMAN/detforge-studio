"""Print wheel-angle arrays of the matrix file and the corner file (if present). WSL detforge env."""
import sys

import h5py
import numpy as np

for p in sys.argv[1:]:
    with h5py.File(p, "r") as f:
        for tk in list(f["measurements"])[:1]:
            for bk in list(f["measurements"][tk])[:1]:
                g = f["measurements"][tk][bk]["timedelta00"]
                print(p[-30:], "wheel angle" in g)
                if "wheel angle" in g:
                    a = g["wheel angle"][:]
                    print(a[:6], a[-3:], len(a), np.unique(np.diff(a))[:5])
                print([k for k in g if "wheel" in k or "step" in k])
