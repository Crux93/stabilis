// SPDX-License-Identifier: GPL-3.0-or-later
// Stabilis workflow integration for DaVinci Resolve Studio.
//
// On the Edit and Color pages Resolve does not tell an effect the clip's in
// and out points. This small Electron app, run by Resolve (Workspace >
// Workflow Integrations > Stabilis), keeps
// ~/Library/Application Support/Stabilis/ranges.json up to date with the file
// frames of every video piece on the current timeline (ranges.js). The Stabilis
// effect then chooses its crop for those parts only.
// Closing the window only hides it: the app keeps working until Resolve quits,
// and choosing it in the menu again shows the window. Without a connection to
// Resolve there is nothing to keep working, so then closing the window quits.

const { app, BrowserWindow, Menu } = require('electron');
const { execFileSync } = require('child_process');
const { Worker } = require('worker_threads');
const fs = require('fs');
const os = require('os');
const path = require('path');
const ranges = require('./ranges');
const { version } = require('./package.json');

const PLUGIN_ID = 'io.github.hocide.stabilis';
// Resolve's own module, loaded from its developer folder instead of being copied here
const MODULE = '/Library/Application Support/Blackmagic Design/DaVinci Resolve/Developer/' +
    'Workflow Integrations/Examples/SamplePlugin/WorkflowIntegration.node';
const FOLDER = path.join(os.homedir(), 'Library', 'Application Support', 'Stabilis');
const RANGES_FILE = path.join(FOLDER, 'ranges.json');
const POLL_MS = 3000;

// Resolve lists the script on the Edit page only
const SCRIPT_HINT = 'Until this works, run Workspace > Scripts > Stabilis - Update Ranges on the Edit page ' +
    'after editing.';

let mainWindow = null;
let integration = null; // Resolve's module once connected
let resolve = null;
let resolvePid = 0;
let connecting = false;
let checking = false;
let checkAgain = false;
let failures = 0; // checks in a row that Resolve did not answer
let quitting = false;
let lastChange = '';
let damaged = false;
let shown = {};

// What the window shows. state: 'waiting', 'watching' or 'error'; notes: lines of
// plain text; details: technical text for a bug report.
function show(state, title, { files = '', notes = [], details = '' } = {}) {
    const closing = integration
        ? 'Closing this window only hides it: Stabilis keeps working until you quit Resolve.'
        : 'Closing this window quits Stabilis.';
    const next = { state, title, files, lastChange, notes, details, closing, version };
    if (JSON.stringify(next) === JSON.stringify(shown)) return;
    shown = next;
    send();
}

function send() {
    if (mainWindow && !mainWindow.isDestroyed()) mainWindow.webContents.send('status', shown);
}

function resolveIsRunning() {
    if (!resolvePid) return true; // unknown, see watchResolve
    try {
        process.kill(resolvePid, 0);
        return true;
    } catch {
        return false;
    }
}

function watchResolve() {
    try {
        // -a: without it pgrep leaves out its own ancestors, and Resolve is one when it starts this app itself
        const found = execFileSync('/usr/bin/pgrep', ['-a', '-U', String(os.userInfo().uid), '-x', 'Resolve'],
            { encoding: 'utf8' });
        const pids = found.trim().split('\n').map(Number);
        resolvePid = pids.includes(process.ppid) ? process.ppid : pids[0];
    } catch {
        return; // not found: without Resolve the connection fails, and closing the window quits
    }
    new Worker(path.join(__dirname, 'watchdog.js'), { workerData: resolvePid }).unref();
}

// Reads the current timeline and saves its ranges.
async function check() {
    const project = await (await resolve.GetProjectManager()).GetCurrentProject();
    const timeline = project ? await project.GetCurrentTimeline() : null;
    if (!timeline) {
        show('waiting', 'No timeline is open',
            { notes: ['Open a timeline in Resolve. Stabilis then starts watching it by itself.'] });
        return;
    }
    const id = await timeline.GetUniqueId();
    const name = await timeline.GetName();
    const current = {
        key: `${await project.GetUniqueId()}/${id}`,
        timeline: name,
        project: await project.GetName(),
    };
    const { files, nested } = await ranges.readTimeline(timeline);
    // After another timeline or project was opened, calls on the old one can return
    // nothing, which would look like an empty timeline: the next check reads the new one
    const now = await (await resolve.GetProjectManager()).GetCurrentProject();
    const open = now ? await now.GetCurrentTimeline() : null;
    if (!open || (await open.GetUniqueId()) !== id) return;

    let saved;
    try {
        saved = ranges.save(RANGES_FILE, { ...current, files });
    } catch (e) {
        show('error', 'Could not save the ranges file', {
            notes: ['Check that the disk is not full and that you may write to the folder Library > ' +
                'Application Support > Stabilis in your home folder. Stabilis keeps trying.'],
            details: e.message,
        });
        return;
    }
    if (saved.changed) lastChange = new Date().toLocaleTimeString('en-GB');
    damaged = damaged || saved.damaged;

    const notes = [];
    const n = Object.keys(files).length;
    if (!n) notes.push('There are no .mp4 or .mxf clips on this timeline.');
    if (nested) {
        const what = nested === 1
            ? '1 clip is a compound clip, a multicam clip or a nested timeline.'
            : `${nested} clips are compound clips, multicam clips or nested timelines.`;
        notes.push(`${what} Stabilis does not look inside: there the crop is usually chosen for the whole file.`);
    }
    if (damaged) {
        notes.push('The old ranges file was damaged. Stabilis kept it as ranges.bad.json and started a new one.');
    }
    show('watching', `Watching “${name}”`, { files: String(n), notes });
}

