// SPDX-License-Identifier: GPL-3.0-or-later
//! From the bytes of a file to positions in the picture, without footage: small files
//! in which the camera turns around one axis at a known speed, or only the sensor moves.
//! They hold no more than the reader needs. `tools/gen-test-clips/gyro_clip.py` writes
//! complete clips for the tests of the plugin.

use nalgebra::Vector2;
use stabilis_core::CameraModel;
use stabilis_sony::{SonyClip, SonyModel, SonyOptions, SteadyShotMode, read_clip, summarize};

const FRAMES: u32 = 25;
const SENSOR: (u32, u32) = (4240, 2392);
const VIDEO: (u32, u32) = (3840, 2160); // also the capture window: one sensor pixel is one video pixel
const FOCAL_PX: f64 = 35.0 / 0.0084;
const READOUT_S: f64 = 0.009;
/// 10 degrees per second at 65.5 counts per degree per second.
const SPEED: i16 = 655;

fn be(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_be_bytes()).collect()
}

fn be16(values: &[i16]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_be_bytes()).collect()
}

fn tag(number: u16, data: &[u8]) -> Vec<u8> {
    let length = data.len() as u16;
    [&number.to_be_bytes(), &length.to_be_bytes(), data].concat()
}

fn mp4_box(name: &str, data: &[u8]) -> Vec<u8> {
    [&be(&[data.len() as u32 + 8]), name.as_bytes(), data].concat()
}

/// The metadata of one 25p frame: constant gyro readings and one position of the sensor.
fn sample(gyro: [i16; 3], sensor_x_nm: u32) -> Vec<u8> {
    let mut header = vec![0; 28];
    header[1] = 28; // its size
    let origin = [(SENSOR.0 - VIDEO.0) / 2, (SENSOR.1 - VIDEO.1) / 2];
    [
        header,
        tag(0x8005, &[0xd0, 35]), // focal length: 35 · 10⁻³ m
        tag(0xe405, &be(&[SENSOR.0 << 16 | SENSOR.1])),
        tag(0xe407, &be16(&[8400, 8400])), // pixel pitch, nm
        tag(0xe409, &be(&origin)),
        tag(0xe40a, &be(&[VIDEO.0, VIDEO.1])),
        tag(0xe40c, &be(&[20_000])), // first row, µs
        tag(0xe40d, &be(&[10_000])), // exposure
        tag(0xe40e, &be(&[9_000])),  // readout
        tag(0xe40f, &be(&[1, 16, 0, sensor_x_nm, 0, 0])),
        tag(0xe435, &be(&[2000])), // samples per second
        tag(0xe439, &65.5f32.to_be_bytes()),
        tag(0xe43a, &[0x04, 0x20]), // mounted "XYZ"
        tag(0xe43b, &[be(&[80, 6]), be16(&gyro).repeat(80)].concat()),
    ]
    .concat()
}

/// A file with nothing but a metadata track, read back. The camera has no calibration in the
/// model, so the gyro's x and y axes are the camera's, inverted.
fn clip(name: &str, gyro: [i16; 3], sensor_nm_per_frame: u32) -> SonyClip {
    let samples: Vec<_> = (0..FRAMES)
        .map(|n| sample(gyro, n * sensor_nm_per_frame))
        .collect();
    let size = samples[0].len() as u32;
    let table = [
        mp4_box("stts", &be(&[0, 1, FRAMES, 1])),
        mp4_box("stsc", &be(&[0, 1, 1, FRAMES, 1])),
        mp4_box("stsz", &be(&[0, size, FRAMES])),
        mp4_box("stco", &be(&[0, 1, 8])), // the samples start after the header of mdat
    ]
    .concat();
    let media = [
        mp4_box("mdhd", &be(&[0, 0, 0, 25, FRAMES, 0])),
        mp4_box("hdlr", &[&be(&[0, 0]), &b"meta"[..], &[0; 13]].concat()),
        mp4_box("minf", &mp4_box("stbl", &table)),
    ]
    .concat();
    let device =
        br#"<Device manufacturer="Sony" modelName="ILCE-7M4"/><Lens modelName="Synthetic 35mm"/>"#;
    let file = [
        mp4_box("mdat", &samples.concat()),
        mp4_box("moov", &mp4_box("trak", &mp4_box("mdia", &media))),
        mp4_box("free", device),
    ]
    .concat();

    let path = std::env::temp_dir().join(format!(
        "stabilis-synthetic-{}-{name}.mp4",
        std::process::id()
    ));
    std::fs::write(&path, file).unwrap();
    let clip = read_clip(&path);
    std::fs::remove_file(&path).unwrap();
    clip.unwrap()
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
