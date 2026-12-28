// SPDX-License-Identifier: GPL-3.0-or-later
// Runs the installation check of distribution.xml against a stand-in for
// Installer's `system` and `my` objects: it may warn, but never stop.
//   node --test packaging/macos/test/installation_check.test.js

const assert = require('node:assert');
const fs = require('node:fs');
const path = require('node:path');
const test = require('node:test');
const vm = require('node:vm');

const xml = fs.readFileSync(path.join(__dirname, '..', 'distribution.xml'), 'utf8');
const script = xml.match(/<script><!\[CDATA\[([\s\S]*?)\]\]><\/script>/)[1];
const call = xml.match(/<installation-check script="([^"]+)"/)[1];

function compareVersions(a, b) {
    const [x, y] = [a, b].map((v) => v.split('.').map(Number));
    for (let i = 0; i < Math.max(x.length, y.length); i++) {
        const difference = (x[i] || 0) - (y[i] || 0);
        if (difference) return Math.sign(difference);
    }
    return 0;
}

// `info`: Resolve's Info.plist, null if Resolve is not installed
function run(info, files = {}) {
    const my = { result: {} };
    const system = {
        compareVersions,
        files: { fileExistsAtPath: () => info !== null, plistAtPath: () => info, ...files },
    };
    return { passed: vm.runInNewContext(`${script}\n${call}`, { my, system }), result: my.result };
}

test('accepts Resolve 21.1 and newer', () => {
    for (const version of ['21.1', '21.1.0', '21.2.2', '22', '100.0'])
        assert.strictEqual(run({ CFBundleShortVersionString: version }).passed, true, version);
});

test('warns about an older Resolve and names its version', () => {
    for (const version of ['21.0.4', '20.3', '9']) {
        const { passed, result } = run({ CFBundleShortVersionString: version });
        assert.strictEqual(passed, false, version);
        assert.strictEqual(result.type, 'Warn');
        assert.ok(result.title && result.message.includes(version));
    }
});

test('warns when Resolve is missing', () => {
    const { passed, result } = run(null);
    assert.strictEqual(passed, false);
    assert.strictEqual(result.type, 'Warn');
    assert.ok(result.title && result.message);
});

test('lets the installation go on when it cannot tell', () => {
    const broken = () => { throw new Error('no access'); };
    assert.strictEqual(run({}).passed, true);
    assert.strictEqual(run({ CFBundleShortVersionString: 'beta' }).passed, true);
    assert.strictEqual(run(undefined).passed, true);
    assert.strictEqual(run({}, { plistAtPath: () => null }).passed, true);
    assert.strictEqual(run({}, { plistAtPath: broken }).passed, true);
    assert.strictEqual(run({}, { fileExistsAtPath: broken }).passed, true);
});