// One check at a time; a call during a check runs another one after it.
async function update() {
    if (checking) {
        checkAgain = true;
        return;
    }
    checking = true;
    do {
        checkAgain = false;
        try {
            await check();
            failures = 0;
        } catch (e) {
            // One failure is normal while a project is being opened or closed
            if (++failures < 2) continue;
            show('error', 'Could not read the timeline', {
                notes: ['Stabilis tries again every few seconds. If this message stays, restart Resolve. ' +
                    SCRIPT_HINT],
                details: e.message,
            });
        }
    } while (checkAgain && !quitting);
    checking = false;
}

async function poll() {
    if (quitting) return;
    const start = Date.now();
    await update();
    // Reading a long timeline takes a while: then leave Resolve alone for longer
    setTimeout(poll, Math.max(POLL_MS, 5 * (Date.now() - start)));
}

async function connect() {
    if (integration || connecting || quitting) return;
    connecting = true;
    show('waiting', 'Connecting to Resolve…');
    try {
        let candidate;
        try {
            candidate = require(MODULE);
        } catch (e) {
            show('error', 'A part of Resolve is missing', {
                notes: ['Stabilis needs the file WorkflowIntegration.node, which comes with DaVinci Resolve ' +
                    'Studio. Install Resolve again from the Blackmagic Design website, then open Stabilis again. ' +
                    SCRIPT_HINT],
                details: e.message.split('\n')[0], // the path is in it
            });
            return;
        }
        let reason = '';
        try {
            resolve = (await candidate.Initialize(PLUGIN_ID)) ? await candidate.GetResolve() : null;
        } catch (e) {
            reason = e.message;
        }
        if (!resolve) {
            show('error', 'Could not connect to Resolve', {
                notes: ['Close this window, restart Resolve and choose Workspace > Workflow Integrations > ' +
                    'Stabilis again. ' + SCRIPT_HINT],
                details: reason,
            });
            return;
        }
        integration = candidate;
    } finally {
        connecting = false;
    }
    integration.RegisterCallback('RenderStart', () => update());
    integration.RegisterCallback('ResolveQuit', () => app.quit());
    poll();
}

function showWindow() {
    if (!mainWindow || mainWindow.isDestroyed()) return;
    mainWindow.show();
    mainWindow.focus();
}

app.setName('Stabilis');
// The About window would show Electron's version
app.setAboutPanelOptions({ applicationName: 'Stabilis', applicationVersion: version, version: '' });
// All integrations run in Resolve's own Electron and would share one data folder and
// with it the lock below, so that only one of them could run at a time
const userData = path.join(FOLDER, 'integration');
try {
    fs.mkdirSync(userData, { recursive: true });
    app.setPath('userData', userData);
} catch {
    // The shared folder will do; the window explains the problem when saving fails too
}

// One running copy: opening the plugin again from the menu just shows its window
const first = app.requestSingleInstanceLock();
if (!first) app.quit();
app.on('second-instance', () => {
    showWindow();
    connect(); // another try if the first one failed
});
app.on('activate', showWindow); // a click on the Dock icon
app.on('before-quit', () => {
    quitting = true;
    if (integration && resolveIsRunning()) integration.CleanUp();
});

app.whenReady().then(async () => {
    if (!first) return;
    watchResolve();
    const menus = ['appMenu', 'editMenu', 'windowMenu'].map((role) => ({ role }));
    Menu.setApplicationMenu(Menu.buildFromTemplate(menus));
    mainWindow = new BrowserWindow({
        width: 440,
        height: 350,
        useContentSize: true,
        resizable: false,
        fullscreenable: false,
        title: 'Stabilis',
        webPreferences: { preload: path.join(__dirname, 'preload.js') },
    });
    mainWindow.on('close', (event) => {
        if (integration && !quitting) {
            event.preventDefault();
            mainWindow.hide();
        }
    });
    mainWindow.webContents.on('did-finish-load', send);
    await mainWindow.loadFile(path.join(__dirname, 'index.html'));
    connect();
});
