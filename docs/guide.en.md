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

## Appearance
<!-- help: id=appearance open=settings -->
On a fresh installation the existing sound/language setup is followed by **Make FlowMix yours**. Choose **Simple** (compact volume rows) or **Studio** (channel faders and advanced controls), then select Midnight Violet, Graphite, Daylight or Amber. The little mixers show illustrative controls only, not current audio or device data. Continue through the audio setup and press **Start** to apply the choice. Skipping keeps previously saved preferences; a fresh installation defaults to Simple and Midnight Violet. Existing users keep their chosen view and do not have to repeat onboarding.

You can change the appearance whenever you like in **Settings → Appearance**. Preview both layouts and the four themes; **Save appearance** applies the selection, while **Cancel draft** or closing Settings discards unsaved previews. The Simple / Studio switch above the channels still works. Appearance is a local interface preference, separate from audio profiles and shared scenes.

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

For many apps at once, the **Routing Matrix** tab (Studio view) is handier: rows are apps, columns are devices, and a click on a cell requests live routing. A lit cell is an observed audio output, not proof that Windows has saved a route. The reset button requests the system default.

**Remember routes in a profile** is separate from the live matrix. Choose the profile, application (you can enter an .exe that is not running), and an explicit device or **System default**, then press **Remember**. **Forget saved route** removes the explicit preference; it is not the same as remembering system default. Merely seeing an app on an output or clicking the live matrix never creates a remembered route.

A selected profile's plan can apply a remembered route when that app has an audio session, including an application started later. If an assigned device is unavailable, the plan can fall back to system default. Manual routing may suppress the automation for the current profile selection. A saved preference is not a claim that audio moved: **Current route policy status** shows requested/effective and verified policy (or waiting, suppression, failure, or unknown). Policy readback is not proof of audible output.

For a profile with an explicit saved primary output, choose a different **Fallback output (saved)**. When the primary is unavailable as the profile is applied, the fallback may be selected; if neither is available, FlowMix does not invent an output. Choosing a saved fallback does not immediately switch Windows.

To play sound in two places at once (headphones and speakers, a capture card), turn on **Settings → Dual-Output Bus Mirror**.

## Music gets quieter when someone talks
<!-- help: id=ducking open=dock:ducking -->
This is Auto-Ducking: while a voice is heard, the chosen apps fade down, then come back.
1. Open the **Auto-Ducking** tab and press **ACTIVE**.
2. In **Trigger Source**, pick a microphone or device, or select an app such as Discord. For an app source, explicitly enable **Isolated app measurement**. This measures only local peaks of the selected app's rendered audio in memory, never records, saves or transmits audio. Existing app-trigger settings require this new permission; changing the selected source resets it. Until a matching isolated meter is ready, automatic app-trigger detection and its verified group peak are paused. An unverified reading is not silence.
3. In **Target Apps to Duck**, tick the music player and browser. Or pick **"All Except Whitelist"** to duck everything outside a whitelist.
4. The threshold is the dashed line on the graph: drag it, or press **"Calibrate 3s"** and talk. For app sources, calibration is available only while the matching isolated meter is verified and cancels without changing the threshold if verification is lost. **Duck Level**, **Release Hold** and **Fade Speed** set how much and how fast.

If an app's rendering process cannot be safely isolated or the Windows version does not support isolated measurement, choose a microphone or device source, or use manual Hold-to-Duck. Turning Auto-Ducking off or selecting a non-app source stops isolated measurement. Raw per-session Windows meters remain available but are not verified independent app peaks. Permission is local, not included in portable scene codes.

Ready-made settings: the **Discord**, **Podcast** and **Stream** buttons. The first time ducking fires in a conversation, a short note at the bottom of the screen says what happened: "Spotify −24 dB: voice in Discord".

Windows can also turn sound down during calls on its own. Together with Auto-Ducking, sound is then ducked twice. If FlowMix warns about this, press **"Turn off in Windows"**.

## Profiles (scenes)
<!-- help: id=profiles open=share -->
A profile stores app volumes, the master volume, devices, Auto-Ducking and the EQ.
- **+ New Profile** — save the current sound as a new profile.
- **Save** — update the active profile with what is on screen now.
- Switch with the profile buttons at the top, from the tray menu, with a hotkey or through **Ctrl+K**.

