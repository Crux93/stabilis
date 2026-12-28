// SPDX-License-Identifier: GPL-3.0-or-later
// Tests of the integration's platform.js and watchdog.js.

const assert = require('node:assert/strict');
const { spawn } = require('node:child_process');
const { once } = require('node:events');
const path = require('node:path');
const { test } = require('node:test');
const { setTimeout: sleep } = require('node:timers/promises');
const platform = require('../io.github.hocide.stabilis/platform');

const env = { LOCALAPPDATA: 'local', PROGRAMDATA: 'program data', SystemRoot: 'windows' };

test('places: the folders of each system', () => {
    const windows = platform.places('win32', env, 'home');
    assert.equal(windows.folder, path.join('local', 'Stabilis'));
    assert.equal(windows.folderName, '%LOCALAPPDATA%\\Stabilis');
    assert.equal(windows.module, path.join('program data', 'Blackmagic Design', 'DaVinci Resolve', 'Support',
        'Developer', 'Workflow Integrations', 'Examples', 'SamplePlugin', 'WorkflowIntegration.node'));
    const mac = platform.places('darwin', {}, 'home');
    assert.equal(mac.folder, path.join('home', 'Library', 'Application Support', 'Stabilis'));
    assert.match(mac.folderName, /home folder/);
    assert.equal(mac.module, path.join('/Library', 'Application Support', 'Blackmagic Design', 'DaVinci Resolve',
        'Developer', 'Workflow Integrations', 'Examples', 'SamplePlugin', 'WorkflowIntegration.node'));
});

test('listCommand and processIds: the running copies of Resolve', () => {
    assert.deepEqual(platform.listCommand('Resolve', 'win32', env), [path.join('windows', 'System32', 'tasklist.exe'),
        ['/FI', 'IMAGENAME eq Resolve.exe', '/FO', 'CSV', '/NH']]);
    assert.equal(platform.listCommand('Resolve', 'darwin')[0], '/usr/bin/pgrep');
    assert.deepEqual(platform.processIds('"Resolve.exe","1234","Console","1","2,345,678 K"\r\n' +
        '"Resolve.exe","56","Console","1","9,876 K"\r\n'), [1234, 56]);
    assert.deepEqual(platform.processIds('INFO: No tasks are running which match the specified criteria.\r\n'), []);
    assert.deepEqual(platform.processIds('1234\n56\n'), [1234, 56]);
    assert.deepEqual(platform.processIds(''), []);
});

// The real pgrep or tasklist
test('findProcesses: finds this process', { skip: process.platform === 'linux' }, async () => {
    const found = await platform.findProcesses(path.basename(process.execPath, '.exe'));
    assert.ok(found.includes(process.pid), `${process.pid} is not in ${found}`);
    assert.deepEqual(await platform.findProcesses('stabilis-no-such-program'), []);
});

function run(code) {
    return spawn(process.execPath, ['-e', code], { stdio: 'inherit' });
}

test('watchdog: ends the app when no watched process is left, and not before', async (t) => {
    const [gone, resolve] = [run(''), run('setInterval(() => {}, 1000)')];
    await once(gone, 'exit');
    assert.equal(platform.isRunning(gone.pid), false);
    assert.equal(platform.isRunning(resolve.pid), true);
    const file = path.join(__dirname, '..', 'io.github.hocide.stabilis', 'watchdog.js');
    const options = { workerData: [gone.pid, resolve.pid] };
    const app = run(`new (require('worker_threads').Worker)(${JSON.stringify(file)}, ${JSON.stringify(options)})`);
    t.after(() => [resolve, app].forEach((child) => child.kill('SIGKILL')));
    await sleep(5000);
    assert.equal(app.exitCode ?? app.signalCode, null);
    resolve.kill('SIGKILL');
    await once(app, 'exit');
});
