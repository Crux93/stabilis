# SPDX-License-Identifier: GPL-3.0-or-later
"""Prototype of the Sony camera model, used to validate the mapping before it
is ported to crates/core.

Coordinates: sensor pixels (x right, y down, origin at the sensor's top-left)
and recorded video pixels (x right, y down). Rays live in the camera frame
(x right, y down, z forward); `R(t)` maps camera rays to world rays.

Mapping of a world ray to a recorded pixel, at the time `t` its sensor row is
read out (conventions follow Gyroflow's Sony implementation, GPL-3.0:
src/core/gyro_source/sony.rs, src/core/stabilization/distortion_models/sony.rs
and src/core/gpu/wgpu_undistort.wgsl at commit d918ab3, © 2021-2024 Adrian
<adrian.eddy at gmail> and Vladimir Pinchuk; rewritten in Python and changed in 2026):

    ray_cam = R(t)ᵀ · ray_world
    u       = lens(ray_cam)                       image point relative to the optical axis, sensor px
    s_phys  = C + Rot(−ρ(t)) · (u − d(t))         IBIS shift d (nm / pitch) and roll ρ (z / 1000 °), shift undone first
    p       = mesh⁻¹(s_phys)                      the camera's forward mesh maps recorded → physical
    p_b     = p − bands(p_y)                      cumulative focal-plane shear
    q       = (p_b − window_origin) · video / window_size

`t` is the readout time of the physical sensor row `s_phys.y`, so the forward
direction iterates; the inverse direction (recorded pixel → ray) is direct.
"""

from __future__ import annotations

import json
from dataclasses import dataclass
from functools import cached_property

import numpy as np
from numerics import NaturalSpline, cardinal_weights, qconj, qfrom_rotvec, qintegrate, qmul, qrotate, qto_rotvec

THETA0 = np.deg2rad(3.0)  # end of the lens curve's linear region


class Lens:
    """Sony lens curve (tag 0xe421): ray angle at N equally spaced image radii, natural cubic spline."""

    def __init__(self, curve: dict, pixel_pitch_m: float):
        self.f_m = curve["focal_length_nm"] * 1e-9
        self.f_px = self.f_m / pixel_pitch_m
        scale = max(curve["coeff_scale"], 1.0)
        angles = np.deg2rad(np.asarray(curve["coeffs"], float) / scale)
        n = len(angles)
        h = curve["effective_sensor_height_nm"] * 1e-9 / n / self.f_m  # knot spacing, normalized radius
        r = np.arange(n + 1) * h
        y = np.concatenate([[0.0], angles])
        self.theta_of_r = NaturalSpline(r, y)
        r_of_theta = NaturalSpline(y, r)
        self.r_lin = float(r_of_theta(THETA0))
        # Dense table for the inverse (angle → radius) beyond the linear region
        rr = np.linspace(self.r_lin, r[-1] * 1.6, 4000)
        self._r_table, self._t_table = rr, self.theta_of_r(rr)

    def theta(self, r: np.ndarray) -> np.ndarray:
        return np.where(r < self.r_lin, THETA0 * r / self.r_lin, self.theta_of_r(r))

    def radius(self, theta: np.ndarray) -> np.ndarray:
        return np.where(theta < THETA0, theta * self.r_lin / THETA0, np.interp(theta, self._t_table, self._r_table))

    def unproject(self, u: np.ndarray) -> np.ndarray:
        """Image points (…, 2) relative to the optical axis, sensor px → unit rays (…, 3)."""
        rn = np.linalg.norm(u, axis=-1) / self.f_px
        th = self.theta(rn)
        with np.errstate(invalid="ignore", divide="ignore"):
            s = np.where(rn > 1e-12, np.sin(th) / (rn * self.f_px), 1.0 / self.f_px)
        return np.concatenate([u * s[..., None], np.cos(th)[..., None]], axis=-1)

    def project(self, ray: np.ndarray) -> np.ndarray:
        """Rays (…, 3) → image points (…, 2) relative to the optical axis, sensor px."""
        rxy = np.linalg.norm(ray[..., :2], axis=-1)
        th = np.arctan2(rxy, ray[..., 2])
        rn = self.radius(th)
        with np.errstate(invalid="ignore", divide="ignore"):
            s = np.where(rxy > 1e-12, rn * self.f_px / rxy, 0.0)
        return ray[..., :2] * s[..., None]


