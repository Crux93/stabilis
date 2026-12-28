# SPDX-License-Identifier: GPL-3.0-or-later
"""Writes a synthetic clip with gyro data, for tests on computers without footage.

    python3 tools/gen-test-clips/gyro_clip.py OUT.mp4 [--frames 100] [--zoomed-lens]
                                              [--no-focal-length] [--no-gyro]

The engine reads the file like one from a camera (25p, 3840x2160, SteadyShot
Active). Nothing in it was recorded: the shake is a few sine waves, and the
video track has no pictures, only one placeholder per frame, because the engine
never decodes video.

The layout of the metadata follows telemetry-parser (src/sony/mod.rs and
rtmd_tags.rs), the reader the engine uses; the labels of the sets are those of
SMPTE RDD 18. The container is a plain MP4 file (ISO/IEC 14496-12). Only tags
that the engine uses are written. A comment in the file says that it is synthetic.

The numbers are chosen so that positions can be worked out by hand: the capture
window is as large as the video, so one sensor pixel is one video pixel and
35 mm are 35 / 0.0084 = 4166.67 pixels. The lens has no distortion, and there
is no correction mesh and no band table.

The same options give the same bytes on every system: all numbers come from basic
arithmetic, which is rounded alike everywhere. Needs Python 3.6 or newer and
nothing else.
"""

import argparse
import math
import struct

FPS = 25
VIDEO = (3840, 2160)

# A7S III: crates/sony/src/model.rs has a gyro calibration for it
CAMERA = "ILCE-7SM3"
SENSOR = (4240, 2392)  # pixels
PIXEL_NM = 8400
EXPOSURE_US = 10000
READOUT_US = 9000  # from the first row to the last
FIRST_ROW_US = 20000  # end of the first row's exposure, after the start of the frame

GYRO_HZ = 2000
GYRO_COUNTS = 65.5  # per degree per second
# What the gyro reads when the camera turns up, to the right and clockwise by 1:
# the inverse of default_axes in model.rs (the yaw of this body reads 5% high)
GYRO_AXES = (-1.0, -1.0 / 0.95, 1.0)
SHIFTS_PER_FRAME = 8

FOCAL_MM = (35.0, 35.0)  # at the first and at the last frame
ZOOMED_MM = (24.0, 35.0)  # with --zoomed-lens

# The camera's angles: sums of sine waves (degrees, Hz, phase in turns)
SHAKE = (
    ((2.0, 0.8, 0.0), (0.6, 2.1, 0.4), (0.1, 5.7, 0.7)),  # pitch, up
    ((2.4, 0.6, 0.0), (0.6, 1.9, 0.1), (0.1, 6.3, 0.2)),  # yaw, to the right
    ((1.6, 0.7, 0.85), (0.4, 1.7, 0.8), (0.1, 4.9, 0.5)),  # roll, clockwise
)
SENSOR_FOLLOWS = 0.3  # part of the shake that the moving sensor takes out of the picture

NOTE = "Synthetic test clip for Stabilis: no camera recorded it, and it has no pictures."
PLACEHOLDER = b"no picture"


def sine(turns):
    """sin(2 pi turns) from basic arithmetic: math.sin may differ in the last bit between systems."""
    x = (turns - round(turns)) * 2 * math.pi
    term = total = x
    for k in range(2, 32, 2):
        term *= -x * x / (k * (k + 1))
        total += term
    return total


# The loops below do not use sum(): since Python 3.12 it rounds floats differently


def angle(waves, t):
    """Angle in degrees at time t (seconds)."""
    total = 0.0
    for degrees, hz, phase in waves:
        total += degrees * sine(hz * t + phase)
    return total


def speed(waves, t):
    """Degrees per second at time t."""
    total = 0.0
    for degrees, hz, phase in waves:
        total += degrees * 2 * math.pi * hz * sine(hz * t + phase + 0.25)
    return total


# Metadata: tags with a 2-byte number and a 2-byte length, all big-endian


def tag(number, layout, *values):
    data = struct.pack(">" + layout, *values)
    return struct.pack(">HH", number, len(data)) + data


