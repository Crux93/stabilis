// SPDX-License-Identifier: GPL-3.0-or-later
// Passes the status from the main process to the page (sandboxed, context isolated).
const { contextBridge, ipcRenderer } = require('electron');

contextBridge.exposeInMainWorld('stabilis', {
    onStatus: (callback) => ipcRenderer.on('status', (_event, status) => callback(status)),
});
