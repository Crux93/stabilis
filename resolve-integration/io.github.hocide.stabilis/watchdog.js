// SPDX-License-Identifier: GPL-3.0-or-later
// Ends the app when Resolve's process is gone. After a crash Resolve sends no
// "ResolveQuit", and the app would stay in the Dock without a connection.
// It runs in a worker thread, because a call to Resolve can block the main one,
// and it kills the process, because Resolve's module can also block a normal exit.
const { workerData: resolvePid } = require('worker_threads');

setInterval(() => {
    try {
        process.kill(resolvePid, 0);
    } catch (e) {
        if (e.code === 'ESRCH') process.kill(process.pid, 'SIGKILL');
    }
}, 2000);
