#!/usr/bin/env python3
"""Offline unit tests for `silk_gap` in `tools/parts_live_check.py` (DZ.PE.11)."""

import math
import sys
import unittest
from pathlib import Path

TOOLS_DIR = Path(__file__).resolve().parent
if str(TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_DIR))

from parts_live_check import silk_gap  # noqa: E402
from playwright_pcb_e2e import kid, kids, read_sexpr  # noqa: E402


def _fp(*body):
    return read_sexpr("(footprint \"SYN_TEST\"\n" + "\n".join(body) + "\n)")


def _line(x0, y0, x1, y1, w=0.10, layer="F.SilkS"):
    return (
        f'  (fp_line (start {x0:.6f} {y0:.6f}) (end {x1:.6f} {y1:.6f}) '
        f'(stroke (width {w:.6f}) (type solid)) (layer "{layer}"))'
    )


def _circle(cx, cy, rad, w=0.12, layer="F.SilkS"):
    return (
        f'  (fp_circle (center {cx:.6f} {cy:.6f}) (end {cx + rad:.6f} {cy:.6f}) '
        f'(stroke (width {w:.6f}) (type solid)) (layer "{layer}"))'
    )


class SilkGapTests(unittest.TestCase):
    def test_rotated_rect_pad_90_deg(self):
        # 2.0 x 0.4 pad rotated 90 deg -> 0.4 wide (X in [-0.2, 0.2]), 2.0 tall (Y in [-1.0, 1.0])
        pad = '  (pad "1" smd rect (at 0 0 90) (size 2.0 0.4) (layers "F.Cu" "F.Mask"))'
        mod_side = _fp(pad, _line(0.5, -1.0, 0.5, 1.0, w=0.10))
        mod_top = _fp(pad, _line(-0.5, -1.3, 0.5, -1.3, w=0.10))
        self.assertAlmostEqual(silk_gap(mod_side, kid, kids), 0.25, places=5)
        self.assertAlmostEqual(silk_gap(mod_top, kid, kids), 0.25, places=5)

    def test_rotated_rect_pad_45_deg_kicad_ccw_convention(self):
        # KiCad Y-down, +45 deg CCW rotates +X axis toward (+1, -1) / sqrt(2).
        pad = '  (pad "1" smd rect (at 1.0 -2.0 45) (size 2.0 0.4) (layers "F.Cu"))'
        inv_s2 = 1.0 / math.sqrt(2.0)
        # Short segment along major (+45 deg) axis at distance 1.5 from pad center: gap = 1.5 - 1.0 - 0.05 = 0.45
        px, py = 1.0 + 1.5 * inv_s2, -2.0 - 1.5 * inv_s2
        mod_major = _fp(pad, _line(px - 0.1 * inv_s2, py - 0.1 * inv_s2, px + 0.1 * inv_s2, py + 0.1 * inv_s2, w=0.10))
        self.assertAlmostEqual(silk_gap(mod_major, kid, kids), 0.45, places=5)

        # Short segment along minor (-45 deg / +135 deg) axis at distance 1.5: gap = 1.5 - 0.2 - 0.05 = 1.25
        qx, qy = 1.0 + 1.5 * inv_s2, -2.0 + 1.5 * inv_s2
        mod_minor = _fp(pad, _line(qx - 0.1 * inv_s2, qy + 0.1 * inv_s2, qx + 0.1 * inv_s2, qy - 0.1 * inv_s2, w=0.10))
        self.assertAlmostEqual(silk_gap(mod_minor, kid, kids), 1.25, places=5)

    def test_circle_pad_uses_circular_boundary(self):
        # Circle pad r=1.0 at origin; line through (1, -1) with normal (1, -1)/sqrt(2)
        # has closest point at (1, -1), distance sqrt(2) from center -> gap = sqrt(2) - 1.0 - 0.05
        pad = '  (pad "1" thru_hole circle (at 0 0) (size 2.0 2.0) (drill 1.0) (layers "*.Cu" "*.Mask"))'
        mod = _fp(pad, _line(0.5, -1.5, 1.5, -0.5, w=0.10))
        expected = math.sqrt(2.0) - 1.0 - 0.05
        self.assertAlmostEqual(silk_gap(mod, kid, kids), expected, places=5)

    def test_oval_pad_horizontal_vertical_and_rotated(self):
        # Horizontal oval 4.0 x 2.0: semicircular end centered at (1.0, 0.0), r = 1.0.
        # Diagonal line through (2.0, -1.0) has closest distance sqrt(2) to end center.
        pad_h = '  (pad "1" smd oval (at 0 0) (size 4.0 2.0) (layers "F.Cu"))'
        mod_h = _fp(pad_h, _line(1.5, -1.5, 2.5, -0.5, w=0.10))
        self.assertAlmostEqual(silk_gap(mod_h, kid, kids), math.sqrt(2.0) - 1.0 - 0.05, places=5)

        # Vertical oval 1.0 x 3.0 (hh > hw): top end centered at (0, -1.0), r = 0.5.
        pad_v = '  (pad "1" smd oval (at 0 0) (size 1.0 3.0) (layers "F.Cu"))'
        mod_v = _fp(pad_v, _line(0.2, -1.8, 0.8, -1.2, w=0.10))
        self.assertAlmostEqual(silk_gap(mod_v, kid, kids), math.hypot(0.5, 0.5) - 0.5 - 0.05, places=5)

        # Rotated oval 3.0 x 1.0 at 90 deg -> vertical oval with r = 0.5, half-height = 1.5.
        pad_r = '  (pad "1" smd oval (at 0 0 90) (size 3.0 1.0) (layers "F.Cu"))'
        mod_r_side = _fp(pad_r, _line(0.8, -1.0, 0.8, 1.0, w=0.10))
        mod_r_tip = _fp(pad_r, _line(-0.5, -1.8, 0.5, -1.8, w=0.10))
        self.assertAlmostEqual(silk_gap(mod_r_side, kid, kids), 0.25, places=5)
        self.assertAlmostEqual(silk_gap(mod_r_tip, kid, kids), 0.25, places=5)

    def test_no_silent_clamping_inside_pad_core(self):
        # Line passing through pad center must report full negative penetration, not -cut - w/2.
        line_center = _line(-2.0, 0.0, 2.0, 0.0, w=0.12)

        mod_rect = _fp('  (pad "1" smd rect (at 0 0) (size 2.0 1.0) (layers "F.Cu"))', line_center)
        self.assertAlmostEqual(silk_gap(mod_rect, kid, kids), -0.56, places=5)

        mod_rr = _fp(
            '  (pad "1" smd roundrect (at 0 0) (size 2.0 1.0) (roundrect_rratio 0.25) (layers "F.Cu"))',
            line_center,
        )
        self.assertAlmostEqual(silk_gap(mod_rr, kid, kids), -0.56, places=5)

        # Offset inside roundrect core (y = -0.1, distance to nearest edge = 0.4, w/2 = 0.05 -> -0.45)
        mod_rr_off = _fp(
            '  (pad "1" smd roundrect (at 0 0) (size 2.0 1.0) (roundrect_rratio 0.25) (layers "F.Cu"))',
            _line(-0.5, -0.1, 0.5, -0.1, w=0.10),
        )
        self.assertAlmostEqual(silk_gap(mod_rr_off, kid, kids), -0.45, places=5)

        mod_circle = _fp('  (pad "1" smd circle (at 0 0) (size 2.0 2.0) (layers "F.Cu"))', line_center)
        self.assertAlmostEqual(silk_gap(mod_circle, kid, kids), -1.06, places=5)

        mod_oval = _fp('  (pad "1" smd oval (at 0 0) (size 4.0 2.0) (layers "F.Cu"))', line_center)
        self.assertAlmostEqual(silk_gap(mod_oval, kid, kids), -1.06, places=5)

    def test_roundrect_corner_arc_exterior(self):
        # 2.0 x 1.0 roundrect, rratio=0.25 -> rc=0.25, inner core corner at (0.75, -0.25).
        # Line tangent at 45 deg through (1.0, -0.5) has closest point at (1.0, -0.5):
        # distance to core corner = hypot(0.25, 0.25) -> sdf = hypot(0.25, 0.25) - 0.25.
        pad = '  (pad "1" smd roundrect (at 0 0) (size 2.0 1.0) (roundrect_rratio 0.25) (layers "F.Cu"))'
        mod = _fp(pad, _line(0.8, -0.7, 1.2, -0.3, w=0.10))
        expected = math.hypot(0.25, 0.25) - 0.25 - 0.05
        self.assertAlmostEqual(silk_gap(mod, kid, kids), expected, places=5)

    def test_large_radius_fp_circle_within_tolerance(self):
        # Place pad right at alpha = pi/720 (midpoint between samples of the old fixed 720-point circle).
        rad = 50.0
        alpha = math.pi / 720.0
        circ = _circle(0.0, 0.0, rad, w=0.12)

        # Case 1: Pad outside the circle (gap = 50.65 - 0.5 - 50.0 - 0.06 = 0.09 mm)
        px, py = 50.65 * math.cos(alpha), 50.65 * math.sin(alpha)
        pad_out = f'  (pad "1" smd circle (at {px:.6f} {py:.6f}) (size 1.0 1.0) (layers "F.Cu"))'
        self.assertAlmostEqual(silk_gap(_fp(pad_out, circ), kid, kids), 0.09, places=5)

        # Case 2: Large circle intersecting pad at midpoint angle (deepest point at r=50 -> dist 0.1 to center -> sdf -0.4 -> gap -0.46 mm)
        qx, qy = 49.9 * math.cos(alpha), 49.9 * math.sin(alpha)
        pad_in = f'  (pad "1" smd circle (at {qx:.6f} {qy:.6f}) (size 1.0 1.0) (layers "F.Cu"))'
        gap_in = silk_gap(_fp(pad_in, circ), kid, kids)
        self.assertLess(abs(gap_in - (-0.46)), 1e-3)

        # Case 3: Large circle (r=25) passing through center of rotated rect pad at alpha = pi/720
        rad2 = 25.0
        rx, ry = rad2 * math.cos(alpha), rad2 * math.sin(alpha)
        # In KiCad Y-down, tangent direction at +alpha has angle -degrees(alpha)
        pad_rect = f'  (pad "1" smd rect (at {rx:.6f} {ry:.6f} {-math.degrees(alpha):.6f}) (size 2.0 1.0) (layers "F.Cu"))'
        gap_rect = silk_gap(_fp(pad_rect, _circle(0.0, 0.0, rad2, w=0.12)), kid, kids)
        self.assertLess(abs(gap_rect - (-0.56)), 1e-3)

    def test_small_fp_circle_and_layer_filtering(self):
        # Pin-1 dot circle near rect pad
        pad = '  (pad "1" smd rect (at 0 0) (size 1.0 1.0) (layers "F.Cu"))'
        mod = _fp(pad, _circle(0.85, 0.0, 0.15, w=0.12))
        self.assertAlmostEqual(silk_gap(mod, kid, kids), 0.14, places=5)

        # NPTH and B.Cu-only pads are ignored for F.SilkS; non-F.SilkS lines are ignored.
        mod_skip = _fp(
            '  (pad "" np_thru_hole circle (at 0 0) (size 2.0 2.0) (drill 2.0) (layers "*.Cu" "*.Mask"))',
            '  (pad "2" smd rect (at 0 0) (size 2.0 2.0) (layers "B.Cu" "B.Mask"))',
            _line(-1.0, 0.0, 1.0, 0.0, w=0.12, layer="F.SilkS"),
        )
        self.assertTrue(math.isinf(silk_gap(mod_skip, kid, kids)))

        mod_fab_only = _fp(pad, _line(-1.0, 0.0, 1.0, 0.0, w=0.12, layer="F.Fab"))
        self.assertTrue(math.isinf(silk_gap(mod_fab_only, kid, kids)))


if __name__ == "__main__":
    unittest.main()
