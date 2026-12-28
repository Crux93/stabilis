// SPDX-License-Identifier: GPL-3.0-or-later
//! From the bytes of a file to positions in the picture, without footage: small files
//! in which the camera turns around one axis at a known speed, or only the sensor moves.
//! They hold no more than the reader needs. `tools/gen-test-clips/gyro_clip.py` writes
//! complete clips for the tests of the plugin.

use nalgebra::Vector2;
use stabilis_core::CameraModel;
use stabilis_sony::{SonyClip, SonyModel, SonyOptions, SteadyShotMode, read_clip, summarize};

mod common;
use common::{SENSOR, VIDEO, be, file, sample, tag};

const FRAMES: u32 = 25;
const FOCAL_PX: f64 = 35.0 / 0.0084;
const READOUT_S: f64 = 0.009;
/// 10 degrees per second at 65.5 counts per degree per second.
const SPEED: i16 = 655;

fn read(name: &str, samples: &[Vec<u8>]) -> SonyClip {
    let path = std::env::temp_dir().join(format!(
        "stabilis-synthetic-{}-{name}.mp4",
        std::process::id()
    ));
    std::fs::write(&path, file(samples)).unwrap();
    let clip = read_clip(&path);
    std::fs::remove_file(&path).unwrap();
    clip.unwrap()
}

/// A clip, read from a file. The camera has no calibration in the model, so the gyro's x and y
/// axes are the camera's, inverted.
fn clip(name: &str, gyro: [i16; 3], sensor_nm_per_frame: u32) -> SonyClip {
    let samples: Vec<_> = (0..FRAMES)
        .map(|n| sample(gyro, n * sensor_nm_per_frame))
        .collect();
    read(name, &samples)
}

/// Where the thing that frame 5 shows at `from` is ten frames later; from the picture's centre.
fn moved(clip: &SonyClip, from: Vector2<f64>) -> Vector2<f64> {
    let video = Vector2::new(f64::from(VIDEO.0), f64::from(VIDEO.1));
    let model = SonyModel::new(clip, &SonyOptions::new((video.x, video.y))).unwrap();
    let ray = model.recorded_to_world(5, from + video / 2.0);
    model.world_to_recorded(15, &ray) - video / 2.0
}

/// How far the camera has turned (radians) after ten frames when the row of the picture has
/// changed by `rows`: every row is read a little later than the one above it.
fn turned(rows: f64) -> f64 {
    10f64.to_radians() * (0.4 + READOUT_S * rows / f64::from(SENSOR.1))
}

#[test]
fn what_the_file_says_is_read() {
    let clip = clip("read", [SPEED, 0, 0], 0);
    let s = summarize(&clip);
    assert_eq!(s.camera_model.as_deref(), Some("ILCE-7M4"));
    assert_eq!(s.lens_model.as_deref(), Some("Synthetic 35mm"));
    assert_eq!((s.frames, s.fps), (FRAMES as usize, Some(25.0)));
    assert_eq!(s.mode, SteadyShotMode::Active);
    assert_eq!(s.pixel_pitch_nm, Some(8400.0));
    assert_eq!(clip.frames[3].focal_length_mm, Some(35.0));
    assert_eq!(clip.frames[3].timestamp_ms, 120.0);
    let gyro = clip.frames[3].gyro.as_ref().unwrap();
    assert_eq!((gyro.samples.len(), gyro.rate_hz), (80, 2000.0));
    assert_eq!(gyro.scaled().next(), Some([10.0, 0.0, 0.0]));
}

/// Without a check the reader asks for up to 34 GB for each of these tables, and where the system
/// refuses that, the test program ends.
#[test]
fn a_damaged_number_of_entries_costs_only_its_own_table() {
    let with = |shifts: u32, turns: u32, curve: u32, bands: u32| {
        [
            sample([SPEED, 0, 0], 0),
            tag(0xe450, &[be(&[shifts, 10]), vec![0; 10]].concat()),
            tag(0xe44b, &[be(&[turns, 6]), vec![0; 6]].concat()),
            tag(0xe421, &[&[0; 13][..], &be(&[curve, 2]), &[1; 4]].concat()),
            tag(0xe423, &[&[0; 8][..], &be(&[bands, 4]), &[1; 8]].concat()),
        ]
        .concat()
    };
    let mut samples = vec![with(1, 1, 2, 2); 6];
    samples[2] = with(0x7f00_0001, 0x7f00_0001, 0x7f00_0002, 0x7f00_0002);
    samples[3] = with(u32::MAX, u32::MAX, u32::MAX, u32::MAX); // no tables
    let clip = read("damaged", &samples);
    assert_eq!(clip.frames.len(), 6);
    let entries = |n: usize| {
        let f = &clip.frames[n];
        let curve = f.lens_curve.as_ref().unwrap().coeffs.len();
        (
            f.ibis_roll.len(),
            curve,
            f.bands.as_ref().unwrap().values.len(),
        )
    };
    assert_eq!(entries(1), (1, 2, 2));
    assert_eq!(entries(2), (0, 2, 2)); // curve and bands of the frame before
    assert_eq!(entries(3), (0, 0, 2));
    assert!(
        clip.frames
            .iter()
            .all(|f| f.gyro.as_ref().unwrap().samples.len() == 80)
    );
}

#[test]
fn a_camera_that_turns_up_sees_things_move_down() {
    let to = moved(&clip("up", [-SPEED, 0, 0], 0), Vector2::zeros());
    assert!(to.y > 280.0, "{to}");
    let expected = Vector2::new(0.0, FOCAL_PX * turned(to.y).tan());
    assert!((to - expected).norm() < 1e-3, "{to} instead of {expected}");
}

#[test]
fn a_camera_that_turns_right_sees_things_move_left() {
    let to = moved(&clip("right", [0, -SPEED, 0], 0), Vector2::zeros());
    let expected = Vector2::new(-FOCAL_PX * turned(0.0).tan(), 0.0);
    assert!((to - expected).norm() < 1e-3, "{to} instead of {expected}");
}

#[test]
fn a_camera_that_rolls_clockwise_sees_things_turn_the_other_way() {
    let to = moved(&clip("roll", [0, 0, SPEED], 0), Vector2::new(1000.0, 0.0));
    let angle = turned(to.y);
    let expected = Vector2::new(angle.cos(), -angle.sin()) * 1000.0;
    assert!((to - expected).norm() < 1e-3, "{to} instead of {expected}");
}

#[test]
fn a_sensor_shift_moves_the_picture_the_other_way() {
    // One pixel (8.4 µm) more in every frame
    let to = moved(&clip("sensor", [0; 3], 8400), Vector2::zeros());
    assert!((to - Vector2::new(-10.0, 0.0)).norm() < 1e-3, "{to}");
}
