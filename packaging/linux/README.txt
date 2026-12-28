Stabilis @VERSION@ for Linux (test version)

Stabilis is an effect for DaVinci Resolve. It steadies clips from Sony cameras
with the gyro data that the camera saved in the file.

This is a test version: nobody has tried it in DaVinci Resolve on Linux yet. So
far only automatic tests have run, on Rocky Linux 8 and Ubuntu, without Resolve.
It works on the processor, not on the graphics card. Please try it on a copy of
a project, and tell us how it works:
https://github.com/Hocide/stabilis/issues

You need
  - DaVinci Resolve 21.1 or newer from the Blackmagic Design website
  - 64-bit Linux on an Intel or AMD processor, Rocky Linux 8 or newer, or
    another one with glibc 2.28 or newer
  - original files from the camera: proxies and converted copies have no gyro
    data

Install or update
  1. Save your work and quit DaVinci Resolve.
  2. Open a terminal in this folder and run
         ./install.sh
     It asks for your password if the effect has to go into a system folder.
     "./install.sh --help" shows which files go where.
  3. Start DaVinci Resolve. On the Edit page open Effects > Open FX > Filters
     and drag Stabilis onto a clip.

In Resolve Studio there are also two scripts in Workspace > Scripts, on the Edit
page. After editing, run "Stabilis - Update Ranges": it tells the effect which
parts of each clip are on the timeline, so that the crop is chosen for those
parts only. The Stabilis window of the Mac version does not exist here, because
DaVinci Resolve has no workflow integrations on Linux.

Remove
  Quit DaVinci Resolve and run
         ./uninstall.sh

A red strip at the top of the picture means that Stabilis cannot stabilize this
clip. The strip says why. It is also in the files you render.

Guide: https://github.com/Hocide/stabilis/blob/v@VERSION@/docs/guide.md
Source code of this version: https://github.com/Hocide/stabilis/tree/v@VERSION@

Stabilis is free software under the GNU GPL, version 3 or later, and comes
without any warranty. The licenses are in the folder
Stabilis.ofx.bundle/Contents/Resources. Stabilis is not affiliated with or
endorsed by Sony or Blackmagic Design. Sony is a trademark of Sony Group
Corporation. DaVinci Resolve is a trademark of Blackmagic Design.
