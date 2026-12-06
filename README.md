# Rust "Oxy-Torrent" Client 🦀🛰️

## EN 
A minimalist, high-performance native torrent client written in Rust.

### Features:
- **Native GUI**: Fast and lightweight interface powered by **GTK4** and **libadwaita**.
- **Pipelining**: Optimized request queue (12 blocks) for maximum bandwidth saturation.
- **Multi-threaded Engine**: Parallel chunk downloads from multiple peers.
- **UDP & HTTP Support**: Compatible with modern UDP trackers (BEP 15) and classic HTTP trackers.
- **Session Persistence**: Automatically remembers and restores your downloads after restart.
- **File Resume**: Smart integrity check (SHA-1) to resume partial downloads without losing data.
- **Theme Support**: Manual Dark and Light modes.

### Requirements:
- Rust toolchain
- GTK4 and libadwaita development files (e.g. `gtk4 libadwaita` on Arch, `libgtk-4-dev libadwaita-1-dev` on Debian/Ubuntu)

### How to run:
1. Run `cargo run --release`.
2. Go to **Settings** to select your download directory.
3. Press **Add Torrent** and pick a `.torrent` file.

## Development Notes 🤖💻

This project is developed with the help of AI tools for parts of the implementation and documentation.

- **AI Assistance:** Used for parts of the networking core, BitTorrent protocol handling, and UI logic.
- **Maintenance:** Architecture, debugging, UX polishing, and quality assurance are handled by the maintainers.
- **Status:** Experimental prototype. Works for everyday use but may require further refactoring for stability.
