# Rust Apps for Windows

**The everyday Windows programs, rewritten in Rust.** Twelve small, fast apps that share one look and replace the ones Windows 11 ships with: settings, task manager, calculator, photos, notes, video and music, PDF, screenshots and drawing, clock, voice recorder, terminal, camera, calendar and sticky notes.

![The calendar, the terminal, drawing and sticky notes](images/windows.png)

Each is a single file of about 12 MB, drawn on the GPU. No account, no ads, and nothing is sent anywhere. The interface is in Romanian only for now; translations are welcome.

| Program | What it is | Instead of |
| --- | --- | --- |
| **Settings** | settings, what is running now, disk space, calculator | Settings, Task Manager, Calculator |
| **Photos** | pictures | Photos |
| **Notes** | notes and text files | Notepad |
| **Player** | video and music | Media Player |
| **PDF** | PDFs | Edge |
| **Capture** | screenshots, drawing, copying text from the screen, filming it | Snipping Tool, Paint |
| **Clock** | alarms, timer, stopwatch | Clock |
| **Recorder** | voice recorder | Sound Recorder |
| **Terminal** | terminal: PowerShell, cmd, Git Bash, Linux | Windows Terminal |
| **Camera** | camera: photos and video | Camera |
| **Calendar** | calendar, with Romanian holidays and Orthodox Easter | Calendar |
| **Sticky** | sticky notes | Sticky Notes |

**Install:** download `rust-windows-apps.zip` from [Releases](../../releases/latest), unzip it and run this in its folder:

```powershell
powershell -ExecutionPolicy Bypass -File .\install.ps1
```

It installs for the current user, without administrator rights. The programs are not signed, so Windows may ask whether you trust them. `uninstall.ps1` takes everything out and leaves your files alone. The optional `remove-windows-apps.ps1` backs up and then uninstalls the Windows apps that were replaced; `bring-notes.ps1`, run before it, moves your Sticky Notes into Sticky and unsaved Notepad text into Notes.

**After installing:** `PrtScn` and `Win+Shift+S` let you pick a part of the screen and copy it, ready to paste (open Capture from Start to draw on it), `Win+Shift+T` copies the text in a part of the screen, `Win+Shift+R` films it and, pressed again, stops, `Win+I` opens our Settings, `Ctrl+Shift+Esc` shows what is running, and right-clicking a folder opens it in our Terminal. Files open with these programs once you choose them in Windows, under Default apps.

**What it does not do:** it does not replace Windows underneath. Updates, antivirus and your password stay with Windows, and our Settings sends you there when needed. Camera is new: photos were tried on one laptop, video has not been tried yet.

**Build:** Rust 1.100 and the Visual Studio C++ tools, then `sh build.sh`. The programs land in `target/release-fast`, where `install.ps1` finds them.

**Credits:** This is a modified version, dated December 2026, of parts of [Arke](https://github.com/Koimsurai/Arke) (Copyright (C) 2026 Koimsurai, AGPL-3.0) and [Smooth](https://github.com/fursonek/smooth) (GPL-3.0). It is not made or endorsed by their authors. Windows are drawn with [GPUI](https://www.gpui.rs) (Apache-2.0). Licensed under [AGPL-3.0](LICENSE). Written together with Claude.
