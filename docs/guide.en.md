# FlowMix — how to use it

Short answers to "how do I…". Inside the app, the same text opens with the **"?"** button in the top bar.

> Some features show only in the **Studio** view (the "Simple / Studio" switch above the channels): hotkeys, game rules, MIDI and the routing matrix. The Simple view keeps only Auto-Ducking and the EQ at the bottom.

## Getting started
<!-- help: id=start -->
- **App channels** — every program that plays sound gets its own fader.
- **MASTER** at the top — the overall Windows volume.
- **OUT** and **IN** — where sound goes and which microphone is the default.
- **Device buses** on the right — the volume of the headphones, speakers and mics themselves.
- **The bottom panel** — Auto-Ducking, hotkeys, game rules, EQ.

Closing the window does not quit FlowMix: it keeps running in the tray. Clicking the tray icon opens the quick mixer, double-clicking opens this window. **Ctrl+K** finds a command, app or device. To run the first-time setup again: **Settings → Setup Wizard**.

## Volume of each app
<!-- help: id=app-volume -->
1. Drag the app's fader or turn the mouse wheel over its channel.
2. Click the percentage to type an exact number. Double-click the fader to reset to 100%.
3. **M** mutes the app, **S** (solo) leaves only this app audible.
4. Made a mistake? **Ctrl+Z** undoes the last change.

Right-click a channel (in the Simple view, the ⋯ button) for its menu:
- pin the channel in every scene;
- lock its volume so nothing changes it;
- link it to group A or B, so the group's channels move together;
- turn on the peak limiter;
- hide the app from the mixer.

FlowMix percentages differ from the Windows mixer, and that is expected. FlowMix uses a perceptual scale like a mixing desk: 35% in FlowMix is 12 in Windows, and 50% is 25.

## Headphones, speakers and quick switching
<!-- help: id=devices open=dock:hotkeys -->
- The **OUT** list in the top bar picks where Windows plays sound. The tray menu has the same under "Output Device".
- The **A⇆B** button switches between two devices in one click, for example headphones and speakers. Set the pair on the **Global Hotkeys & OSD** tab ("Toggle Output Pair"); a hotkey for the switch can be set there too.
- The **device buses** on the right change the device's own volume. The **DEFAULT** tag marks the default device; click it on another bus to make that one the default.
- When a wireless headset disconnects and comes back, FlowMix switches sound back to it. Turn this off in **Settings**: "Auto-Restore Reconnected Output".

## Different apps on different devices
<!-- help: id=routing open=dock:matrix -->
For example, Discord in the headset and music on the speakers.
1. Click the device name under the app's name in its channel.
2. Pick where this app should play. "Reset to Windows Default" undoes it.

For many apps at once, the **Routing Matrix** tab (Studio view) is handier: rows are apps, columns are devices, and a click on a cell moves the sound.

To play sound in two places at once (headphones and speakers, a capture card), turn on **Settings → Dual-Output Bus Mirror**.

## Music gets quieter when someone talks
<!-- help: id=ducking open=dock:ducking -->
This is Auto-Ducking: while a voice is heard, the chosen apps fade down, then come back.
1. Open the **Auto-Ducking** tab and press **ACTIVE**.
2. In **Trigger Source**, pick whose voice to listen for: your microphone (when you talk) or Discord (when others talk).
3. In **Target Apps to Duck**, tick the music player and browser. Or pick **"All Except Whitelist"** to duck everything outside a whitelist.
4. The threshold is the dashed line on the graph: drag it, or press **"Calibrate 3s"** and talk. **Duck Level**, **Release Hold** and **Fade Speed** set how much and how fast.

Ready-made settings: the **Discord**, **Podcast** and **Stream** buttons. The first time ducking fires in a conversation, a short note at the bottom of the screen says what happened: "Spotify −24 dB: voice in Discord".

Windows can also turn sound down during calls on its own. Together with Auto-Ducking, sound is then ducked twice. If FlowMix warns about this, press **"Turn off in Windows"**.

## Profiles (scenes)
<!-- help: id=profiles open=share -->
A profile stores app volumes, the master volume, devices, Auto-Ducking and the EQ.
- **+ New Profile** — save the current sound as a new profile.
- **Save** — update the active profile with what is on screen now.
- Switch with the profile buttons at the top, from the tray menu, with a hotkey or through **Ctrl+K**.

To share a profile, use the share button to the right of the profiles. Copy the code (a `FMX1-…` line) or save a `.flowmix` file. Import on the same screen, on the "Import" tab, or by double-clicking a `.flowmix` file. Your devices and file paths are not included.

## A profile turns on when a game starts
<!-- help: id=auto-scenes open=dock:rules -->
1. Open the **Game Rules** tab (Studio view) and turn it on.
2. Press **"Pick running .exe..."** and find the game in the list, or type the file name, for example `cs2.exe`.
3. Choose a profile and press **"Bind App → Scene"**.