def table(number, layout, rows):
    """A tag with an array: number of entries, bytes per entry, entries."""
    size = struct.calcsize(">" + layout)
    values = [value for row in rows for value in row]
    return tag(number, "ii" + layout * len(rows), len(rows), size, *values)


def metadata_set(label, tags):
    data = bytes.fromhex(label) + tags
    return tag(0x8300, "%ds" % len(data), data)


def lens_set(focal_mm):
    metres = 0xC000 | round(focal_mm * 10)  # a 12-bit number times a power of ten, here 10^-4
    return metadata_set("060E2B34025301010C02010101010000", tag(0x8005, "H", metres))


def camera_set():
    frame_rate = tag(0x8106, "ii", FPS, 1)
    return metadata_set("060E2B34025301010C02010102010000", frame_rate)


def motion_set(frame, focal_mm):
    start = frame / FPS
    gyro = []
    for i in range(GYRO_HZ // FPS):
        t = start + i / GYRO_HZ
        gyro.append([round(speed(waves, t) * reads * GYRO_COUNTS)
                     for waves, reads in zip(SHAKE, GYRO_AXES)])
    shifts, rolls = [], []
    for i in range(SHIFTS_PER_FRAME):
        us = i * 1000000 // (FPS * SHIFTS_PER_FRAME)
        pitch, yaw, roll = [angle(waves, start + us / 1000000) * SENSOR_FOLLOWS for waves in SHAKE]
        nm = focal_mm * 1e6 * math.pi / 180  # per degree
        shifts.append((us, round(-yaw * nm), round(pitch * nm), 0))
        rolls.append((us, 0, 0, round(-roll * 1000)))
    window = [(sensor - video) // 2 for sensor, video in zip(SENSOR, VIDEO)]
    return metadata_set(
        "060E2B34025301010C0201017F010000",
        tag(0xE405, "HH", *SENSOR)
        + tag(0xE407, "hh", PIXEL_NM, PIXEL_NM)
        + tag(0xE409, "II", *window)  # capture window: origin and size
        + tag(0xE40A, "II", *VIDEO)
        + tag(0xE40B, "i", 1000000)  # ticks per second of the two sensor tables
        + tag(0xE40C, "i", FIRST_ROW_US)
        + tag(0xE40D, "i", EXPOSURE_US)
        + tag(0xE40E, "i", READOUT_US)
        + table(0xE40F, "iiii", shifts)  # time, x, y, z in nm
        + table(0xE450, "ihhh", rolls)  # time, x, y, z in 1/1000 degree
        + tag(0xE420, "B", 1)  # the camera has corrected the lens distortion
        + tag(0xE435, "i", GYRO_HZ)
        + tag(0xE438, "B", 0)  # degrees per second
        + tag(0xE439, "f", GYRO_COUNTS)
        + tag(0xE43A, "H", 0x0420)  # mounted "XYZ"
        + table(0xE43B, "hhh", gyro),
    )


def metadata_sample(frame, frames, focal_mm, contacts, gyro):
    first, last = focal_mm
    mm = first + (last - first) * frame / max(frames - 1, 1)
    data = struct.pack(">H26x", 28)  # a header of 28 bytes; the reader looks only at its size
    if contacts:
        data += lens_set(mm)
    data += camera_set()
    if gyro:
        data += motion_set(frame, mm)
    return data


# Container


def box(name, *parts):
    data = b"".join(parts)
    return struct.pack(">I4s", 8 + len(data), name) + data


def full_box(name, layout, *values, flags=0):
    return box(name, struct.pack(">I" + layout, flags, *values))


MATRIX = (0x10000, 0, 0, 0, 0x10000, 0, 0, 0, 0x40000000)  # no rotation
TICKS = 1000  # per frame


def handler(kind, name):
    return full_box(b"hdlr", "I4s12x%ds" % (len(name) + 1), 0, kind, name)


def track(number, kind, name, size, media_header, entry, samples, offset):
    """A track whose samples lie one after the other from `offset` on."""
    count = len(samples)
    sample_table = box(
        b"stbl",
        box(b"stsd", struct.pack(">II", 0, 1), entry),
        full_box(b"stts", "III", 1, count, TICKS),
        full_box(b"stsc", "IIII", 1, 1, count, 1),
        full_box(b"stsz", "II%dI" % count, 0, count, *[len(sample) for sample in samples]),
        full_box(b"stco", "II", 1, offset),
    )
    in_this_file = full_box(b"url ", "", flags=1)
    return box(
        b"trak",
        full_box(b"tkhd", "IIIII8xhhhH9iII", 0, 0, number, 0, count * TICKS, 0, 0, 0, 0,
                 *MATRIX, size[0] << 16, size[1] << 16, flags=3),
        box(
            b"mdia",
            full_box(b"mdhd", "IIIIHH", 0, 0, FPS * TICKS, count * TICKS, 0x55C4, 0),
            handler(kind, name),
            box(b"minf", media_header,
                box(b"dinf", box(b"dref", struct.pack(">II", 0, 1), in_this_file)), sample_table),
        ),
    )


def clip(frames, focal_mm=FOCAL_MM, contacts=True, gyro=True):
    """The file. Without contacts the lens records nothing, but it is still there."""
    pictures = [PLACEHOLDER] * frames
    metadata = [metadata_sample(n, frames, focal_mm, contacts, gyro) for n in range(frames)]
    file_type = box(b"ftyp", b"iso2", struct.pack(">I", 0), b"iso2isom")
    start = len(file_type) + 8  # of the samples

    duration = frames * TICKS
    movie_header = full_box(b"mvhd", "IIIIIH10x9i24xI", 0, 0, FPS * TICKS, duration, 0x10000, 0x100,
                            *MATRIX, 3)
    picture_entry = box(b"none", struct.pack(">6xH16xHHII4xH32xHh", 1, VIDEO[0], VIDEO[1],
                                             72 << 16, 72 << 16, 1, 24, -1))
    metadata_entry = box(b"rtmd", struct.pack(">6xH", 1))
    movie = box(
        b"moov",
        movie_header,
        track(1, b"vide", b"Placeholder without pictures", VIDEO,
              full_box(b"vmhd", "4H", 0, 0, 0, 0, flags=1), picture_entry, pictures, start),
        track(2, b"meta", b"Synthetic motion metadata", (0, 0),
              full_box(b"nmhd", ""), metadata_entry, metadata, start + len(PLACEHOLDER) * frames),
        box(b"udta", box(b"\xa9cmt", struct.pack(">HH", len(NOTE), 0x55C4), NOTE.encode())),
    )

    lens = ""
    if contacts:
        names = sorted({"%.0f" % mm for mm in focal_mm})
        lens = '<Lens modelName="Synthetic %smm"/>' % "-".join(names)
    xml = (
        '<?xml version="1.0" encoding="UTF-8"?>\n<!-- %s -->\n<NonRealTimeMeta>'
        '<Device manufacturer="Sony" modelName="%s"/>%s</NonRealTimeMeta>\n' % (NOTE, CAMERA, lens)
    )
    about = full_box(b"xml ", "%ds" % len(xml), xml.encode())
    return b"".join([
        file_type,
        box(b"mdat", *(pictures + metadata)),
        movie,
        box(b"meta", struct.pack(">I", 0), handler(b"nrtm", b""), about),
    ])


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("out", metavar="OUT.mp4")
    parser.add_argument("--frames", type=int, default=100)
    lens = parser.add_mutually_exclusive_group()
    lens.add_argument("--zoomed-lens", action="store_true", help="the lens zooms from 24 to 35 mm")
    lens.add_argument("--no-focal-length", action="store_true", help="a lens without electronic contacts")
    parser.add_argument("--no-gyro", action="store_true", help="no motion data, as in some slow-motion modes")
    args = parser.parse_args()
    if args.frames < 1:
        parser.error("--frames must be at least 1")

    focal_mm = ZOOMED_MM if args.zoomed_lens else FOCAL_MM
    data = clip(args.frames, focal_mm, contacts=not args.no_focal_length, gyro=not args.no_gyro)
    with open(args.out, "wb") as out:
        out.write(data)
    print("%d frames, %d bytes" % (args.frames, len(data)))


if __name__ == "__main__":
    main()
