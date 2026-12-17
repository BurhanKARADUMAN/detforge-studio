#!/usr/bin/env python3
"""Read-only, bounded-memory HDF5 schema & condition dumper for Hamburg #1.

Inspects `corner_*.h5` and `matrix_*.h5` under `target/hamburg/` without ever loading
large datasets into RAM (only reads metadata: group hierarchy, dataset shapes/dtypes/
chunks/compression/attributes, 0-D scalars, and tiny head/tail slices of 1-D arrays).
Explicitly refuses holdout dataset #2 (`uhh_sipm_systematic`, record 18576).

Usage (WSL detforge env):
    python -I tools/calib/hamburg_schema_dump.py target/hamburg docs/calibration/hamburg_h5_schema.json
"""

import glob
import json
import os
import re
import sys

import h5py
import numpy as np

INDEX_RE = re.compile(r"(temperature|biasvoltage|timedelta)\d+")
HOLDOUT_TOKENS = ("systematic", "18576", "gain_results_pm1125")


def json_safe(val):
    if isinstance(val, (bytes, bytearray)):
        return val.decode("utf-8", errors="replace")
    if isinstance(val, np.bytes_):
        return val.decode("utf-8", errors="replace")
    if isinstance(val, np.generic):
        return json_safe(val.item())
    if isinstance(val, np.ndarray):
        if val.size <= 16:
            return [json_safe(x) for x in val.ravel().tolist()]
        return {"ndarray_shape": list(val.shape), "dtype": str(val.dtype)}
    if isinstance(val, float):
        return None if not np.isfinite(val) else val
    if isinstance(val, (int, str, bool)) or val is None:
        return val
    if isinstance(val, (list, tuple)):
        return [json_safe(x) for x in val[:16]]
    return str(val)


def safe_attrs(obj):
    out = {}
    for k, v in obj.attrs.items():
        out[str(k)] = json_safe(v)
    return out


def safe_sample(ds):
    """Read at most a handful of scalar values; never materialize a large dataset."""
    shape = ds.shape
    if shape == ():
        try:
            return json_safe(ds[()])
        except Exception as exc:
            return {"read_error": str(exc)}
    if len(shape) == 1:
        n = shape[0]
        if n == 0:
            return []
        try:
            if n <= 32:
                return json_safe(ds[:])
            return {
                "head": json_safe(ds[:3]),
                "tail": json_safe(ds[-2:]),
                "len": int(n),
            }
        except Exception as exc:
            return {"read_error": str(exc)}
    # Multi-dimensional array: read only a single tiny corner slice [0, ..., :4]
    if any(dim == 0 for dim in shape):
        return {"empty_shape": list(shape)}
    try:
        idx = tuple([0] * (len(shape) - 1) + [slice(0, min(4, shape[-1]))])
        return {
            "corner_slice_0": json_safe(ds[idx]),
            "ndim": len(shape),
        }
    except Exception as exc:
        return {"read_error": str(exc)}


def inspect_file(path):
    base = os.path.basename(path)
    low = base.lower()
    if any(tok in low for tok in HOLDOUT_TOKENS):
        raise RuntimeError(f"Refusing to read holdout #2 file: {base}")

    info = {
        "file": base,
        "size_bytes": os.path.getsize(path),
        "root_attrs": {},
        "top_keys": [],
        "total_groups": 0,
        "total_datasets": 0,
        "groups_depth_le_3": [],
        "dataset_templates": {},
        "conditions": [],
    }

    with h5py.File(path, "r") as f:
        info["root_attrs"] = safe_attrs(f)
        info["top_keys"] = sorted(list(f.keys()))
        templates = {}

        def visit(name, obj):
            if isinstance(obj, h5py.Group):
                info["total_groups"] += 1
                if name.count("/") <= 3:
                    info["groups_depth_le_3"].append(name)
                return
            if not isinstance(obj, h5py.Dataset):
                return
            info["total_datasets"] += 1
            tmpl = INDEX_RE.sub(r"\1<N>", name)
            n_elems = int(np.prod(obj.shape)) if obj.shape else 1
            itemsize = int(getattr(obj.dtype, "itemsize", 0) or 0)
            approx_bytes = n_elems * itemsize
            shape_list = list(obj.shape)
            dtype_str = str(obj.dtype)
            chunks = list(obj.chunks) if obj.chunks is not None else None

            if tmpl not in templates:
                templates[tmpl] = {
                    "count": 0,
                    "example_path": name,
                    "shapes": [],
                    "dtypes": [],
                    "chunks": chunks,
                    "compression": obj.compression,
                    "approx_max_bytes": 0,
                    "attrs": safe_attrs(obj),
                    "sample": safe_sample(obj),
                }
            rec = templates[tmpl]
            rec["count"] += 1
            if shape_list not in rec["shapes"] and len(rec["shapes"]) < 8:
                rec["shapes"].append(shape_list)
            if dtype_str not in rec["dtypes"] and len(rec["dtypes"]) < 4:
                rec["dtypes"].append(dtype_str)
            if approx_bytes > rec["approx_max_bytes"]:
                rec["approx_max_bytes"] = approx_bytes

        f.visititems(visit)
        info["dataset_templates"] = dict(sorted(templates.items()))

        if "measurements" in f and isinstance(f["measurements"], h5py.Group):
            meas = f["measurements"]
            for tk in sorted(meas.keys()):
                tg = meas[tk]
                if not isinstance(tg, h5py.Group):
                    continue
                for bk in sorted(tg.keys()):
                    bg = tg[bk]
                    if not isinstance(bg, h5py.Group):
                        continue
                    for dk in sorted(bg.keys()):
                        dg = bg[dk]
                        if not isinstance(dg, h5py.Group):
                            continue
                        cond = {
                            "path": f"measurements/{tk}/{bk}/{dk}",
                            "children": sorted(list(dg.keys())),
                        }
                        for key in ("temperature", "biasvoltage", "timedelta"):
                            if key in dg and isinstance(dg[key], h5py.Dataset) and dg[key].shape == ():
                                cond[key] = json_safe(dg[key][()])
                        info["conditions"].append(cond)

    return info


def main(hdir, out_json):
    h5_paths = sorted(glob.glob(os.path.join(hdir, "*.h5")))
    if not h5_paths:
        sys.exit(f"No .h5 files found under {hdir}")
    out = {
        "schema": "detforge.hamburg.h5_schema/v1",
        "dataset": "uhh_sipm_single_step",
        "doi": "10.25592/uhhfdm.18483",
        "license": "CC-BY-4.0",
        "note": "Read-only bounded-memory metadata dump; holdout #2 (uhh_sipm_systematic) is refused.",
        "files": [inspect_file(p) for p in h5_paths],
    }
    os.makedirs(os.path.dirname(os.path.abspath(out_json)), exist_ok=True)
    with open(out_json, "w", encoding="utf-8", newline="\n") as fh:
        json.dump(out, fh, indent=2, ensure_ascii=False)
        fh.write("\n")
    for entry in out["files"]:
        print(
            entry["file"],
            f"size={entry['size_bytes']} B",
            f"groups={entry['total_groups']}",
            f"datasets={entry['total_datasets']}",
            f"templates={len(entry['dataset_templates'])}",
            f"conditions={len(entry['conditions'])}",
        )


if __name__ == "__main__":
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    main(sys.argv[1], sys.argv[2])
