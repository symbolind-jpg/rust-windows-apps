# Rust Apps for Windows

**The everyday Windows programs, rewritten in Rust.** Seventeen small, fast apps that share one look and replace the ones Windows 11 ships with: settings, task manager, calculator, photos, notes, video and music, PDF, screenshots and drawing, clock, voice recorder, terminal, camera, calendar, sticky notes, archives, Word and Excel files, fonts, backups and the desktop's right-click menu.

![The calendar, the terminal, drawing and sticky notes](images/windows.png)

Each is a single file, drawn on the GPU. No account, no ads, and nothing is sent anywhere. In English and Romanian: they follow Windows, and you can change it in Settings.

| Program | What it does | Instead of |
| --- | --- | --- |
| **Settings** | Wi-Fi, Bluetooth, screens, sound, night light, time, updates, apps, what is running now, disk space, calculator | Settings, Task Manager, Calculator |
| **Photos** | pictures | Photos |
| **Notes** | notes and text files | Notepad |
| **Player** | video and music, with subtitles, sound tracks, speed, chapters, playlists and internet addresses | Media Player, VLC |
| **PDF** | reads, searches, highlights, writes on, signs, fills in, prints and rearranges PDFs | Edge, Acrobat Reader |
| **Capture** | screenshots, drawing, copying text from the screen, filming it | Snipping Tool, Paint |
| **Clock** | alarms, timer, stopwatch | Clock |
| **Recorder** | voice recorder | Sound Recorder |
| **Terminal** | PowerShell, cmd, Git Bash, Linux | Windows Terminal |
| **Camera** | photos and video | Camera |
| **Calendar** | calendar, with Romanian holidays and Orthodox Easter | Calendar |
| **Sticky** | sticky notes | Sticky Notes |
| **Archive** | opens zip, rar, 7z and tar, makes zip and 7z | the zip folders in Windows, 7-Zip |
| **Documents** | reads and changes Word and Excel files and CSV, shows PowerPoint | Word and Excel, for everyday things |
| **Fonts** | shows every font, installs and removes your own | Fonts in Settings |
| **Backup** | copies the folders you choose to another disk, every day, every week or when you press | File History |
| **Desktop** | the menu you get when you right-click the desktop (hold `Shift` for the Windows one) | the one in Windows |

They also open and save files through a window of their own, not the one in Windows. Settings can turn it on for other programs too, under Look; it is off until you do. Older programs, programs that run as administrator, 32-bit ones and those that add controls of their own to the window keep the one in Windows, and it also comes back if ours does not open.

**In Documents:** `.docx` text with bold, italic, underline, lists, tables and pictures; `.xlsx` and `.csv` with formulas; `.xls` and `.ods` can be read and saved as `.xlsx`. What it does not understand in a file stays in it when you save. It does not print, does not open the old `.doc` and `.ppt`, and only shows presentations (`F5` for the whole screen).

**In Archive:** opens zip, rar, 7z, tar, gz, bz2, xz and zst, adds, renames and deletes inside a zip. A rar with a password does not open.

**In Backup:** nothing is copied until you choose the folders and the place. The copy is plain files you can open anywhere. What you change or delete is kept by day in `Older versions`; Backup never deletes anything.

**In PDF:** find words even in scanned pages, highlight, underline, strike, draw, type anywhere, add notes and pictures, draw or type your signature, fill in forms, turn, move, add, take out and delete pages, open files with a password, make a file smaller for e-mail. What you add is saved as standard PDF notes, so other readers show it too. A signature here is a picture, not an electronic one with a certificate.

**In Player:** `F1` shows every key. Volume goes up to 200%, and the sound can come earlier or later than the picture. `.srt`, `.ass`, `.vtt` and `.sub` subtitles, with their size and delay; picture subtitles (PGS, VobSub) are not shown, and films with only DTS or TrueHD sound play without it.

**Install:** download `rust-windows-apps.zip` from [Releases](../../releases/latest), unzip it and run this in its folder:

```powershell
powershell -ExecutionPolicy Bypass -File .\install.ps1
```

It installs for the current user, without administrator rights. The programs are not signed, so Windows may ask whether you trust them. `uninstall.ps1` takes everything out and leaves your files alone. The optional `remove-windows-apps.ps1` backs up and then uninstalls the Windows apps that were replaced; `bring-notes.ps1`, run before it, moves your Sticky Notes into Sticky and unsaved Notepad text into Notes.

**After installing:** `PrtScn` and `Win+Shift+S` let you pick a part of the screen and copy it, ready to paste (open Capture from Start to draw on it), `Win+Shift+T` copies the text in a part of the screen, `Win+Shift+R` films it and, pressed again, stops, `Win+I` opens our Settings, `Ctrl+Shift+Esc` shows what is running, and right-clicking a folder opens it in our Terminal. Files open with these programs once you choose them in Windows, under Default apps.

**What it does not do:** it does not replace Windows underneath. The sign-in screen (Settings can give it your desktop's picture), the question before a program gets administrator rights, antivirus, your password and the choice of default apps stay with Windows, and our Settings sends you there when needed. Programs that are not in this list keep their own menus. Camera is new: photos were tried on one laptop, video has not been tried yet.

**Build:** Rust 1.100 and the Visual Studio C++ tools, then `sh build.sh`. The programs land in `target/release-fast`, where `install.ps1` finds them.

**Credits:** This is a modified version, dated December 2026, of parts of [Arke](https://github.com/Koimsurai/Arke) (Copyright (C) 2026 Koimsurai, AGPL-3.0) and [Smooth](https://github.com/fursonek/smooth) (GPL-3.0). It is not made or endorsed by their authors. Windows are drawn with [GPUI](https://www.gpui.rs) (Apache-2.0). The licences of all the libraries inside are in [THIRD-PARTY-LICENSES.txt](THIRD-PARTY-LICENSES.txt). Licensed under [AGPL-3.0](LICENSE). Written together with Claude.
