// SPDX-License-Identifier: GPL-3.0-or-later
// Property names DaVinci Resolve adds to OpenFX. Resolve's own header carries
// no license, so the names are defined here; the strings are what Resolve uses.
#pragma once

// Page the instance lives on: "Edit", "Color" or "Fusion".
// String; passed in the inArgs of kOfxActionCreateInstance only.
#define kResolvePropPage "OfxImageEffectPropResolvePage"

// Path of the source media file. String; instance property, read-only.
#define kResolvePropSrcFilePath "OfxImageEffectPropSrcFilePath"

// Source frame being rendered. Int; in the inArgs of kOfxImageEffectActionRender.
#define kResolvePropSrcFrame "OfxImageEffectPropSrcFrame"

// "true" if the output of a pixel depends only on the same input pixel; Resolve
// then also runs the effect during LUT generation. Must stay "false" for a warp.
#define kResolvePropNoSpatialAwareness "OfxImageEffectPropNoSpatialAwareness"
