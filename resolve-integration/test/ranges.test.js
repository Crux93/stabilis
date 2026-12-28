// SPDX-License-Identifier: GPL-3.0-or-later
// Tests of the integration's ranges.js: node --test "resolve-integration/test/*.test.js"
// They are outside the folder that gets installed in Resolve.

const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { test } = require('node:test');
const ranges = require('../io.github.hocide.stabilis/ranges');
const { now, cases } = require('./update-cases.json');

// A timeline of Resolve's API. Track: {enabled, items}, item: {path, type, frames, source, enabled};
// an item without a type has no media pool item (a title, an Adjustment Clip).
function fakeTimeline(tracks) {
    const item = ({ path: file = '', type, frames = '1000', source = [0, 10], enabled = true }) => ({
        GetMediaPoolItem: async () => (type
            ? { GetClipProperty: async (name) => ({ 'File Path': file, Type: type, Frames: frames })[name] }
            : null),
        GetClipEnabled: async () => enabled,
        GetSourceStartFrame: async () => source[0],
        GetSourceEndFrame: async () => source[1],
    });
    return {
        GetTrackCount: async () => tracks.length,
        GetIsTrackEnabled: async (_type, track) => tracks[track - 1].enabled !== false,
        GetItemListInTrack: async (_type, track) => tracks[track - 1].items.map(item),
    };
}

function tempFile(t) {
    const folder = fs.mkdtempSync(path.join(os.tmpdir(), 'stabilis-test-'));
    t.after(() => fs.rmSync(folder, { recursive: true }));
    return path.join(folder, 'Stabilis', 'ranges.json');
}

// Only on Windows can a file be in use by another program
function pretend(t, platform) {
    const real = Object.getOwnPropertyDescriptor(process, 'platform');
    Object.defineProperty(process, 'platform', { ...real, value: platform });
    t.after(() => Object.defineProperty(process, 'platform', real));
}

const current = {
    key: 'p1/t1', timeline: 'Edit', project: 'Film',
    files: { '/v/Zażółć/C0001.MP4': { ranges: [[300, 599]], frames: 876 } },
};

test('merge', () => {
    assert.deepEqual(ranges.merge([[300, 599], [10, 20], [600, 650], [15, 30]]), [[10, 30], [300, 650]]);
    assert.deepEqual(ranges.merge([]), []);
});

for (const { name, files, current: on, expected } of cases) {
    test(`update: ${name}`, () => {
        const updated = ranges.update(files, on, Date.parse(now));
        assert.equal(JSON.stringify(updated, null, 1), JSON.stringify(expected, null, 1));
        // A second look finds nothing to write
        assert.equal(JSON.stringify(ranges.update(updated, on, Date.parse(now))), JSON.stringify(updated));
    });
}

test('readTimeline: pieces of the same file are merged, a reversed one included', async () => {
    const read = await ranges.readTimeline(fakeTimeline([
        {
            items: [
                { path: '/v/C1.MP4', type: 'Video + Audio', source: [300, 600] },
                { path: '/v/C2.mxf', type: 'Video' },
            ],
        },
        { items: [{ path: '/v/C1.MP4', type: 'Video + Audio', source: [650, 590] }] },
    ]));
    assert.deepEqual(read, {
        files: { '/v/C1.MP4': { ranges: [[300, 649]], frames: 1000 }, '/v/C2.mxf': { ranges: [[0, 9]], frames: 1000 } },
        nested: 0,
    });
});

test('readTimeline: skips disabled tracks and clips, other files and empty pieces; counts nested clips', async () => {
    const read = await ranges.readTimeline(fakeTimeline([
        { enabled: false, items: [{ path: '/v/C1.MP4', type: 'Video' }, { type: 'Compound' }] },
        {
            items: [
                { path: '/v/C2.MP4', type: 'Video', enabled: false },
                { type: 'Compound', enabled: false },
                { path: '/v/music video.mov', type: 'Video' },
                { path: '/v/C3.MP4', type: 'Video', source: [5, 5] },
                { path: '/v/C4.MP4', type: 'Video', source: [undefined, undefined] },
                { type: 'Compound' }, { type: 'Multicam' }, { type: 'Timeline' },
                { type: 'Generator' }, {},
                { path: '/v/C5.MP4', type: 'Video', frames: '', source: [5, 6] },
            ],
        },
    ]));
    assert.deepEqual(read, { files: { '/v/C5.MP4': { ranges: [[5, 5]], frames: 0 } }, nested: 3 });
});

test('save: writes only when something changed', async (t) => {
    const file = tempFile(t);
    assert.deepEqual(await ranges.save(file, current, Date.parse(now)), { changed: true, damaged: false });
    if (process.platform !== 'win32') assert.equal(fs.statSync(file).mode & 0o777, 0o600);
    const written = fs.statSync(file, { bigint: true }).mtimeNs;
    assert.deepEqual(await ranges.save(file, current, Date.parse(now) + 3000), { changed: false, damaged: false });
    assert.equal(fs.statSync(file, { bigint: true }).mtimeNs, written);
    assert.equal((await ranges.save(file, current, Date.parse(now) + 24 * 3600 * 1000)).changed, true);
    assert.deepEqual(fs.readdirSync(path.dirname(file)), ['ranges.json']); // no temporary file left
    assert.equal(JSON.parse(fs.readFileSync(file, 'utf8')).version, 1);
});

