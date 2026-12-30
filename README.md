# Rugina

**The everyday Windows programs, rewritten in Rust.** Twelve small, fast apps that share one look and replace the ones Windows 11 ships with: settings, task manager, calculator, photos, notes, video and music, PDF, screenshots and drawing, clock, voice recorder, terminal, camera, calendar and sticky notes.

![The calendar, the terminal, drawing and sticky notes](images/rugina.png)

Each is a single file of about 12 MB, drawn on the GPU. No account, no ads, and nothing is sent anywhere. The interface is in Romanian only for now; translations are welcome.

| Program | What it is | Instead of |
| --- | --- | --- |
| **Cârma** | settings, what is running now, disk space, calculator | Settings, Task Manager, Calculator |
| **Clipa** | photos | Photos |
| **Foița** | notes and text files | Notepad |
| **Bobina** | video and music | Media Player |
| **Fila** | PDFs | Edge |
| **Blitz** | screenshots and drawing | Snipping Tool, Paint |
| **Cucu** | alarms, timer, stopwatch | Clock |
| **Ecou** | voice recorder | Sound Recorder |
| **Forja** | terminal: PowerShell, cmd, Git Bash, Linux | Windows Terminal |
| **Vizor** | camera: photos and video | Camera |
| **Zile** | calendar, with Romanian holidays and Orthodox Easter | Calendar |
| **Bilet** | sticky notes | Sticky Notes |

**Install:** download `rugina.zip` from [Releases](../../releases/latest), unzip it and run this in its folder:

```powershell
powershell -ExecutionPolicy Bypass -File .\install.ps1
```

It installs for the current user, without administrator rights. The programs are not signed, so Windows may ask whether you trust them. `uninstall.ps1` takes everything out and leaves your files alone. The optional `remove-windows-apps.ps1` backs up and then uninstalls the Windows apps that were replaced; `bring-notes.py`, run before it, moves your Sticky Notes into Bilet and unsaved Notepad text into Foița (it needs Python).

**After installing:** `PrtScn` and `Win+Shift+S` take a screenshot with Blitz, `Win+I` opens Cârma, `Ctrl+Shift+Esc` shows what is running, and right-clicking a folder opens it in Forja. Files open with these programs once you choose them in Windows, under Default apps.

**What it does not do:** it does not replace Windows underneath. Updates, antivirus and your password stay with Windows, and Cârma sends you there when needed. Vizor is new and has not been tried with a real camera yet.

**Build:** Rust 1.100 and the Visual Studio C++ tools, then `sh build.sh`. The programs land in `target/release-fast`, where `install.ps1` finds them.

**Credits:** Rugina is a modified version, dated December 2026, of parts of [Arke](https://github.com/Koimsurai/Arke) (Copyright (C) 2026 Koimsurai, AGPL-3.0) and [Smooth](https://github.com/fursonek/smooth) (GPL-3.0). It is not made or endorsed by their authors. Windows are drawn with [GPUI](https://www.gpui.rs) (Apache-2.0). Licensed under [AGPL-3.0](LICENSE). Written together with Claude.
