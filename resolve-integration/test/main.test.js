// SPDX-License-Identifier: GPL-3.0-or-later
// Tests of the integration's main.js without Electron and Resolve. It runs in this process with
// stand-ins for both, for the search for Resolve's process, for the watchdog and for setTimeout.

const assert = require('node:assert/strict');
const childProcess = require('node:child_process');
const { EventEmitter } = require('node:events');
const fs = require('node:fs');
const Module = require('node:module');
const os = require('node:os');
const path = require('node:path');
const { test } = require('node:test');
const { setTimeout: sleep } = require('node:timers/promises');

const FOLDER = path.join(__dirname, '..', 'io.github.hocide.stabilis');
const CLIP = path.join('v', 'C0001.MP4');
const SEARCH_MS = 60000; // as in main.js

// They stay for the whole file: nothing that main.js still does after a test may reach
// Resolve's real module or set a real timer
let standIns = {}, timers = [];
const load = Module._load;
Module._load = function (request, ...rest) {
    return standIns[path.basename(request)] ?? load.call(this, request, ...rest);
};
globalThis.setTimeout = (callback, ms) => timers.push([callback, ms]);

const returns = (methods) => Object.fromEntries(
    Object.entries(methods).map(([name, value]) => [name, async () => value]));

// Resolve's API with one clip on the timeline "Edit"
function fakeResolve() {
    const item = returns({
        GetMediaPoolItem: {
            GetClipProperty: async (name) => ({ 'File Path': CLIP, Type: 'Video', Frames: '876' })[name],
        },
        GetClipEnabled: true, GetSourceStartFrame: 300, GetSourceEndFrame: 600,
    });
    const timeline = returns({
        GetUniqueId: 't1', GetName: 'Edit', GetTrackCount: 1, GetIsTrackEnabled: true, GetItemListInTrack: [item],
    });
    const project = returns({ GetUniqueId: 'p1', GetName: 'Film', GetCurrentTimeline: timeline });
    return returns({ GetProjectManager: returns({ GetCurrentProject: project }) });
}

async function until(what, condition) {
    for (let tries = 1000; !condition(); tries--) {
        assert.ok(tries, `waited in vain: ${what}`);
        await sleep(5);
    }
}

// Starts main.js. search: stands in for execFile and gets its callback; connects: what Initialize
// returns; first: whether this is the only running copy. The result: log (what happened, in order),
// status() (what the window shows), timers ([function, ms]) and the objects main.js works with.
function start(t, { search = found, connects = true, first = true } = {}) {
    const home = fs.mkdtempSync(path.join(os.tmpdir(), 'stabilis-test-'));
    t.after(() => fs.rmSync(home, { recursive: true }));
    const env = { HOME: home, LOCALAPPDATA: home, PROGRAMDATA: home };
    const before = Object.fromEntries(Object.keys(env).map((name) => [name, process.env[name]]));
    Object.assign(process.env, env);
    t.after(() => Object.entries(before).forEach(([name, value]) => {
        if (value === undefined) delete process.env[name];
        else process.env[name] = value;
    }));

    const log = [], callbacks = {};
    timers = [];
    const run = { log, timers, callbacks, home, watched: null, window: null };
    run.status = () => run.window?.sent.at(-1) ?? {};

    const app = Object.assign(new EventEmitter(), {
        setName() {},
        setAboutPanelOptions() {},
        setPath: (name, folder) => { run[name] = folder; },
        requestSingleInstanceLock: () => first,
        whenReady: async () => {},
        quit() {
            log.push('quit');
            app.emit('before-quit');
            run.window?.close();
        },
    });
    class BrowserWindow extends EventEmitter {
        sent = [];
        destroyed = false;
        webContents = Object.assign(new EventEmitter(), {
            send: (channel, status) => { if (channel === 'status') this.sent.push(status); },
        });

        constructor({ show = true }) {
            super();
            this.visible = show;
            run.window = this;
        }

        async loadFile(file) {
            fs.accessSync(file);
            await sleep(1);
            this.webContents.emit('did-finish-load');
        }

        isDestroyed() { return this.destroyed; }
        isMinimized() { return false; }
        show() { this.visible = true; }
        hide() { this.visible = false; }
        focus() {}

        // Electron ends the app with its last window
        close() {
            let prevented = false;
            this.emit('close', { preventDefault: () => { prevented = true; } });
            if (prevented || this.destroyed) return;
            this.destroyed = true;
            if (!log.includes('quit')) app.quit();
        }
    }
    class Worker {
        constructor(file, { workerData }) {
            fs.accessSync(file);
            log.push('watchdog');
            run.watched = workerData;
        }

        unref() {}
    }
    const integration = {
        async Initialize() {
            log.push('Initialize');
            return connects;
        },
        GetResolve: async () => fakeResolve(),
        RegisterCallback: (name, callback) => { callbacks[name] = callback; },
        CleanUp: () => log.push('CleanUp'),
    };
    const execFile = (_file, _args, _options, callback) => {
        log.push('search');
        search(callback);
    };
    standIns = {
        electron: { app, BrowserWindow, Menu: { buildFromTemplate: (menus) => menus, setApplicationMenu() {} } },
        child_process: { ...childProcess, execFile },
        worker_threads: { Worker },
        'WorkflowIntegration.node': integration,
    };

    for (const file of Object.keys(require.cache)) if (file.startsWith(FOLDER)) delete require.cache[file];
    require(path.join(FOLDER, 'main.js'));
    return Object.assign(run, { app, search: (next) => { search = next; } });
}

