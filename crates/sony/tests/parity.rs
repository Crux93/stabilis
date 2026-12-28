// SPDX-License-Identifier: GPL-3.0-or-later
//! The Rust camera model must agree with the validated Python prototype
//! (eval/sony_model.py; fixtures from eval/parity_fixture.py). Needs the
//! original footage, so it is ignored by default:
//!
//!   STABILIS_FOOTAGE=/path/to/footage cargo test -p stabilis-sony -- --ignored

use std::path::PathBuf;

use nalgebra::{Matrix3, Vector2, Vector3};
use serde_json::Value;
use stabilis_core::CameraModel;
use stabilis_sony::{SonyModel, SonyOptions, read_clip};

fn vec2(v: &Value) -> Vector2<f64> {
    Vector2::new(v[0].as_f64().unwrap(), v[1].as_f64().unwrap())
}

fn vec3(v: &Value) -> Vector3<f64> {
    Vector3::new(
        v[0].as_f64().unwrap(),
        v[1].as_f64().unwrap(),
        v[2].as_f64().unwrap(),
    )
}

fn check(fixture: &str) {
    let fixture: Value = serde_json::from_str(fixture).unwrap();
    let dir = std::env::var("STABILIS_FOOTAGE")
        .expect("set STABILIS_FOOTAGE to the folder with the clip");
    let clip = read_clip(&PathBuf::from(dir).join(fixture["clip"].as_str().unwrap())).unwrap();
    let mut opts = SonyOptions::new((3840.0, 2160.0));
    opts.time_offset_ms = fixture["time_offset_ms"].as_f64().unwrap();
    // The fixtures use the uncalibrated axes; this test checks the model, not the calibration
    opts.axes = Some(Matrix3::from_diagonal(&Vector3::new(-1.0, -1.0, 1.0)));
    let model = SonyModel::new(&clip, &opts).unwrap();

    let mut worst_ray: f64 = 0.0;
    let mut worst_px: f64 = 0.0;
    for case in fixture["cases"].as_array().unwrap() {
        let n = case["frame"].as_u64().unwrap() as usize;
        for ((p, r), q) in case["points"]
            .as_array()
            .unwrap()
            .iter()
            .zip(case["rays"].as_array().unwrap())
            .zip(case["next_frame_points"].as_array().unwrap())
        {
            let ray = model.recorded_to_world(n, vec2(p));
            worst_ray = worst_ray.max((ray - vec3(r)).norm());
            let next = model.world_to_recorded(n + 1, &ray);
            worst_px = worst_px.max((next - vec2(q)).norm());
        }
    }
    assert!(worst_ray < 1e-7, "rays differ by {worst_ray}");
    assert!(worst_px < 1e-3, "projected points differ by {worst_px} px");
}

#[test]
#[ignore = "needs the original clips, which are not in the repository (STABILIS_FOOTAGE)"]
fn matches_python_prototype_on_zve1_4944() {
    // Dynamic Active: moving window, mesh and bands; camera-corrected distortion
    check(include_str!("fixtures/zve1_4944_parity.json"));
}

#[test]
#[ignore = "needs the original clips, which are not in the repository (STABILIS_FOOTAGE)"]
fn matches_python_prototype_on_zve1_4938() {
    // Standard: no mesh or bands; Sony's lens curve (distortion correction off)
    check(include_str!("fixtures/zve1_4938_parity.json"));
}

#[test]
#[ignore = "needs the original clips, which are not in the repository (STABILIS_FOOTAGE)"]
fn matches_python_prototype_on_a7s3_5107() {
    // A7S III Active: fixed 1.115× window, moving mesh
    check(include_str!("fixtures/a7s3_5107_parity.json"));
}
