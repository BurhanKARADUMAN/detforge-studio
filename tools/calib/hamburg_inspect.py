"""Print the HDF5 tree (names, shapes, dtypes, attrs) of a Hamburg file. Run in the WSL detforge env."""
import sys

import h5py

MAX = 60


def main(path):
    n = 0
    with h5py.File(path, "r") as f:
        print("attrs:", {k: (v if not hasattr(v, "shape") or v.size < 8 else "array") for k, v in f.attrs.items()})

        def visit(name, obj):
            nonlocal n
            n += 1
            if n <= MAX:
                print(name, getattr(obj, "shape", ""), getattr(obj, "dtype", ""), list(obj.attrs.keys())[:6])

        f.visititems(visit)
        print("objects:", n)


if __name__ == "__main__":
    main(sys.argv[1])