// Answers of the search. This process stands in for Resolve: it runs as long as the test does.
const found = (callback) => callback(null, `${process.pid}\n`);
const nothing = (callback) => callback(Object.assign(new Error('Command failed'), { code: 1 }), '');
const blocked = () => { throw Object.assign(new Error('spawn EPERM'), { code: 'EPERM' }); };

async function watching(run) {
    await until('the timeline is watched', () => run.status().state === 'watching');
    await until('the next look is planned', () => run.timers.some(([, ms]) => ms !== SEARCH_MS));
}

// Checks what a connected app has done
async function assertWatching(run) {
    await watching(run);
    assert.equal(run.status().title, 'Watching “Edit”');
    assert.equal(run.status().files, '1');
    const folder = path.dirname(run.userData);
    assert.ok(folder.startsWith(run.home));
    const { files } = JSON.parse(fs.readFileSync(path.join(folder, 'ranges.json'), 'utf8'));
    assert.deepEqual(files[CLIP].ranges, [[300, 599]]);
}

test('start: shows the window, starts the watchdog, connects and saves the ranges', async (t) => {
    const run = start(t);
    await assertWatching(run);
    assert.ok(run.window.visible);
    assert.deepEqual(run.log, ['search', 'watchdog', 'Initialize']);
    assert.deepEqual(run.watched, [process.pid]);
});

test('start: only the process that started the app is watched when several run', async (t) => {
    const run = start(t, { search: (callback) => callback(null, `${process.pid}\n${process.ppid}\n`) });
    await watching(run);
    assert.deepEqual(run.watched, [process.ppid]);
});

for (const [what, search] of [['cannot be started', blocked], ['finds nothing', nothing]]) {
    test(`a search that ${what}: connects without the watchdog and searches again later`, async (t) => {
        const run = start(t, { search });
        await assertWatching(run);
        assert.deepEqual(run.log, ['search', 'Initialize']);
        const next = () => run.timers.filter(([, ms]) => ms === SEARCH_MS);
        assert.equal(next().length, 1);
        await next()[0][0]();
        assert.equal(next().length, 2); // still nothing
        run.search(found);
        await next()[1][0]();
        assert.equal(next().length, 2);
        assert.deepEqual(run.log, ['search', 'Initialize', 'search', 'search', 'watchdog']);
        assert.deepEqual(run.watched, [process.pid]);
    });
}

test('chosen again during the search: the watchdog still comes before the only connection', async (t) => {
    let answer;
    const run = start(t, { search: (callback) => { answer = callback; } });
    await until('the window', () => run.window);
    run.app.emit('second-instance');
    await sleep(100);
    assert.equal(run.status().title, 'Connecting to Resolve…');
    assert.deepEqual(run.log, ['search']);
    found(answer);
    await assertWatching(run);
    assert.deepEqual(run.log, ['search', 'watchdog', 'Initialize']);
});

test('closed during the search: ends without connecting', async (t) => {
    let answer;
    const run = start(t, { search: (callback) => { answer = callback; } });
    await until('the message', () => run.status().title);
    run.window.close();
    found(answer);
    await sleep(100);
    assert.ok(run.window.destroyed);
    assert.ok(run.log.includes('quit'));
    assert.ok(!run.log.includes('Initialize'));
});

test('a second copy ends at once', async (t) => {
    const run = start(t, { first: false });
    await sleep(100);
    assert.deepEqual(run.log, ['quit']);
    assert.equal(run.window, null);
});

test('closing the window hides it, and choosing Stabilis again shows it', async (t) => {
    const run = start(t);
    await watching(run);
    run.window.close();
    assert.equal(run.window.destroyed, false);
    assert.equal(run.window.visible, false);
    run.app.emit('second-instance');
    assert.ok(run.window.visible);
    await sleep(100);
    assert.deepEqual(run.log, ['search', 'watchdog', 'Initialize']); // no second connection
});

test('Resolve quitting ends the app', async (t) => {
    const run = start(t);
    await watching(run);
    run.callbacks.ResolveQuit();
    assert.ok(run.window.destroyed);
    assert.deepEqual(run.log.slice(3), ['quit', 'CleanUp']);
});

test('without a connection: says so, tries again when chosen again, and closing the window ends the app', async (t) => {
    const run = start(t, { connects: false });
    const failed = () => run.window?.sent.filter(({ title }) => title === 'Could not connect to Resolve').length;
    await until('the message', () => failed() === 1);
    run.app.emit('second-instance');
    await until('the message again', () => failed() === 2);
    run.window.close();
    assert.ok(run.window.destroyed);
    assert.deepEqual(run.log, ['search', 'watchdog', 'Initialize', 'Initialize', 'quit']);
});