@dataclass
class Mesh:
    """The camera's 9×9 correction mesh: recorded → physical sensor position, deltas in 1/8 px."""

    size: tuple[float, float]
    delta: np.ndarray  # (9, 9, 2): [row j, column i] delta in sensor px

    @classmethod
    def from_record(cls, m: dict) -> Mesh | None:
        nx, ny = m["divisions"]
        raw = np.asarray(m["raw"], float)
        if not raw.any():
            return None
        div = np.asarray(m["divisions_2d"], float)
        total = nx * ny
        delta = np.zeros((ny, nx, 2))
        for j in range(ny):
            for i in range(nx):
                delta[j, i] = raw[total - 1 - (j * nx + i)] / div  # stored in reverse order
        return cls(tuple(m["size"]), delta)

    def forward(self, p: np.ndarray) -> np.ndarray:
        ny, nx, _ = self.delta.shape
        wx = cardinal_weights(nx, self.size[0], p[..., 0].ravel())
        wy = cardinal_weights(ny, self.size[1], p[..., 1].ravel())
        d = np.einsum("nj,jic,ni->nc", wy, self.delta, wx)
        return p + d.reshape(p.shape)

    def inverse(self, s: np.ndarray, iterations: int = 6) -> np.ndarray:
        p = s.copy()
        for _ in range(iterations):
            p = p + (s - self.forward(p))
        return p


@dataclass
class Bands:
    """Focal-plane table (tag 0xe423): per-band shear in px per sensor row, applied cumulatively down the sensor."""

    height: float
    shear: np.ndarray  # (8, 2)

    @classmethod
    def from_record(cls, b: dict, sensor_h: float) -> Bands | None:
        v = np.asarray(b["values"], float)
        if len(v) != 8 or not v.any():
            return None
        height = b["unk2"] if b["unk2"] > 0 else sensor_h / 8
        return cls(float(height), v / 32768.0)

    def shift(self, y: np.ndarray) -> np.ndarray:
        k = np.clip(np.floor(y / self.height), 0, 7).astype(int)
        full = np.concatenate([[[0.0, 0.0]], np.cumsum(self.shear * self.height, axis=0)])  # shift at band starts
        return full[k] + self.shear[k] * (y - k * self.height)[..., None]


