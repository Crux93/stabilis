// SPDX-License-Identifier: GPL-3.0-or-later
// What differs between macOS and Windows. Resolve has no workflow integrations on Linux.
// Nothing here needs Electron. The folders are the ones in ofx/shell/platform.h.

const { execFile } = require('child_process');
const os = require('os');
const path = require('path');

// folder: where Stabilis keeps its files; folderName: the same for a message to the user;
// module: Resolve's own module, loaded from its developer folder instead of being copied here.
function places(platform = process.platform, env = process.env, home = os.homedir()) {
    const sample = ['Developer', 'Workflow Integrations', 'Examples', 'SamplePlugin', 'WorkflowIntegration.node'];
    if (platform === 'win32') {
        return {
            folder: path.join(env.LOCALAPPDATA, 'Stabilis'),
            folderName: '%LOCALAPPDATA%\\Stabilis',
            module: path.join(env.PROGRAMDATA, 'Blackmagic Design', 'DaVinci Resolve', 'Support', ...sample),
        };
    }
    return {
        folder: path.join(home, 'Library', 'Application Support', 'Stabilis'),
        folderName: 'Library > Application Support > Stabilis in your home folder',
        module: path.join('/Library', 'Application Support', 'Blackmagic Design', 'DaVinci Resolve', ...sample),
    };
}

// The command that lists the running copies of a program: [file, arguments].
function listCommand(program, platform = process.platform, env = process.env) {
    if (platform === 'win32') {
        const filter = `IMAGENAME eq ${program}.exe`;
        return [path.join(env.SystemRoot, 'System32', 'tasklist.exe'), ['/FI', filter, '/FO', 'CSV', '/NH']];
    }
    // -a: without it pgrep leaves out its own ancestors, and Resolve is one when it starts this app itself
    return ['/usr/bin/pgrep', ['-a', '-U', String(os.userInfo().uid), '-x', program]];
}

// The process ids in its output. pgrep prints one per line, tasklist prints lines like
// "Resolve.exe","1234","Console","1","2,345,678 K" or a sentence when there is none.
function processIds(output) {
    return [...output.matchAll(/^(?:"[^"]*",")?(\d+)\b/gm)].map((match) => Number(match[1]));
}

// The process ids of a program; none when it does not run or the command failed.
async function findProcesses(program) {
    const options = { encoding: 'utf8', windowsHide: true, timeout: 10000 }; // no console window flashes up
    try {
        const [file, args] = listCommand(program);
        return await new Promise((done) => {
            execFile(file, args, options, (_error, output) => done(processIds(output)));
        });
    } catch {
        return []; // some errors, like a command blocked by a policy, are thrown instead of handed over
    }
}

// Any other error than "no such process" (another user's process, for example) means that it runs.
function isRunning(pid) {
    try {
        process.kill(pid, 0);
        return true;
    } catch (e) {
        return e.code !== 'ESRCH';
    }
}

module.exports = { places, listCommand, processIds, findProcesses, isRunning };
