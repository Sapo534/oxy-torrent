# Rust "Oxy-Torrent" Client 🦀🛰️

## EN 
A minimalist, high-performance native torrent client written in Rust.

### Features:
- **Native GUI**: Fast and lightweight interface powered by **Slint** (Windows 11 Fluent style).
- **Pipelining**: Optimized request queue (32 blocks) for maximum bandwidth saturation.
- **Multi-threaded Engine**: Parallel chunk downloads from multiple peers.
- **UDP & HTTP Support**: Compatible with modern UDP trackers (BEP 15) and classic HTTP trackers.
- **Session Persistence**: Automatically remembers and restores your downloads after restart.
- **File Resume**: Smart integrity check (SHA-1) to resume partial downloads without losing data.
- **Theme Support**: Includes both Dark and Light modes.

### How to run:
1. Download the latest `oxy-torrent.exe` from **Releases**.
2. Launch the application.
3. Go to **Settings** to select your download directory.
4. Use the **"Add Torrent"** button or drag-and-drop a `.torrent` file into the window.

## Development Notes 🤖💻

This project is developed with the help of AI tools for parts of the implementation and documentation.

- **AI Assistance:** Used for parts of the networking core, BitTorrent protocol handling, and UI logic.
- **Maintenance:** Architecture, debugging, UX polishing, and quality assurance are handled by the maintainers.
- **Status:** Experimental prototype. Works for everyday use but may require further refactoring for stability.