for (const [what, text] of [
    ['cut off', '{"version": 1, "files": {"/v/C1'],
    ['without files', '[]'],
    ['with a broken entry', '{"version": 1, "files": {"/v/C1.MP4": {"ranges": [[1]]}}}'],
]) {
    test(`save: keeps a file ${what} as ranges.bad.json`, async (t) => {
        const file = tempFile(t);
        fs.mkdirSync(path.dirname(file));
        fs.writeFileSync(file, text);
        assert.deepEqual(await ranges.save(file, current, Date.parse(now)), { changed: true, damaged: true });
        assert.equal(fs.readFileSync(path.join(path.dirname(file), 'ranges.bad.json'), 'utf8'), text);
        assert.deepEqual(Object.keys(ranges.load(file).files), Object.keys(current.files));
    });
}

const other = {
    key: 'p1/t2', timeline: 'Teaser', project: 'Film',
    files: { '/v/C2.MP4': { ranges: [[0, 9]], frames: 876 } },
};

test('save: waits while another program has the file open', async (t) => {
    const file = tempFile(t);
    await ranges.save(file, current, Date.parse(now));
    // libuv's UV_FS_O_EXLOCK: on Windows nobody else can read or replace the file then
    const handle = fs.openSync(file, process.platform === 'win32' ? 0x10000000 : 'r');
    setTimeout(() => fs.closeSync(handle), 300);
    assert.deepEqual(await ranges.save(file, other, Date.parse(now)), { changed: true, damaged: false });
    assert.equal(Object.keys(ranges.load(file).files).length, 2);
});

test('save: tries a locked file again from the start', async (t) => {
    pretend(t, 'win32');
    const file = tempFile(t);
    // The script has the file open and changes it before the second try
    const rename = t.mock.method(fs, 'renameSync', () => {
        rename.mock.restore();
        ranges.store(file, ranges.update({}, other, Date.parse(now)));
        throw Object.assign(new Error('in use'), { code: 'EPERM' });
    });
    assert.deepEqual(await ranges.save(file, current, Date.parse(now)), { changed: true, damaged: false });
    // Neither writer lost its part
    assert.deepEqual(Object.keys(ranges.load(file).files).sort(),
        [...Object.keys(other.files), ...Object.keys(current.files)].sort());
});

for (const name of ['renameSync', 'readFileSync']) {
    test(`save: a file that stays locked is left as it is (${name})`, async (t) => {
        pretend(t, 'win32');
        const file = tempFile(t);
        await ranges.save(file, current, Date.parse(now));
        const locked = t.mock.method(fs, name, () => {
            throw Object.assign(new Error('in use'), { code: 'EBUSY' });
        });
        await assert.rejects(ranges.save(file, other, Date.parse(now)), { code: 'EBUSY' });
        assert.equal(locked.mock.callCount(), 10);
        locked.mock.restore();
        assert.deepEqual(fs.readdirSync(path.dirname(file)), ['ranges.json']);
        assert.deepEqual(Object.keys(ranges.load(file).files), Object.keys(current.files));
    });
}

test('save: a damaged file is reported even when the new one cannot be written at once', async (t) => {
    pretend(t, 'win32');
    const file = tempFile(t);
    fs.mkdirSync(path.dirname(file));
    fs.writeFileSync(file, 'damaged');
    const rename = fs.renameSync;
    let writes = 0;
    t.mock.method(fs, 'renameSync', (from, to) => {
        if (to === file && ++writes === 1) throw Object.assign(new Error('in use'), { code: 'EPERM' });
        rename(from, to);
    });
    assert.deepEqual(await ranges.save(file, current, Date.parse(now)), { changed: true, damaged: true });
    assert.equal(writes, 2);
    assert.deepEqual(fs.readdirSync(path.dirname(file)).sort(), ['ranges.bad.json', 'ranges.json']);
});

test('save: a file that the user may not read is set aside, except on Windows', async (t) => {
    pretend(t, 'darwin');
    const file = tempFile(t);
    await ranges.save(file, other, Date.parse(now));
    t.mock.method(fs, 'readFileSync', () => {
        throw Object.assign(new Error('permission denied'), { code: 'EACCES' });
    }, { times: 1 });
    assert.deepEqual(await ranges.save(file, current, Date.parse(now)), { changed: true, damaged: true });
    assert.deepEqual(fs.readdirSync(path.dirname(file)).sort(), ['ranges.bad.json', 'ranges.json']);
    assert.deepEqual(Object.keys(ranges.load(file).files), Object.keys(current.files));
});

test('store: a failed write leaves the old file and no temporary one', async (t) => {
    const file = tempFile(t);
    await ranges.save(file, current, Date.parse(now));
    const folder = path.dirname(file);
    fs.mkdirSync(`${file}.${process.pid}.tmp`); // a folder in the way of the temporary file
    assert.throws(() => ranges.store(file, {}));
    assert.deepEqual(Object.keys(ranges.load(file).files), Object.keys(current.files));
    fs.rmSync(`${file}.${process.pid}.tmp`, { recursive: true, force: true });
    assert.deepEqual(fs.readdirSync(folder), ['ranges.json']);
});