To share a profile, use the share button to the right of the profiles. Copy the code (a `FMX1-…` line) or save a `.flowmix` file. Import on the same screen, on the "Import" tab, or by double-clicking a `.flowmix` file. Your local devices, fallback output, remembered per-app routes, APO preset paths and executable paths are not included. A ducking trigger tied to a named Windows input/output is disabled and reset to the default microphone in a shared scene; configure it again on the receiving PC.

## A profile turns on when a game starts
<!-- help: id=auto-scenes open=dock:rules -->
1. Open the **Game Rules** tab (Studio view) and turn it on.
2. Press **"Pick running .exe..."** and find the game in the list, or type the file name, for example `cs2.exe`.
3. Choose a profile and press **"Bind App → Scene"**.

While a matching explicit rule runs, it can select its profile. On exit, FlowMix restores the previous profile if it still owns the change. Further down the same tab is a **schedule**: for example, a quiet night profile at 23:00.

**Game mode** works without manually binding an exe. It is off by default, including after an update.
1. Keep Auto-scenes enabled, choose the desired existing profile in Game mode and explicitly enable the mode. It will look for fullscreen games and suitable borderless game windows with an audio session; a candidate must be observed steadily for at least 3 seconds. A pending candidate has not yet changed the profile.
2. Discord, Telegram, OBS, browsers, players, video editors and Wallpaper Engine are ignored automatically. If a candidate is wrong, press **Not a game**; the exact exe is added to your local exclusions. You can add or remove your own exclusions.
3. Explicit rules and scheduled/manual decisions take priority. Alt+Tab does not end an acquired game session; closing the process normally restores the previous profile only if automatic mode still owns it. If you choose a different profile manually, FlowMix respects that choice and does not silently return to the game profile.
4. Saved routes and fallback outputs can be configured independently in the routing matrix / game card. Watch the actual game status and policy readback; a pending or failed state is not a confirmed profile application or restore.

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

If FlowMix says Equalizer APO is not attached to the current output, press **"Setup OUT"**, tick the device and restart the PC. The **Recheck** button reads and synchronizes the current settings; it does not change Windows settings.

### Headphone correction
- In **Headphone correction**, verify the current Windows output, then search for the exact headphone model. The search is always visible, including with Realtek or USB audio interfaces. A suggested model is only a suggestion; it never changes the sound.
- Choose a built-in preset with the correct author and target. For a catalog model without one, press **Install file** to look up its exact name in the official AutoEq results; a unique exact source is downloaded and validated for preview, while multiple variants require your choice. If the model is missing from the offline catalog, use **Search online** and choose the exact model and measurement source (fuzzy matches are never automatically selected). Downloads run only on request; verify applicable third-party data rights for personal use. **Import .txt** from a personal [AutoEq file](https://autoeq.app/) remains available offline or if no matching official file is found. Both paths accept UTF-8 text up to 64 KiB containing static PK, LSC or HSC filters and optional Preamp, not arbitrary Equalizer APO commands or Include files.
- Preview the correction and combined response, then explicitly press **Apply**. Overall EQ must be on, Equalizer APO installed, writable and verified on this output. The dashed curve shows correction; the solid curve shows the sum with the six independent manual bands. These charts estimate filter response, not measured output audio.
- **Before / After** compares manual EQ alone with manual EQ plus headphone correction. It does not alter your six bands or persist the temporary Before mode. **Disable** keeps the saved correction, **Forget** removes it from this Windows output. A correction's preamp remains in effect even if manual Auto-Preamp is off.
- Correction is targeted to the selected Windows endpoint; manual EQ still applies to all APO outputs. If the device changes, recheck the selected output and status before applying again. If a write/connection cannot be verified, the previous sound may still be active: do not treat a saved setting as applied.

Built-in correction data adapted from [OPRA by Roon](https://github.com/opra-project/OPRA), distributed under [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/). Each included preset shows the author and details (oratory1990 or Rtings/AutoEQ); personal imports and on-demand official AutoEq files are separate and do not inherit the OPRA license. See docs/autoeq-sources.md for the pinned data version, selection criteria and adaptation details.

## Tray, Mini-HUD and sleep timer
<!-- help: id=quick -->
- **Tray icon**: a click opens the quick mixer; a right-click opens a menu with profiles, devices, Auto-Ducking and "Fix My Sound".
- **HUD** in the top bar is a small volume strip on top of games. In click-through mode, clicks pass through it into the game. To click the HUD itself (say, to turn click-through off), hold **Ctrl** and point at it. The tray menu can turn it off too.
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
