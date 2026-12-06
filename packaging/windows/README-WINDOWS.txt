Oxy-Torrent for Windows
=======================

Requirements
------------
- Windows 10 or 11, 64-bit.
- No separate GTK installation is needed; the GTK4/libadwaita runtime and
  required DLLs are bundled in this folder.

Running
-------
1. Extract the whole archive (do not run from inside the zip).
2. Double-click `oxy-torrent.bat`.
   The launcher configures the bundled runtime and starts Oxy-Torrent.

Notes
-----
- `oxy-torrent.bat` creates `lib\gdk-pixbuf-2.0\2.10.0\loaders.cache` on the
  first run. This is normal and keeps the bundle portable between machines.
- `config.json` and the `session` folder are created next to the executable.
- This is an experimental pre-release. Single-file torrents are supported;
  multi-file layout is still in progress.