While the game runs, its profile is on. When the game closes, the previous profile comes back. Further down the same tab is a **schedule**: for example, a quiet night profile at 23:00.

## Hotkeys and on-screen hints
<!-- help: id=hotkeys open=dock:hotkeys -->
1. Open the **Global Hotkeys & OSD** tab (Studio view) and press **"Add Hotkey"**.
2. Click the shortcut field and press the keys you want.
3. Pick an action: mute or volume of the active window, mute a specific app, switch output A⇆B, mute the mic, change profile.

Hotkeys work in fullscreen games too, and the result shows briefly on screen (OSD). **CONFLICT** means another program already uses that shortcut: pick a different one.

**Ctrl + volume keys** (or the volume knob on a keyboard) change only the app in the active window, not the whole system. It is offered in the setup wizard.

## Ear protection
<!-- help: id=ear-guard open=settings -->
In **Settings**, turn on **"Protect my ears"**:
- new, unknown apps start no louder than 65%;
- sudden loud peaks in chats and browsers are tamed at once (the peak limiter). A short note on screen shows when it happened.

The limiter is turned on per channel with the shield icon or from the channel's right-click menu. Its threshold is in the **Peak Guard** section of Settings.

## Equalizer
<!-- help: id=eq open=dock:eq -->
The EQ works through the free **Equalizer APO**.
1. Open the **Parametric EQ** tab and press **"Install"**.
2. In the Equalizer APO installer, tick your headphones or speakers, then restart the PC.
3. Back in FlowMix, press **"Recheck"** and turn on the switch on the left.
4. Pick a ready-made curve (**FPS Footsteps**, **Warm Vocal**, **Music Clarity**, **Late Night**) or drag the points on the graph.

**Auto-Preamp** lowers the overall level a little so boosted frequencies do not distort. The curve is saved in the active profile, so games and music can each have their own.

If FlowMix says Equalizer APO is not attached to the current output, press **"Setup OUT"**, tick the device and restart the PC.

## Tray, Mini-HUD and sleep timer
<!-- help: id=quick -->
- **Tray icon**: a click opens the quick mixer; a right-click opens a menu with profiles, devices, Auto-Ducking and "Fix My Sound".
- **HUD** in the top bar is a small volume strip on top of games. In click-through mode, clicks pass through it into the game.
- **Sleep** fades the sound out after 15, 30 or 60 minutes, for example before sleep.

## Phone as a remote
<!-- help: id=remote open=settings -->
1. In **Settings**, find **FlowMix Remote** and turn it on.
2. Scan the QR code with the phone camera. The phone must be on the same Wi-Fi.
3. Enter the PIN shown in Settings.

Anyone on that network can open the remote page, so the PIN is required. Do not share it, and turn the remote off when you do not need it.

## Microphone
<!-- help: id=mic open=settings -->
- The **MIC** button in the top bar mutes and unmutes the default microphone. A hotkey ("Toggle Microphone Mute") is handier: you hear a short chime, and the tray icon shows when the mic is muted.
- **Sidetone** (Settings → Mic Sidetone & DSP Noise Gate) lets you hear your own voice in the headphones. Its noise gate removes fan and desk hum.

## MIDI controller
<!-- help: id=midi open=dock:midi -->
For real knobs and faders (Korg nanoKONTROL, Akai and similar).
1. Plug the controller in over USB and open the **MIDI Hardware** tab (Studio view).
2. Press **MIDI Learn** and turn the knob you want.
3. Choose what it controls: an app's volume, the active window, the master volume, a mute or a profile.

## No sound, or something is off
<!-- help: id=doctor open=doctor -->
Press **"Fix My Sound"** at the top: Audio Doctor checks common Windows problems and shows each one with a "Fix" button. Nothing changes until you press a button yourself.

What it finds:
- the master volume is off;
- an app was accidentally left silent;
- a Bluetooth headset switched to call mode and sounds muffled;
- Windows itself turns sound down during calls;
- the EQ is not attached to the device.

The red number on the button counts the problems found. Cards marked "May be on purpose" are not counted.

## Updating FlowMix
<!-- help: id=updates open=settings -->
When a new version is out, a "FlowMix … is out" strip appears at the top of the window.
1. Press **"What's new"** to read the changes on GitHub.
2. Press **"Update"**. FlowMix downloads the installer, checks its signature, closes and starts again as the new version a few seconds later. Settings and profiles are kept.

To check by hand: **Settings → Updates → "Check now"**. You can also turn off the automatic check there; then FlowMix never contacts GitHub on its own.

## Report a bug
<!-- help: id=bugs open=settings -->
1. In **Settings**, press **"Copy Diagnostics"**: a description of your system goes to the clipboard.
2. **"Open Logs Folder"** in the same place opens the log files (`%APPDATA%\com.flowmix.desktop\logs`).
3. Describe what you did and what went wrong, and attach the diagnostics and logs: in the Telegram channel [@FlowM1x](https://t.me/FlowM1x) or in [GitHub Issues](https://github.com/rextan181-prog/FlowMix/issues).
