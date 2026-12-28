# Model fit tools

Scripts from the October 2026 jitter analysis of ZV-E1 Dynamic Active footage,
its check on ZV-E1 Standard and A7S III Active, and the check of per-band path
weights. The results are in [docs/how-it-works.md](../../docs/how-it-works.md)
and the notes in `CLAUDE.md`. They evaluate the Python reference model
(`eval/sony_model.py`) against feature tracks, so a finding has to be ported
to the Rust model (`crates/sony`) afterwards; `eval/parity_fixture.py` makes
the fixtures that check the port (`crates/sony/tests/parity.rs`).

`DUMP` below is the metadata of a clip as JSON. `stabilis probe CLIP --dump-dir
media/dump` writes it. `SEGMENT` is the `NAME` of a tracked segment.

1. `track.py CLIP START COUNT NAME`: track feature pairs and cache them in
   `media/fit/pairs_NAME.npz`.
2. `scan.py`: single-parameter scans (`roll`, `time`, `ibis_time`, `readout`,
   `gyro_roll`) against the fidelity residual.
3. `calibrate.py`: joint coordinate-descent fit of timing, readout, focal, IBIS
   scale, gyro scales and IMU misalignment; `fastfit.py` evaluates in parallel.
4. `grid_roll.py`: the grid fit behind the ZV-E1 gyro calibration; with
   `--fit DUMP:SEGMENT … --check DUMP:SEGMENT …` the same fit for another body.
5. `components.py SEGMENT [PARAMS.json]`: band power of every model component
   against the measured motion (ZV-E1 4944 only).
6. `bands.py DUMP SEGMENT… [--params P.json] [--components]`: per band, gain
   and coherence of the predicted against the measured motion, and the
   residual over the measured RMS. Below 1, stabilizing the band helps; above,
   the recorded motion is better left alone (`keep_above_hz`).
7. `scan_body.py --fit DUMP:SEGMENT … --check DUMP:SEGMENT …`: single-parameter
   scans (timing, readout, focal, gyro and IBIS scales, misalignment) with the
   held-out sums; how the A7S III yaw scale was found.
8. `weights.py [--per-axis]`: frequency-dependent path weights (per-band
   gains, or a floor plus the Gaussian cutoff) against the engine's curve, on
   held-out segments and leave-one-out (the result was a no-go, see
   docs/how-it-works.md).

The cost the jitter metric cares about is the frame-to-frame change of the
per-pair residual (`t_jit`, `rot_jit_deg`), not only the median residual.
Always check a fit on segments it was not fitted on.