class SonyClip:
    def __init__(self, dump_path: str, axes: np.ndarray | None = None, use=None):
        d = json.load(open(dump_path))
        self.frames = d["frames"]
        self.camera = d.get("camera_model")
        self.lens_name = d.get("lens_model")
        f0 = self.frames[0]
        im = f0["imager"]
        self.sensor = np.asarray(im["sensor_px"], float)
        pitch_unit = im.get("pitch_unit") or 1_000_000_000
        self.pitch_nm = im["pixel_pitch"][0] * 1e9 / pitch_unit
        self.centre = self.sensor / 2.0
        self.video = np.array([3840.0, 2160.0])
        # Which parts of the model are switched on (for the ablation ladder)
        self.use = {"rs": True, "ibis": True, "roll": True, "window": True, "mesh": True, "bands": True, "lens": True}
        if use:
            self.use.update(use)
        self.axes = np.eye(3) if axes is None else np.asarray(axes, float)
        self.time_offset_ms = 0.0
        self.readout_scale = 1.0
        self.roll_scale = 1.0
        self.mesh_swapped = False  # experiment: treat the mesh as physical → recorded
        self.meta_shift = 0  # experiment: take window/mesh/bands from frame n + meta_shift
        self.ibis_offset_ms = 0.0  # experiment: IBIS clock relative to the gyro clock

    # ------------------------------------------------------------------ per-frame records

    def frame_time(self, n: int) -> float:
        return self.frames[n]["timestamp_ms"]

    def row_time(self, n: int, y_sensor: np.ndarray) -> np.ndarray:
        """Readout time (ms) of physical sensor rows of frame n."""
        im = self.frames[n]["imager"]
        t0 = self.frame_time(n) + im["first_frame_ts_ms"] - im["exposure_ms"] / 2 + self.time_offset_ms
        if not self.use["rs"]:
            y_sensor = np.full_like(y_sensor, self.sensor[1] / 2)
        return t0 + im["readout_ms"] * self.readout_scale * y_sensor / self.sensor[1]

    @cached_property
    def lenses(self) -> list[Lens]:
        pitch_m = self.pitch_nm * 1e-9
        return [Lens(f["lens_curve"], pitch_m) for f in self.frames]

    @cached_property
    def meshes(self) -> list[Mesh | None]:
        return [Mesh.from_record(f["mesh"]) if f.get("mesh") else None for f in self.frames]

    @cached_property
    def bands(self) -> list[Bands | None]:
        return [Bands.from_record(f["bands"], self.sensor[1]) if f.get("bands") else None for f in self.frames]

    # ------------------------------------------------------------------ time series

    @cached_property
    def gyro(self) -> tuple[np.ndarray, np.ndarray]:
        """Gyro sample times (ms) and angular velocity in raw sensor axes (rad/s)."""
        ts, ws = [], []
        for f in self.frames:
            g = f.get("gyro")
            if not g:
                continue
            raw = np.asarray(g["samples"], float)
            if g.get("zero_offset"):
                raw = raw - np.asarray(g["zero_offset"], float)
            w = raw / g["counts_per_unit"]
            if not g["si_unit"]:
                w = np.deg2rad(w)
            ts.append(f["timestamp_ms"] + g["offset_ms"] + np.arange(len(raw)) * 1000.0 / g["rate_hz"])
            ws.append(w)
        t, w = np.concatenate(ts), np.concatenate(ws)
        order = np.argsort(t, kind="stable")
        return t[order], w[order]

    def orientation_series(self) -> tuple[np.ndarray, np.ndarray]:
        """Integrated camera orientation (camera → world quaternions) at every gyro sample."""
        t, w = self.gyro
        w = w @ self.axes.T
        dt = np.diff(t, prepend=t[0]) / 1000.0
        return t, qintegrate(w, dt)

    @cached_property
    def _orientation(self):
        return self.orientation_series()

    def reset_orientation(self):
        self.__dict__.pop("_orientation", None)

    def R(self, t: np.ndarray) -> np.ndarray:
        """Camera orientation quaternions at times t (ms), interpolated between gyro samples."""
        ts, qs = self._orientation
        t = np.clip(np.asarray(t, float), ts[0], ts[-1])
        k = np.clip(np.searchsorted(ts, t) - 1, 0, len(ts) - 2)
        a = ((t - ts[k]) / np.maximum(ts[k + 1] - ts[k], 1e-9))[..., None]
        q0, q1 = qs[k], qs[k + 1]
        rel = qto_rotvec(qmul(qconj(q0), q1))
        return qmul(q0, qfrom_rotvec(rel * a))

    @cached_property
    def ibis(self) -> tuple[np.ndarray, np.ndarray, np.ndarray]:
        """IBIS sample times (ms), shift (px) and roll (rad)."""
        ts, xy, roll = [], [], []
        for f in self.frames:
            shift, rot = f.get("ibis_shift") or [], f.get("ibis_roll") or []
            for i, s in enumerate(shift):
                ts.append(f["timestamp_ms"] + s["t"] / 1000.0)
                xy.append((s["x"] / self.pitch_nm, s["y"] / self.pitch_nm))
                roll.append(np.deg2rad(rot[i]["z"] / 1000.0) if i < len(rot) else 0.0)
        if not ts:
            z = np.zeros(1)
            return z, np.zeros((1, 2)), z
        t = np.asarray(ts)
        order = np.argsort(t, kind="stable")
        t, xy, roll = t[order], np.asarray(xy)[order], np.asarray(roll)[order]
        keep = np.concatenate([[True], np.diff(t) > 1e-6])
        return t[keep], xy[keep], roll[keep]

    def ibis_at(self, t: np.ndarray) -> tuple[np.ndarray, np.ndarray]:
        ti, xy, roll = self.ibis
        if not self.use["ibis"] or len(ti) < 2:
            return np.zeros(np.shape(t) + (2,)), np.zeros(np.shape(t))
        t = np.asarray(t) + self.ibis_offset_ms
        d = np.stack([np.interp(t, ti, xy[:, 0]), np.interp(t, ti, xy[:, 1])], axis=-1)
        r = np.interp(t, ti, roll) * self.roll_scale if self.use["roll"] else np.zeros(np.shape(t))
        return d, r

    # ------------------------------------------------------------------ camera warp

    def _meta(self, n: int) -> int:
        return int(np.clip(n + self.meta_shift, 0, len(self.frames) - 1))

    def window(self, n: int) -> tuple[np.ndarray, np.ndarray]:
        im = self.frames[self._meta(n)]["imager"]
        if not self.use["window"]:
            size = np.asarray(im["window_size"], float)
            return (self.sensor - size) / 2, size
        return np.asarray(im["window_origin"], float), np.asarray(im["window_size"], float)

    def recorded_to_physical(self, n: int, q: np.ndarray) -> np.ndarray:
        origin, size = self.window(n)
        p_b = origin + q * size / self.video
        p = p_b
        bands = self.bands[self._meta(n)] if self.use["bands"] else None
        if bands is not None:
            p = p_b + bands.shift(p_b[..., 1])
            p = p_b + bands.shift(p[..., 1])
        mesh = self.meshes[self._meta(n)] if self.use["mesh"] else None
        if mesh is None:
            return p
        return mesh.inverse(p) if self.mesh_swapped else mesh.forward(p)

    def physical_to_recorded(self, n: int, s: np.ndarray) -> np.ndarray:
        mesh = self.meshes[self._meta(n)] if self.use["mesh"] else None
        if mesh is None:
            p = s
        else:
            p = mesh.forward(s) if self.mesh_swapped else mesh.inverse(s)
        bands = self.bands[self._meta(n)] if self.use["bands"] else None
        if bands is not None:
            p = p - bands.shift(p[..., 1])
        origin, size = self.window(n)
        return (p - origin) * self.video / size

    # ------------------------------------------------------------------ rays

    def _lens(self, n: int) -> Lens:
        return self.lenses[n]

    def _unproject(self, n: int, u: np.ndarray) -> np.ndarray:
        if self.use["lens"]:
            return self._lens(n).unproject(u)
        f = self._lens(n).f_px
        ray = np.concatenate([u / f, np.ones(u.shape[:-1] + (1,))], axis=-1)
        return ray / np.linalg.norm(ray, axis=-1, keepdims=True)

    def _project(self, n: int, ray: np.ndarray) -> np.ndarray:
        if self.use["lens"]:
            return self._lens(n).project(ray)
        return ray[..., :2] / ray[..., 2:3] * self._lens(n).f_px

    def recorded_to_world(self, n: int, q: np.ndarray) -> np.ndarray:
        s = self.recorded_to_physical(n, q)
        t = self.row_time(n, s[..., 1])
        d, rho = self.ibis_at(t)
        c, si = np.cos(rho), np.sin(rho)
        v = s - self.centre
        u = np.stack([c * v[..., 0] - si * v[..., 1], si * v[..., 0] + c * v[..., 1]], axis=-1) + d
        ray = self._unproject(n, u)
        return qrotate(self.R(t), ray)

    def world_to_recorded(self, n: int, ray_w: np.ndarray, iterations: int = 3) -> np.ndarray:
        y = np.full(ray_w.shape[:-1], self.sensor[1] / 2)
        s = None
        for _ in range(iterations):
            t = self.row_time(n, y)
            ray_c = qrotate(qconj(self.R(t)), ray_w)
            u = self._project(n, ray_c)
            d, rho = self.ibis_at(t)
            w = u - d
            c, si = np.cos(-rho), np.sin(-rho)
            s = self.centre + np.stack([c * w[..., 0] - si * w[..., 1], si * w[..., 0] + c * w[..., 1]], axis=-1)
            y = s[..., 1]
        return self.physical_to_recorded(n, s)
