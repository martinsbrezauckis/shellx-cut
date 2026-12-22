This changelog records release notes for ShellX Cut. For older versions, see the [GitHub releases page](https://github.com/martinsbrezauckis/shellx-cut/releases).

## 0.6.209 - 2026-12-22

- On Windows, you can now choose OBS Virtual Camera in Record. Start the virtual camera in OBS first.
- Bugfixes.

## 0.6.208 - 2026-12-20

- In Record, choose Polished MP4 file to save an edited video without adding a clip to your timeline.
- When you place a title anywhere on the picture, choose its size, color and background. Drag the title or use the arrow keys to position it.
- In the Export menu, choose styled ASS or karaoke ASS. Karaoke highlights words using timing estimated from each caption's duration.
- In the Manual, use Copy page to copy the open article and its steps.
- Bugfixes.

## 0.6.207 - 2026-12-18

- On an unlocked timeline track, press Tab to reach the crossfade control between two media clips, then Enter or Space to open it.
- When you stop recording, Cut warns if the computer audio it sampled was silent or very quiet. You can dismiss a recording confirmation when there are no warnings or errors.
- When you set up captions, Cut checks free space if the drive reports it. You can review available license information for caption tools and models.
- Bugfixes.

## 0.6.206 - 2026-12-12

**Install and update**

- From this version on, if a downloaded update does not match its signed release record, Cut checks the release again and retries once by itself; if it still does not match, it says so in plain words and offers Retry. Nothing that fails a check is ever installed.
- The update status in the top bar, About and Settings now comes from one place, so all three always show the same, newest state.
- When an update was not installed and Cut asks whether to Retry, About and the top bar now show the reason and Install & restart instead of a spinning “Installing…”. Connected agents can read the same state.

**Security**

- When Cut starts, it now uses an engine that is already running only if that engine proves it is Cut's own. Before, another program on the computer that answered on Cut's usual local port could be taken for Cut's engine. If that port is busy, Cut now runs on another local port and tells you once; Agent control shows the address for connected agents.
- The `cutd` command line and the MCP connector for agents now send commands only to an engine that proves it is Cut's own, and no longer hang when something else answers on Cut's port. A connector started before Cut reaches Cut as soon as Cut is open.
- Only one Cut engine can use a data folder at a time. A second one stops and asks you to close the other copy of Cut and retry.
- The engine log is now kept in your account's private folder that only you can read (Linux: `~/.local/state/shellx-cut`, macOS: `~/Library/Logs/ShellX Cut`, Windows: `%LOCALAPPDATA%\ShellX Cut`) instead of the shared temporary folder, where on Linux other users of the computer could read it. If you choose your own data folder with `SHELLX_CUT_HOME`, the log is kept there instead, so keep that folder private. Cut removes its own old log from the temporary folder. When the log grows past 4 MiB, the next start keeps it as a backup instead of cutting it, so the last update error stays readable.

## 0.6.205 - 2026-12-07

**Easier**

- Revealing a source file (Source file in Source Monitor and Reveal Source File on the timeline) now reports that it asked your system file manager to open, instead of claiming the file was already shown, and tells you how to open the folder or check the asset if the launch fails.
- Choosing or clearing the default export folder now reports a clear error with a next step if saving the setting fails.
- Moving Cut's data folder (`SHELLX_CUT_HOME`) now moves plugin permissions and your automatic-update setting along with your projects and app state.
- Very large crafted titles, shapes and motion templates (oversized text, huge font sizes, too many layers or too much text-shaping work) are refused up front with a clear message and next step, while long titles and word-by-word captions keep working.
- In Agent Chat, Settings, Inspector, Source Monitor, the Command Palette, Review, preflight warnings and storyboards, labels, keyboard focus and small wording match what each control does: New chat and conversation rows are cleanly labeled for assistive technology, the caption size and saved-look name fields have visible labels, an unseekable waveform stays in the Tab order with its reason, storyboard times round cleanly before splitting into minutes and seconds, Cancel in the preflight warning uses the quiet button style, the Command Palette shows your system's shortcut key, Review disclosures announce their state, and Generate uses consistent “cancelled” spelling.
- Fallback screenshots for connected agents now keep scrolled menus and panels at their live scroll positions without extra scrollbars in small windows, and on Linux in the Light theme with the Music drawer open no longer show an extra grey horizontal line near the bottom.
- The README, public docs and agent guides now document **Source > Fit to fill gap…**, explain when an installed engine picks a hardware-capable FFmpeg automatically, complete the Ubuntu build package list, clarify when a Linux AppImage updates in-app versus showing a release link, and fix five details in the agent guides (fresh receipts after edits, silence check scope, voiceover playhead tracking, export aspect overrides and word-by-word captions).

**Recording**

- On macOS, starting a recording stops waiting after a short limit if the system video writer fails to start and gives a clear message with next steps instead of hanging.
- On macOS, Resume no longer sometimes stops with “The selected screen source could not restart”: Cut retries the still picture it takes on Resume within the same time limit, and uses the resumed stream's own frame when one has already arrived.
- On macOS, a recording whose saved part contains a frame the system marked as discarded now finishes and is saved, instead of ending with “The recording could not be completed”. Takes that already failed this way in earlier versions are not recovered yet.
- Finishing a recording closes the capture and sound devices right away before waiting for the timeline, so a slow timeline step no longer holds your microphone or capture device busy and the sound ends where the recording ends.
- A recording with a set length that finishes on its own (such as when started by an agent) now writes its pause-free microphone and system-sound files just like Stop does, and its sound file ends cleanly at the picture end (including on Linux).
- On the Record page, the Check recording state button stays visible while checking, and the readiness summary keeps the plain-recording hint visible while tucking terminal steps under Details.
- Recording auto-edit merges large click and cursor event tracks quickly instead of stalling on very long recordings, and sorts out-of-order cursor events cleanly.

**Export and media**

- If a project package export is cancelled or times out while waiting to read the project, it is no longer published after the wait finishes.
- Export receipts, bundle manifests, quality check records and older saved job records now use Cut's own plain sentences without raw FFmpeg or operating-system text or local file paths (raw hardware-encoder details stay in the local log). On Windows, a failure writing a live job record now distinguishes access denied from another program holding the file.

**Security**

- Job result warnings, quality check records, export receipts, bundle manifests and older saved job records no longer carry text from outside Cut or local file paths.
- On Windows, when a saved install folder belongs to another user account or cannot be read, the installer checks folder ownership before copying any files, falling back to your per-user folder during a silent install or refusing without changing anything.
- On Windows and Linux, setting up premium background removal installs the current `filelock` package (`4.3.3`) after PyTorch rather than keeping the older version with known lock-race advisories.

- Smaller fixes.

## 0.6.204 - 2026-12-06

**New**

- On Linux, Cut ships as an AppImage that updates itself. The top bar and About show “Update to vX”; Cut downloads the update, verifies it, installs it in place and restarts on the new version. Your projects and settings stay. The AppImage also starts on Fedora. If an update is stopped half way, the working copy stays.
- On Linux installs from a DEB or RPM package, Cut shows the same “vX is available” notice with a link. Your package manager does the update.
- Agents can connect to Cut installed as a Linux AppImage: start the AppImage file with the single argument `mcp`.
- Cut's FFmpeg and ffprobe downloads for Windows, Linux and Apple silicon are now version 9.1.
- Connected agents can change the preview and timeline view settings (timeline zoom, preview sound, guides, and pinning or collapsing the Tools rail) and dismiss a status note you have acknowledged. Full screen stays a control for people only.

**Easier**

- Refusals say what went wrong. Cut tells you the cause in plain words, with its next step when there is one, instead of a general failure. This includes a paused area preview, a storyboard that cannot run and Copy recording.
- A saved failed job of an unfamiliar kind shows the usual fallback notice, and your other notices still refresh.
- Agent controls and MCP results match what Cut advertises. Agent Chat lists the resources an agent can read and explains an action that is not available. Tools meant for internal recording steps say that they refuse direct calls. The Debug API no longer states outdated verb counts.
- The Manual, Start Here and the agent guides use plain words, a correct FFmpeg install example and the right release label. They explain when older recordings can become editable and how the bulk media relink receipt reads.
- Opening Cut again right after quitting it now always starts its engine. Before, on macOS and Windows, a quick reopen could show a window without its engine.
- On macOS, bold titles now apply the font's kerning, so the letters are spaced as the font intends. Cut uses new text shaping for titles.

**Recording**

- Recording colours stay correct from the screen to the saved file. Cut tags recordings as BT.709 and keeps that through every stage, so a recording looks the same in Cut, in other players and after export.
- On Windows, recordings made with some video encoders no longer come out with red and blue swapped.
- On Windows PCs that cannot encode HEVC, Cut records with H.264 instead.
- Stop answers right away, also while Resume is still writing slowly. A Resume that finishes late no longer adds anything to a recording that has already been stopped, and no picture of the new section is saved before the Resume is complete.
- When the log of a received or recovered recording is damaged or has been changed, Cut shows one clear notice and keeps only the parts that still match. Changes from the log stay inside that recording and never touch your other videos.
- The microphone file of a recording with a set length now ends with the take, instead of running longer than the picture (on Linux by several seconds).

**Export and media**

- Saving a project package no longer stops with a time-out while the copy is still making progress. A copy that stops making progress still ends with a clear reason and a Retry button.
- On macOS, FFmpeg work running in parallel, such as several exports, now finishes and cleans up normally.
- Semi-transparent overlays keep their colours with every FFmpeg version, including FFmpeg 6.1 from Linux distributions, where an overlay with reduced opacity could show shifted colours.
- A failed render, import or export job reports Cut's own plain sentence instead of text from FFmpeg or the system. Cut's own explanations, such as an empty export file, stay.
- Replies of the Generate and Motion commands to connected agents carry only Cut's own sentences and checked values. Text from the service that made the result stays out.

**Security**

- On Windows, Cut checks each entry of a permission list before it reads it, in local connection storage and when it prepares private output.

**Known limits**

- On Windows PCs without a graphics-card encoder, a grey patch on screen can differ slightly from the original: about 3 on the dE colour scale, which is a small difference that is hard to see.
- Older received recordings that have no colour tag and no recorded capture system keep the 0.6.203 colour reading.

- Smaller fixes.

## 0.6.203 - 2026-12-05

**New**

- Record part of a display. Choose an area, review the crop, and adjust it before you start recording.
- On Windows and macOS, use the keyboard to move or resize the selected area.
- On GNOME Wayland, share a display first, then choose the area in Cut.
- In Projects, save one package with the media your edit uses and open a received package as an editable project.
- A ripple edit leaves locked tracks in place and marks clips that fall out of sync.

**Easier**

- A file that changed on disk is marked Changed. Relink it or confirm that you want to use the new file.
- Slip, Slide and Roll move linked sound with the picture.
- The Razor tooltip shows the shortcuts from your current keymap.
- In Find, click a result under In timeline or press Enter to jump to it.
- The Tools rail shows whether it is pinned or floating over the editor.
- Export receipts show the destination and label the desktop button “Show in folder.”
- Cut refuses an edit when the open project differs from the one where it began.
- A still picture used as a replacement fills the clip’s full slot, including clips with a speed ramp.
- Source Monitor explains why an insert was refused and what to do next.
- Chat shows when an assistant needs sign-in and explains what to try when a request fails.
- The Manual keeps a menu you reopened and restores a drawer it temporarily replaced.
- The Manual covers Duplicate, screen recording permission, connected agent actions, and more Record and timeline controls. Its pictures and editing instructions match the current interface.

**Export and media**

- AV1 exports can use another installed video tool when your selection lacks AV1 support.
- If a still picture is too large to open, Cut asks for a smaller copy. Messages for damaged pictures in imports and Stock keep local file locations private.
- Exports with loudness normalization leave more room for peaks after encoding.
- Timeline XML exports remove invalid characters from clip and asset names so other editors can read them.
- On Windows, export-folder errors show familiar drive names. Older recording renders on network shares show paths relative to the project.

**Recording**

- On Windows and GNOME Wayland, change the window while paused and keep the recording in one video clip. On macOS, you can change the window while paused and finish the take after resuming.
- On Windows and GNOME Wayland, Resume starts with a new picture.
- On Windows and GNOME Wayland, a pause is a cut in the same take. While paused, Cut records nothing from the screen, the camera or typed keys. Sound from the pause is left out for sound devices that report capture times.
- If a Pause or Resume reply is lost, the Record page says Cut is checking the recording while it confirms the state.
- On GNOME Wayland, a long pause doesn’t fill the recording’s sound file with silence.
- On Linux, if a recording gets stuck finishing, Cut stops waiting and keeps the saved parts for recovery.
- On Windows and GNOME Wayland, Recover can add the saved picture and sound of a recording interrupted while paused.
- On Windows, Cut shows where to find retained camera footage after an older version recovered the screen and sound.
- On Windows, camera recordings keep the camera in step with the screen, also after Pause and Resume.
- On Windows, Cut warns when the camera stops working and keeps recording the screen and sound.
- On Windows, Recover and exports also work when Cut's data folder has Modify access.

**Downloads**

- Each release includes a signed checksum list, so you can verify Linux and other downloads (see Check a download in the README).

- Smaller fixes.

## 0.6.202 - 2026-12-01
**New**
- Generate (AI): click a take to use it for Insert or Replace.
- Inspector: Speed for audio clips and Volume for video clips with sound.
- Recipes: pick a clip from your timeline instead of typing its ID.
- Health and Recovery: all your status notes in one list.
- Settings → Captions: shows when your speech model is ready, and downloads only what is missing. Whisper works with automatic language.

**Easier**
- Chat and the other tool tabs are always visible on Full HD screens.
- Separately licensed tools with a built-in download install with one click; the licence is linked next to the button.
- Installs check free disk space before downloading.

**Recording**
- Windows: Recover can add the playable part of an interrupted recording's camera file.
- Where a recovery notice shows a kept file's location, you can select and copy the path.

- Smaller fixes.

## 0.6.201 - 2026-11-29
- When Cut chooses the FFmpeg build by itself and two builds are equally capable, it takes the first one it finds, and its download folder is checked before system PATH. When a working build in Cut's download folder reports the pinned version and a different working build is selected, Setup explains how to change the choice instead of offering Download again.
- After an interrupted recording, Add to timeline waits for preparation jobs Cut can identify before trying to add the recording. If Cut cannot finish the checks before adding it within two minutes, it says so and the button can be pressed again.
- Adding a recovered recording to the timeline is one Undo step.
- The preview's error message fits a narrow preview: a short sentence, with the details behind a button.
- More places show Cut's own refusal message, with its next step when there is one: trim, paste attributes, comments, Source Monitor overwrite, the sequence list, canceling a render, the voiceover microphone and the effect chain.
- Manual: Show in Cut places its label beside the control it points at, clear of the top bar and of an open menu, where there is room. When the Camera position control is hidden because Camera is off, the installed app points to the Camera switch and does not turn it on.
- Canceling Update video says that it was canceled and whether the earlier video stays.
- An Auto-fix that stops waiting for a long export says that the export may still be running.
- Windows: a .cmd or .bat wrapper chosen as the video tool is refused with a sentence that says to choose ffmpeg.exe itself.
- For agents: an Auto-fix that stops waiting for an export reports the outcome reason `wait_ended` and the error `job_wait_ended`; `edit.insert` refuses a source on an audio track when its stored probe says it has no sound; recipe help uses plain words.
- Smaller fixes.

## 0.6.200 - 2026-11-29
- One look for the whole app: buttons, lists, menus, tabs, dialogs, drawers and tooltips are the same on every page, in Dark and in Light. Drop-down lists are drawn by Cut, so they look and behave the same on Windows, macOS and Linux.
- A control that cannot work right now stays in its place, grayed, and says why in a short sentence.
- Duplicate a clip: in the clip menu or with Ctrl+D.
- A locked track is locked for everything: agents and the command palette can no longer change its clips, and a ripple that would move a locked track is refused with the reason.
- A recording with a camera is one Undo step.
- Restore this point is one step in the history: one Undo takes it back.
- Project size and insert results appear in notices above the status bar.
- The Projects list shows a project's current length and clip count.
- Render history and checks are there again after a project is closed and opened.
- Adding a second color layer keeps the first.
- Portable copy and copying a project asset into the Library check a media file outside the project folder against the record made when it was added. When they differ, the file is not copied and Cut asks to relink it or add it again. The threat model says what this check does not notice.
- Record page on a Mac: a button asks macOS for the screen recording permission.
- Record page on Linux with GNOME: a switch turns the global record key on and off.
- Windows: the update question's button reads "Install & restart"; uninstalling leaves no empty work folder.
- Text in the app uses American spelling.
- For agents: commands to read and set keyboard shortcuts and the theme, and to read whether an update is available; every refusal gives its cause and the next step; the reference describes commands and the schema gives their contract; the editing guides can be read through MCP.
- The preview shows a clip that has another shape than the project (a 4:3 or vertical clip in a wide project) at the size the export will have.
- Agent screenshots no longer use more and more memory on Windows and Linux.
- Relinking one missing media file no longer makes the others appear ready.
- Crossfade reopens on the style you last applied.
- More media and folder fields on Windows show ordinary paths.
- Find moment keeps your search and its results while the project stays open.
- Windows: when the installer refuses an install folder because another account owns it, it explains why and what to do.
- A preview image that fails to load is retried automatically.
- Many smaller fixes.

## 0.6.122 - 2026-11-24
- HDR videos can be exported as HDR: choose Keep HDR in the export options to get a 10-bit H.265 or AV1 file with the clip's own HDR type (HLG or PQ). The normal export is unchanged.
- Markers you flag while recording appear on the recording clip in Edit and move, trim and split with it. A short note confirms each marker while you record.
- Recordings made with 0.6.116 to 0.6.118 can be made editable: select the recording and choose Make editable.
- A conversation started by an agent appears in the Chat tab, marked "Started by an agent", and you can continue it. Conversations are saved in the project.
- Windows recordings: the camera recording is saved when you stop, short sounds such as clicks stay in sync with the picture, and a recording starts with movement instead of a frozen first picture.
- Playback keeps time on timelines with many short clips.
- Tracking and face blur on long clips export quickly.
- A rectangle camera overlay keeps the shape of its camera, and the export matches the preview.
- Before an export and on the finished file, every check is listed as passed, found something, not checked or could not run, with the reason.
- An empty timeline shows its hint in the middle of the panel.
- A take with a pause shows its length, and the length limit counts recorded time only.
- Error messages say what to do next.
- Many smaller fixes.

## 0.6.121 - 2026-11-24
- A picture in a project is no longer shown as offline, with editing blocked, when Cut could not check it at that moment; it is checked again.

## 0.6.120 - 2026-11-23
- Controls that do not apply are no longer shown. The timeline toolbar follows the selected clip: no Speed for captions; no Color, Transform, Remove background or GIF for sound. The source monitor shows only the targets a source has. Pause is shown only on macOS, where it exists.
- Dragging a clip from Assets onto the timeline overwrites at the drop position; hold Alt to insert it and push the rest to the right. A label shows which will happen.
- Record page: messages say in plain words what to do; a check that has not run says "Not checked"; markers and the timer follow the recorded time after a pause; a Start that is refused keeps you on the Record page and says why, and one refused by the checks leaves no empty project; the camera size slider is reachable in a small window.
- Export: the warning before an export says in plain words what was found or was not checked, and it also opens when the checks could not run. You always choose whether to export.
- A damaged picture file is refused when you add it instead of stalling the preview; in an existing project it shows as a file that cannot be read.
- Premium background removal uses updated tools and shows the real download size before the install. It needs a current NVIDIA driver, and cards of the 2017 Volta generation (Titan V, Quadro GV100) are no longer supported by it; existing installs keep working.
- In a wide window the preview stays visible beside Properties.
- Windows: saving the recent projects list, the Library and the search index no longer fails while another program reads the file.
- For agents: every refusal names the next step, including pause on Windows and Linux; the system report says what this system can do.
- Many smaller fixes.

## 0.6.119 - 2026-11-22
- Screen recordings: the zooms can be edited after recording. Select the recording in Edit and open Zoom in the Inspector: change a zoom's strength, target and timing, add or delete zooms, or redo the automatic ones, then press Update video.
- Screen recordings with a camera: the camera is on its own Camera track. Move it, resize it, change its shape, cut it or hide it for a stretch, or put it back as it was recorded. A switch on the Record page keeps the camera drawn into the video as before.
- Overlay clips can be a circle or a rounded square, with an optional ring.
- "Make a copy" of a project carries the original recordings, so their zooms stay editable in the copy.
- Record page: a paused recording says so in plain words and its timer stands still; the list of technical checks shows one check per line and closes when you click outside it.
- Rebuilding missing previews: one number says how many items need attention, and each skipped item says why.
- For agents: commands to list and edit a recording's zooms and to reset its camera.
- Many smaller fixes.

## 0.6.118 - 2026-11-21
- Clearer wording across the app and the manual, following the terms of the leading video editors.
- Light theme: every label is readable, and keyboard focus is visible.
- On Linux, recording says when no microphone is available before trying to use it.
- Reversing a video clip also reverses its linked sound.
- A 1080p recording at 60 fps is labelled High frame rate instead of 4K source.
- The setup status always shows the newest check and says when FFmpeg is older than the tested versions.
- Fixed: exports could lose a picture where clips that are not whole frames meet.
- Fixed: a new project lost the size you chose after a 4K import.
- Many smaller fixes.

## 0.6.117 - 2026-11-21
- Fixed: screen recordings on macOS and Windows keep moving as they are saved in parts.
- On Windows, Stop responds at once while the recording finishes saving in the background.
- The Record screen shows whether the current recording is paused.
- On Linux Wayland, screen recording no longer requires keyboard input access.
- On Windows and macOS, recording says when no microphone is available before trying to use it.
- On Windows, recording checks video support before starting and says why when a PC cannot record.
- Fixed: Add to timeline messages follow the right recording and project.
- Fixed: recordings already added to the timeline no longer keep offering recovery.
- Fixed: the chosen export folder is kept when updating from 0.6.115.

## 0.6.116 - 2026-11-21
- The preview shows the finished picture when you pause, with titles, effects and fades.
- Exports match the timeline exactly: picture and sound stay in sync on timelines with many cuts or mixed frame rates.
- Closing or quitting during a recording saves the recording first; during an export, ShellX Cut asks before stopping it.
- A recording or export cut short by a crash or power loss is reported at the next start; recordings come back with their sound and say how much was recovered.
- Stopping a screen recording is quicker, and a recording made while an export runs is kept.
- One export folder for all projects, remembered between sessions and shown in the status bar.
- FFmpeg can be downloaded from inside the app on Apple-silicon Macs too, and every download shows its publisher, version, size and licence first.
- When a feature needs a tool that is not installed, ShellX Cut says what is missing and offers the download in Settings, including Microsoft's Visual C++ runtime for captions on Windows.
- In the timeline, dragging a clip overwrites and Alt-dragging inserts, and the timeline names which one you are doing.
- An export that stops making progress ends with a clear message, and a render queue tells you when some of its exports failed.
- ShellX Cut opens in one window that fits your screen.
- Fixed: playback looping or jumping back to 00:00 when the middle part of a split clip is on a second video track (#2).
- Many smaller fixes.
