**These builds aren't signed by Apple yet.**

- **macOS:** drag AuTo-DoTic to Applications, then run once in Terminal: `xattr -dr com.apple.quarantine /Applications/AuTo-DoTic.app`. Or open it once, then System Settings → Privacy & Security → **Open Anyway**.
- **Linux AppImage:** `chmod +x AuTo-DoTic_*.AppImage`, then run it.
- **Linux .deb:** `sudo apt install ./AuTo-DoTic_*_amd64.deb`
- **Linux tray:** on plain GNOME (e.g. Fedora) install the AppIndicator extension to see the tray icon; without it, open AuTo-DoTic again from your launcher to show the window.

Getting started: https://matiasbarrionuevo.github.io/autodotic/getting-started.html
