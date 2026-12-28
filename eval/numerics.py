# SPDX-License-Identifier: GPL-3.0-or-later
"""Small numpy-only numerics for the prototypes (SciPy's macOS wheels do not load on macOS 27).

- NaturalSpline: natural cubic spline, continued linearly with the end slopes outside the knots
  (the behaviour of Sony's lens curve and of Gyroflow's mesh splines: GPL-3.0,
  src/core/gyro_source/splines.rs at commit d918ab3).
- Quaternions as (..., 4) arrays in (w, x, y, z) order.
"""

from __future__ import annotations

import numpy as np


class NaturalSpline:
    """Natural cubic spline through (x, y); y may carry extra trailing dimensions."""

    def __init__(self, x: np.ndarray, y: np.ndarray):
        x = np.asarray(x, float)
        y = np.asarray(y, float)
        n = len(x) - 1
        h = np.diff(x)
        m = np.zeros_like(y)
        if n >= 2:
            a = np.zeros((n - 1, n - 1))
            for i in range(n - 1):
                a[i, i] = 2.0 * (h[i] + h[i + 1])
                if i > 0:
                    a[i, i - 1] = h[i]
                if i < n - 2:
                    a[i, i + 1] = h[i + 1]
            slope = np.diff(y, axis=0) / h.reshape((-1,) + (1,) * (y.ndim - 1))
            rhs = 6.0 * (slope[1:] - slope[:-1])
            m[1:-1] = np.linalg.solve(a, rhs.reshape(n - 1, -1)).reshape(rhs.shape)
        self.x, self.y, self.m, self.h = x, y, m, h

    def _segment(self, i):
        shape = (-1,) + (1,) * (self.y.ndim - 1)
        h = self.h[i].reshape(shape)
        y0, y1, m0, m1 = self.y[i], self.y[i + 1], self.m[i], self.m[i + 1]
        b = (y1 - y0) / h - h * (2.0 * m0 + m1) / 6.0
        return y0, b, m0 / 2.0, (m1 - m0) / (6.0 * h), h

    def __call__(self, xq: np.ndarray) -> np.ndarray:
        xq = np.asarray(xq, float)
        flat = xq.ravel()
        n = len(self.x) - 1
        i = np.clip(np.searchsorted(self.x, flat, side="right") - 1, 0, n - 1)
        y0, b, c, d, h = self._segment(i)
        shape = (-1,) + (1,) * (self.y.ndim - 1)
        t = (flat - self.x[i]).reshape(shape)
        tc = np.clip(t, 0.0, h)
        value = y0 + (b + (c + d * tc) * tc) * tc
        slope = b + (2.0 * c + 3.0 * d * tc) * tc
        out = value + slope * (t - tc)  # linear continuation outside the knots
        return out.reshape(xq.shape + self.y.shape[1:])


def cardinal_weights(n: int, length: float, x: np.ndarray) -> np.ndarray:
    """Weights (len(x) × n) of a natural cubic spline through n uniform knots over [0, length]."""
    return NaturalSpline(np.linspace(0.0, length, n), np.eye(n))(np.asarray(x, float).ravel())


# ---------------------------------------------------------------- quaternions (w, x, y, z)

def qmul(a: np.ndarray, b: np.ndarray) -> np.ndarray:
    aw, ax, ay, az = np.moveaxis(a, -1, 0)
    bw, bx, by, bz = np.moveaxis(b, -1, 0)
    return np.stack([
        aw * bw - ax * bx - ay * by - az * bz,
        aw * bx + ax * bw + ay * bz - az * by,
        aw * by - ax * bz + ay * bw + az * bx,
        aw * bz + ax * by - ay * bx + az * bw,
    ], axis=-1)


def qconj(q: np.ndarray) -> np.ndarray:
    return q * np.array([1.0, -1.0, -1.0, -1.0])


def qrotate(q: np.ndarray, v: np.ndarray) -> np.ndarray:
    """Rotates vectors v (..., 3) by unit quaternions q (..., 4)."""
    w = q[..., :1]
    u = q[..., 1:]
    t = 2.0 * np.cross(u, v)
    return v + w * t + np.cross(u, t)


def qfrom_rotvec(v: np.ndarray) -> np.ndarray:
    v = np.asarray(v, float)
    theta = np.linalg.norm(v, axis=-1, keepdims=True)
    half = theta / 2.0
    with np.errstate(invalid="ignore", divide="ignore"):
        k = np.where(theta > 1e-12, np.sin(half) / theta, 0.5 - theta**2 / 48.0)
    return np.concatenate([np.cos(half), v * k], axis=-1)


def qto_rotvec(q: np.ndarray) -> np.ndarray:
    q = np.where(q[..., :1] < 0, -q, q)
    s = np.linalg.norm(q[..., 1:], axis=-1, keepdims=True)
    theta = 2.0 * np.arctan2(s, q[..., :1])
    with np.errstate(invalid="ignore", divide="ignore"):
        k = np.where(s > 1e-12, theta / s, 2.0)
    return q[..., 1:] * k


def qintegrate(w: np.ndarray, dt: np.ndarray) -> np.ndarray:
    """Orientation after each body-rate sample: q_k = q_{k-1} ⊗ exp(w_k·dt_k), q_0 from identity."""
    steps = qfrom_rotvec(w * dt[:, None])
    out = np.empty_like(steps)
    q = np.array([1.0, 0.0, 0.0, 0.0])
    for k in range(len(steps)):
        s = steps[k]
        q = np.array([
            q[0] * s[0] - q[1] * s[1] - q[2] * s[2] - q[3] * s[3],
            q[0] * s[1] + q[1] * s[0] + q[2] * s[3] - q[3] * s[2],
            q[0] * s[2] - q[1] * s[3] + q[2] * s[0] + q[3] * s[1],
            q[0] * s[3] + q[1] * s[2] - q[2] * s[1] + q[3] * s[0],
        ])
        if k % 256 == 0:
            q /= np.linalg.norm(q)
        out[k] = q
    return out
