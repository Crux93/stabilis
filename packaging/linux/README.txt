Stabilis @VERSION@ for Linux (test version)

Stabilis is an effect for DaVinci Resolve. It steadies clips from Sony cameras
with the gyro data that the camera saved in the file.

This is a test version: nobody has tried it in DaVinci Resolve on Linux yet. So
far only automatic tests have run, on Rocky Linux 8 and Ubuntu, without Resolve.
It works on the processor, not on the graphics card. Please try it on a copy of
a project, and tell us how it works:
https://github.com/Crux93/stabilis/issues

You need
  - DaVinci Resolve Studio 21.1 or newer from the Blackmagic Design website. The
    free edition of version 21.1 for Linux cannot open the H.264 and H.265 files
    of these cameras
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

If you cut one shot into several pieces, every piece gets the crop it needs. If
the picture then changes its size at a cut, switch on "Same zoom for the whole
file" for every piece. Or run the script "Stabilis - Update Ranges" after
editing (Workspace > Scripts, on the Edit page). It also gives all pieces the
same crop. That crop can be smaller than with the switch, because it is chosen
only for the parts on the timeline. The Stabilis window of the Mac version does
not exist here, because DaVinci Resolve has no workflow integrations on Linux.

Remove
  Quit DaVinci Resolve and run
         ./uninstall.sh

A red strip at the top of the picture means that Stabilis cannot stabilize this
clip. The strip says why. It is also in the files you render.

If it does not work
  Stabilis is not in the list of effects:
  1. In Resolve open DaVinci Resolve > Preferences > System > Video Plugins. If
     Stabilis is switched off there, switch it on, save and restart Resolve.
  2. If that does not help, quit Resolve, rename this file and start Resolve
     again:
         ~/.local/share/DaVinciResolve/configs/OFXPluginCacheV2.xml
     Resolve can note in it that a plugin did not load, and then it does not try
     that plugin again, not even a newer version. Without the file it examines
     all plugins again, so this start can take longer.

  Please report every problem: https://github.com/Crux93/stabilis/issues
  Write what you did and what you saw, the name and version of your Linux, your
  graphics card, the version of Resolve and the first line of this text. Attach
  the log:
         ~/.local/share/Stabilis/Logs/stabilis.log
  If there is no such file, write that too: then Resolve did not load Stabilis.
  The log holds the names of your video files and can hold names of folders.
  Look through it before you post it.

Guide: https://github.com/Crux93/stabilis/blob/@REF@/docs/guide.md
Source code of this version: https://github.com/Crux93/stabilis/tree/@REF@

Stabilis is free software under the GNU GPL, version 3 or later, and comes
without any warranty. The licenses are in the folder
Stabilis.ofx.bundle/Contents/Resources. Stabilis is not affiliated with or
endorsed by Sony or Blackmagic Design. Sony is a trademark of Sony Group
Corporation. DaVinci Resolve is a trademark of Blackmagic Design.
