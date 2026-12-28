// SPDX-License-Identifier: GPL-3.0-or-later
// Shows the status object that show() in main.js builds.
const byId = (id) => document.getElementById(id);

window.stabilis.onStatus((status) => {
    if (!status.title) return; // nothing to show yet
    byId('dot').className = status.state;
    byId('title').textContent = status.title;
    byId('facts').hidden = status.state !== 'watching';
    byId('files').textContent = status.files;
    byId('change').textContent = status.lastChange || 'none since Stabilis was opened';
    byId('notes').replaceChildren(...status.notes.map((text) => {
        const line = document.createElement('p');
        line.textContent = text;
        return line;
    }));
    byId('details').textContent = status.details;
    byId('details').hidden = !status.details;
    byId('closing').textContent = status.closing;
    // A copy that was not installed from the package has no version number
    if (/^\d/.test(status.version)) byId('version').textContent = `Version ${status.version}`;
});
