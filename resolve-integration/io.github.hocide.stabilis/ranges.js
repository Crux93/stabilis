// SPDX-License-Identifier: GPL-3.0-or-later
// The timeline ranges file: which parts of each source file are on the timeline.
// Nothing here needs Electron, so it can be tested with plain node:
// node --test resolve-integration/test/ranges.test.js
//
// {"version": 1, "files": {"/path/C0001.MP4": {
//     "ranges": [[300, 599]],   inclusive file frames, the only field the effect reads
//     "frames": 876,            length of the file, 0 when unknown
//     "timelines": {"<project id>/<timeline id>": {
//         "ranges": [[300, 599]], "timeline": "…", "project": "…", "seen": "2026-12-28T10:00:00Z"
//     }}
// }}}
//
// "ranges" joins the pieces from all timelines that use the file, so a shot has
// one crop on all of them and opening another timeline does not take it away.
// Same format and rules as resolve-scripts/Edit/Stabilis - Update Ranges.py;
// test/update-cases.json checks both.

const fs = require('fs');
const path = require('path');
const { setTimeout: sleep } = require('timers/promises');

const KEEP_MS = 90 * 24 * 3600 * 1000;

// Only these files can hold the motion data that the effect needs
function isCameraFile(file) {
    return /\.(mp4|mxf)$/i.test(file);
}

// Sorted, merged inclusive [first, last] ranges.
function merge(ranges) {
    const merged = [];
    for (const [first, last] of ranges.slice().sort((a, b) => a[0] - b[0] || a[1] - b[1])) {
        const prev = merged[merged.length - 1];
        if (prev && first <= prev[1] + 1) prev[1] = Math.max(prev[1], last);
        else merged.push([first, last]);
    }
    return merged;
}

// True when merged ranges cover more than 3/4 of a file with this many frames.
function usesMost(ranges, frames) {
    const used = ranges.reduce((sum, [first, last]) => sum + last - first + 1, 0);
    // Frames past the end mean that the length is not the file's (a subclip): then it says nothing
    const known = ranges.length > 0 && ranges[ranges.length - 1][1] < frames;
    return known && used > 0.75 * frames;
}

// The ranges of all timelines together. Another timeline with nearly the whole
// file (selects, synced recordings) is left out: it would widen every crop to
// the whole file. It counts while it is the current one, or the only one.
function union(timelines, frames, currentKey) {
    const all = Object.keys(timelines);
    const picked = all.filter((key) => key === currentKey || !usesMost(timelines[key].ranges, frames));
    return merge((picked.length ? picked : all).flatMap((key) => timelines[key].ranges));
}

// Milliseconds since an ISO time; Infinity when it is missing or not a time.
function age(iso, now) {
    const time = Date.parse(iso);
    return Number.isNaN(time) ? Infinity : now - time;
}

// The new content of "files" after the current timeline was read.
// current: {key, timeline, project, files: {path: {ranges, frames}}}, now: milliseconds.
function update(files, current, now) {
    const time = new Date(now).toISOString().slice(0, 19) + 'Z';
    const result = {};
    for (const file of new Set([...Object.keys(files), ...Object.keys(current.files)])) {
        if (!isCameraFile(file)) continue;
        const old = files[file] || {};
        const used = current.files[file];
        if (!old.timelines && !used) {
            // Written before there were timelines: keep it until the file is seen again
            if (age(old.updated, now) <= KEEP_MS) result[file] = old;
            continue;
        }
        const timelines = { ...old.timelines };
        for (const key of Object.keys(timelines)) {
            if (key !== current.key && age(timelines[key].seen, now) > KEEP_MS) delete timelines[key];
        }
        if (used) {
            // A new time means writing the file, so all files get one on the first look of a day only
            const { seen = '' } = timelines[current.key] || {};
            timelines[current.key] = {
                ranges: used.ranges,
                timeline: current.timeline,
                project: current.project,
                seen: seen.slice(0, 10) === time.slice(0, 10) ? seen : time,
            };
        } else {
            delete timelines[current.key];
        }
        if (!Object.keys(timelines).length) continue;
        const frames = Math.max(old.frames || 0, used ? used.frames : 0);
        result[file] = { ranges: union(timelines, frames, current.key), frames, timelines };
    }
    return result;
}

