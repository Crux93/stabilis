// SPDX-License-Identifier: GPL-3.0-or-later
//! Makes small files with a metadata track, for the tests. They hold no more than the reader needs.

pub const SENSOR: (u32, u32) = (4240, 2392);
pub const VIDEO: (u32, u32) = (3840, 2160); // also the capture window: one sensor pixel is one video pixel

pub fn be(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_be_bytes()).collect()
}

fn be16(values: &[i16]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_be_bytes()).collect()
}

pub fn tag(number: u16, data: &[u8]) -> Vec<u8> {
    let length = data.len() as u16;
    [&number.to_be_bytes(), &length.to_be_bytes(), data].concat()
}

fn mp4_box(name: &str, data: &[u8]) -> Vec<u8> {
    [&be(&[data.len() as u32 + 8]), name.as_bytes(), data].concat()
}

/// The metadata of one 25p frame: constant gyro readings and one position of the sensor.
pub fn sample(gyro: [i16; 3], sensor_x_nm: u32) -> Vec<u8> {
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

/// A file with nothing but a metadata track of 25 samples per second, all of the same size.
pub fn file(samples: &[Vec<u8>]) -> Vec<u8> {
    let count = samples.len() as u32;
    let size = samples[0].len() as u32;
    let table = [
        mp4_box("stts", &be(&[0, 1, count, 1])),
        mp4_box("stsc", &be(&[0, 1, 1, count, 1])),
        mp4_box("stsz", &be(&[0, size, count])),
        mp4_box("stco", &be(&[0, 1, 8])), // the samples start after the header of mdat
    ]
    .concat();
    let media = [
        mp4_box("mdhd", &be(&[0, 0, 0, 25, count, 0])),
        mp4_box("hdlr", &[&be(&[0, 0]), &b"meta"[..], &[0; 13]].concat()),
        mp4_box("minf", &mp4_box("stbl", &table)),
    ]
    .concat();
    let device =
        br#"<Device manufacturer="Sony" modelName="ILCE-7M4"/><Lens modelName="Synthetic 35mm"/>"#;
    [
        mp4_box("mdat", &samples.concat()),
        mp4_box("moov", &mp4_box("trak", &mp4_box("mdia", &media))),
        mp4_box("free", device),
    ]
    .concat()
}
