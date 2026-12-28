// SPDX-License-Identifier: GPL-3.0-or-later
// Development bundle: the Stabilis plugin, installed into the probe's bundle
// folder (the only one in /Library/OFX/Plugins the user has made writable).
// Built with --probe (STABILIS_WITH_PROBE) it also carries the three probe
// variants. Release builds ship Stabilis in a bundle of its own.

#include "ofxCore.h"

OfxPlugin* stabilis_main_plugin();

#ifdef STABILIS_WITH_PROBE
int stabilis_probe_count();
OfxPlugin* stabilis_probe_plugin(int nth);

extern "C" __attribute__((visibility("default"))) int OfxGetNumberOfPlugins(void) { return 1 + stabilis_probe_count(); }

extern "C" __attribute__((visibility("default"))) OfxPlugin* OfxGetPlugin(int nth) {
    return nth == 0 ? stabilis_main_plugin() : stabilis_probe_plugin(nth - 1);
}
#else
extern "C" __attribute__((visibility("default"))) int OfxGetNumberOfPlugins(void) { return 1; }

extern "C" __attribute__((visibility("default"))) OfxPlugin* OfxGetPlugin(int nth) {
    return nth == 0 ? stabilis_main_plugin() : nullptr;
}
#endif