// Reads a timeline of Resolve's API: {files: {path: {ranges, frames}}, nested}.
// nested counts the compound clips, multicam clips and nested timelines, which
// have no file of their own and are not looked into.
async function readTimeline(timeline) {
    const files = {};
    let nested = 0;
    const tracks = await timeline.GetTrackCount('video');
    for (let track = 1; track <= tracks; track++) {
        if ((await timeline.GetIsTrackEnabled('video', track)) === false) continue;
        for (const item of (await timeline.GetItemListInTrack('video', track)) || []) {
            const media = await item.GetMediaPoolItem();
            if (!media || (await item.GetClipEnabled()) === false) continue;
            const file = await media.GetClipProperty('File Path');
            if (!file) {
                if (/compound|multicam|timeline/i.test(await media.GetClipProperty('Type'))) nested++;
                continue;
            }
            if (!isCameraFile(file)) continue;
            const start = await item.GetSourceStartFrame();
            const end = await item.GetSourceEndFrame(); // exclusive
            const first = Math.floor(Math.min(start, end)), last = Math.ceil(Math.max(start, end)) - 1;
            if (!(first >= 0 && last >= first)) continue;
            if (!files[file]) {
                files[file] = { ranges: [], frames: Number(await media.GetClipProperty('Frames')) || 0 };
            }
            files[file].ranges.push([first, last]);
        }
    }
    for (const file of Object.values(files)) file.ranges = merge(file.ranges);
    return { files, nested };
}

function isObject(value) {
    return value !== null && typeof value === 'object' && !Array.isArray(value);
}

function hasRanges(entry) {
    return isObject(entry) && Array.isArray(entry.ranges) &&
        entry.ranges.every((r) => Array.isArray(r) && r.length === 2 && r.every(Number.isInteger));
}

function isValid(data) {
    return isObject(data) && isObject(data.files) && Object.values(data.files).every((entry) => hasRanges(entry) &&
        (!('timelines' in entry) || (isObject(entry.timelines) &&
            Object.values(entry.timelines).every((t) => hasRanges(t) && typeof t.seen === 'string'))));
}

// On Windows a file can be neither read nor replaced in a moment when another program has it
// open: the effect, the script or a virus scanner. Elsewhere these errors do not pass by themselves.
function isInUse(error) {
    return process.platform === 'win32' && ['EPERM', 'EACCES', 'EBUSY'].includes(error.code);
}

// Reads "files". A file that makes no sense or cannot be read is kept as ranges.bad.json next to it,
// and damaged is true.
function load(rangesFile) {
    try {
        const data = JSON.parse(fs.readFileSync(rangesFile, 'utf8'));
        if (isValid(data)) return { files: data.files, damaged: false };
    } catch (e) {
        if (e.code === 'ENOENT') return { files: {}, damaged: false };
        if (isInUse(e)) throw e;
    }
    fs.renameSync(rangesFile, path.join(path.dirname(rangesFile), 'ranges.bad.json'));
    return { files: {}, damaged: true };
}

// Replaces the file in one step, so that the effect never reads half of it.
// It holds paths and project names, so only the user can read it.
function store(rangesFile, files) {
    fs.mkdirSync(path.dirname(rangesFile), { recursive: true });
    const temp = `${rangesFile}.${process.pid}.tmp`; // the script may be writing at the same time
    try {
        fs.writeFileSync(temp, JSON.stringify({ version: 1, files }, null, 1), { mode: 0o600 });
        fs.renameSync(temp, rangesFile);
    } catch (e) {
        fs.rmSync(temp, { force: true });
        throw e;
    }
}

// Brings the file up to date with the current timeline. It is written only when
// something in it changed, because every write makes the effect plan again.
// A file in use is tried again for a second, each time from reading it on:
// it may be the script that has just written something new.
async function save(rangesFile, current, now = Date.now()) {
    let damaged = false; // stays true: after a failed write the next try no longer finds the damaged file
    for (let tries = 10; ; tries--) {
        try {
            const { files, damaged: bad } = load(rangesFile);
            damaged = damaged || bad;
            const updated = update(files, current, now);
            const changed = JSON.stringify(updated) !== JSON.stringify(files);
            if (changed) store(rangesFile, updated);
            return { changed, damaged };
        } catch (e) {
            if (tries === 1 || !isInUse(e)) throw e;
        }
        await sleep(100);
    }
}

module.exports = { merge, update, readTimeline, load, store, save };
