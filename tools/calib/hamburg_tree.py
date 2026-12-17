"""List groups (no datasets) of an HDF5 file down to depth 4, and the dataset names of the first leaf group. WSL detforge env."""
import sys

import h5py

with h5py.File(sys.argv[1], "r") as f:
    first = [None]

    def visit(name, obj):
        if isinstance(obj, h5py.Group) and name.count("/") <= 3:
            print(name)
        if isinstance(obj, h5py.Dataset) and first[0] is None:
            first[0] = name.rsplit("/", 1)[0]

    f.visititems(visit)
    g = f[first[0]]
    print("leaf", first[0])
    for k in g:
        o = g[k]
        print(" ", k, getattr(o, "shape", ""))
    for k in ("biasvoltage", "temperature", "timedelta"):
        if k in g:
            print(k, float(g[k][()]))
