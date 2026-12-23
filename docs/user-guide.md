# Foxglove user guide

Foxglove is the software for an Eyelash Corne split keyboard with two small nice!view screens.
It has two parts:

- **The firmware**, which runs on the keyboard itself. It types, holds the layers, and draws both
  screens. All of that works without a PC app.
- **The Foxglove app**, a Windows tray app. It shows which layer you're on, draws a clock and
  media panel on the left screen, picks the art on the right screen, sets the lights, and
  runs plugins.

You can quit the app at any time and the keyboard keeps typing.

## 1. Install the app

1. Download the Foxglove `.msi` from the
   [Releases page](https://github.com/BanditF/foxglove/releases) (the newest release).
2. Run it. **Windows SmartScreen will warn you**: "Windows protected your PC". The installer
   isn't code-signed yet, so Windows doesn't know it. Click **More info**, then **Run anyway**.
3. Foxglove installs for you alone, into `%LOCALAPPDATA%\Programs\Foxglove`, without an
   administrator prompt. (Foxglove 0.1 installed for everyone; uninstall it first, the installer
   tells you if it finds it. Your settings stay.)
4. **Start with Windows** is on from the first start. Turn it off under **App → Startup and
   updates**.

**Hideout (planned, not available yet).** Hideout is a separate app that will run Foxglove and
other apps. It will install on its own, into `%LOCALAPPDATA%\Programs\Hideout`, next to
Foxglove and in either order. Foxglove is not renamed and nothing of yours is moved: its folder,
settings and Start with Windows shortcut stay as they are, and removing Hideout leaves Foxglove
working. Until Hideout ships, this section is all you need. Details:
[packaging.md](packaging.md#two-products-hideout-and-foxglove-planned-not-yet-shipped).

Foxglove then appears in the system tray (the fox icon near the clock; it may be hidden under
the **^** arrow). Right-click it for the menu:

| tray item | what it does |
|---|---|
| status line | which keyboard is connected, if any |
| **Open Foxglove** | opens the Foxglove window |
| **Pause Foxglove** | leaves the keyboard alone until you resume |
| **Profile** | switches between your saved setups (see [Profiles](#profiles)) |
| **Open log folder** | the logs, for a bug report |
| **Quit** | closes Foxglove; the keyboard keeps working |

Updates: Foxglove checks for a new version shortly after it starts, and offers to install it.
**App → Startup and updates** has **Check now** and the option to stop checking.

To uninstall, use **Windows Settings → Apps**. Your settings stay in
`%APPDATA%\Foxglove\config` in case you reinstall; delete that folder to remove them too.

## 2. First connection

The **left half** is the one that talks to the PC. The right half talks only to the left.

1. **Plug the left half in with a USB cable** for the first connection. Foxglove reads the
   keymap over USB once and remembers it.
2. Click **Open Foxglove** in the tray. On the **Keyboard** page, in the **Layer overlay** card
   under **Keymap source**, pick the keyboard in **Device** and click **Connect**. (Keymap source
   hides once the only keyboard found is connected.)
3. To use Bluetooth too, pair it like any Bluetooth keyboard: **Windows Settings → Bluetooth
   & devices → Add device → Bluetooth → Eyelash Corne**. After that, Foxglove works over USB or
   Bluetooth, and reconnects by itself.

On the **Keyboard** page, the **Connection** card says whether you're on USB or Bluetooth, which
Bluetooth slot is active, and which slot belongs to this PC. If unplugging the cable would leave
the keyboard unable to type (it isn't on this PC's Bluetooth slot), it shows a warning. Switch
slot first ([section 6](#6-it-types-on-the-cable-but-not-on-bluetooth)).

## 3. The layers

The keyboard has seven layers. You reach most of them by holding a thumb key.

| layer | how to get there | what's on it |
|---|---|---|
| **QWERTY** | the base layer | letters |
| **NUMBER** | hold the middle left thumb | numbers |
| **SYMBOL** | hold the middle right thumb | symbols |
| **GAME** | tap Backspace + Esc together (again to leave) | a gaming layout |
| **GAME+** | hold the middle left thumb while in GAME | extra gaming keys |
| **FUNCTION** | hold **both** middle thumbs | F1-F12, mouse, media, Print Screen, Caps Lock (A), Insert (Z) |
| **SYSTEM** | hold both middle thumbs, then also hold **Tab** | Bluetooth, USB/Bluetooth output, reset and bootloader keys |

**SYSTEM** keys (keep both thumbs and Tab held while you tap):

| key | does |
|---|---|
| Q W E R T | Bluetooth slot 1-5 (Q is the first) |
| Y / U | send typing over USB / over Bluetooth |
| A | back to QWERTY, and clears any locked layers |
| N S G F | lock NUMBER / SYMBOL / GAME / FUNCTION on or off |
| Left Ctrl | forget the current Bluetooth slot's pairing |
| Esc | **forget all Bluetooth pairings: avoid this one** |
| M (hold 2 s) | turn both halves off; press their reset buttons to wake them |

The full map, including the reset and bootloader keys, is in [layers.md](layers.md).

### Changing a key

Click a key on the layer overlay to open **Edit key**. It is a window of its own, like any other:
it opens beside the layer overlay (or where you left it), stays in front of Settings, and nothing
on the screen is dimmed. Click another key on the layer overlay to edit that one instead; **Esc**
or the close button closes it and takes you back to Settings. On a ZMK keyboard each change is on
the keyboard at once, but only until it restarts:
- **Save** (Ctrl+S) keeps your changes; **Discard** goes back to what you last saved. While
  something isn't saved, the window says **Unsaved changes**.
- **Undo** and **Redo** (Ctrl+Z, Ctrl+Y) step through this session's changes.
- Closing the window with unsaved changes asks: **Save**, **Discard** or **Keep editing**.
- **⋯ → Restore stock keymap…** puts back the keymap the firmware was built with, after asking.
- A keyboard built with Studio locking asks you to press its unlock key first (the key your
  keymap gives to `&studio_unlock`). The Corne's firmware has locking off.

## 4. The screens

### Left screen

![The left screen on the base layer](images/left-screen.png) ![The left screen with SYSTEM held](images/left-screen-system.png)

From top to bottom:
- **Battery and connection.** The battery level (with a bolt while charging), and **USB** or
  **BT1-BT5**. A line through the BT number means that slot isn't connected.
- **The layer name**, in the tab.
- **Modifiers.** CTL, SFT, ALT, WIN and CAPS light up while they're held or on.
- **Bluetooth slot boxes, 1-5.** The filled box is the active slot, and an outlined box
  is connected. The word below says what the active one is doing:
  - **USB**: typing goes over the cable.
  - **LINKED**: connected over Bluetooth.
  - **SEARCH**: paired, but the PC isn't in range or is off.
  - **PAIR**: nothing is paired on this slot yet.

  The whole block turns inverted (white) while SYSTEM is held, and for 3 seconds after a
  slot change, so you can see which slot you just picked. This is the quickest way to catch a
  wrong-slot mix-up.
- **The PC panel** at the bottom: the clock, what's playing and the volume. Foxglove draws it.
  If the app closes, the last picture stays. The clock and date follow Windows' region settings
  (Settings › Time & language › Language & region): 12- or 24-hour, the date order and the
  language of day and month names. A change there shows on the panel right away.

### Right screen

![The Bandit emblem, the animation built into the firmware](images/right-screen-bandit-emblem.gif)

The right screen plays an animation. One is built into the firmware, the Bandit emblem ("STEEL
FOR GOOD"), so the screen is never blank before Foxglove sends art; the rest comes from Foxglove
(see **Screens** below), and pieces you keep on the keyboard play without the PC. The strip above
it uses the same icons as the left: the battery (with a bolt while charging), then the link to the
left half: two boxes joined by a bar while the halves are linked, two empty boxes with the bar
broken while they aren't.

Both screens show light ink on a dark field, or dark ink on a light one: **Screens: Dark /
Light** on the Screens page (Showing now) sets both halves, every widget and every piece of art,
and the keyboard keeps the choice. Each picture is turned the right way round when it is made or
sent, so its drawing is the ink; a piece's right-click menu has **Ink: Auto / As is / Invert**
for one Foxglove guessed wrong.

## 5. A tour of the window

Open it from the tray: **Open Foxglove**. The window is called **Foxglove**. At its top right,
on every page, are the **Profile** picker (the profile you're using) and **Copy diagnostics**.
The sidebar has six pages, top to bottom:

- **Keyboard.** The board picture, then:
  - **Firmware:** both halves' versions (a warning appears if they differ), **Refresh** and
    **Update firmware…**.
  - **Key actions:** things the keyboard's own keys can do, as buttons. Risky ones (resets,
    bootloader) need a second click.
  - **Connection:** whether the left half is on USB or Bluetooth, the active Bluetooth slot,
    and this PC's slot.
  - **Batteries:** the batteries of the Bluetooth devices and game controllers connected to this
    PC (a mouse, headphones, a wireless controller), with **Tell me when a device's battery runs
    low** (on by default; one notification below 15% and one below 5%). Devices that don't
    report a battery aren't listed, and the keyboard has its own lines. The tray panel shows the
    same list under **Batteries** when one reports.
  - **Layer overlay:** everything about the picture of the keymap that pops up on screen when
    you change layer, in one card. **Show layer overlay** at the top turns it on or off (on by
    default); off hides it at once and keeps the rest of the card's settings, shown greyed until
    you turn it back on. Then **When it shows** (how long it stays, the delay before it
    appears), **Appearance** (display, alignment, size, opacity, labels), **Layer colours** (the
    text colour, and per layer its colour and whether it shows), and **Keymap source**, the
    keyboard the overlay reads (**Device**, **Layout**, **Connect**). Keymap source shows only
    when there's a choice: two or more keyboards found, none connected, or more than one layout.
    The overlay is a small window of its own that appears for a moment and never takes focus; it
    takes a click only while you edit a key or Settings has the focus. It is not shown over an
    exclusive full-screen game.
  - **Other keyboards:** read-only support for VIA/QMK keyboards: see
    [Other keyboards](#10-other-keyboards-via).
- **Lights.** **Keyboard** sets the colour, effect, brightness and speed of the keyboard's
  lights. **Follow the Windows accent colour** makes them take Windows' accent colour whenever
  you change it, keeping your brightness. **Lights follow the wallpaper** (off by default) makes
  them take the accent of the wallpaper on screen whenever it changes: a wallpaper that comes
  with a `foxglove.json` palette gives its own accent, any other the Windows accent colour. The
  lights set to **Match keyboard** follow along, and a running scene keeps the lights until it
  ends. **Palette** (beside Off / On) picks a colour set: Bandit, the default, changes nothing;
  the others add their accents to the swatches and their effects after the keyboard's own
  (**Two-tone**, **Slow sweep**, and the **Tide effect** for the bold palettes). The **Tide
  palette**, **Nightshade palette** and **Frost palette** share their names with Bandit
  wallpapers, but they are colours only: picking one never changes the wallpaper. These
  controls need an RGB key in the keymap. The
  same card shows what both halves report now (**Refresh** asks them again) and
  **Calibrate…** for the keyboard. **Other devices** lists the rest of the PC's lights
  ([below](#the-pcs-case-lights-hp-omen-45l)); the keyboard is only in its own card.
- **Scenes.** One effect across every light at once ([below](#scenes-light-that-travels-through-the-room)).
- **Screens.** Both screens and all the right screen's art, from the top:
  - **Showing now:** the left screen and the right screen side by side, each with its name and
    what happens after the keyboard restarts, **‹ Previous** / **Next ›**, and **Rotation**.
    **Change…** under the left screen picks what it shows, with a preview of each: **Clock and
    status** (the keyboard's own), **Clock, media and hints**, **Wallpaper animation**, or **PC load**: CPU, graphics and
    memory use as bars, read from Windows once a second only while it shows, and not while the PC
    is locked or the screen is off. No temperatures: those need a driver.
  - **On the keyboard:** "Kept: 5 of 8 places" and the pieces kept there (they play without
    this PC), then the pieces that **come with the keyboard**. Click one to show it.
  - **On this PC:** every piece on this PC once, with one badge: **ON KEYBOARD**, **THIS PC**,
    **SENDING n%** or **TOO BIG**. Click one to show it until the keyboard restarts;
    **Keep on keyboard** keeps it. **Add art…** adds a file (or a folder of frames).
  - **Left screen:** **On**, **Pause**, what it shows (the clock, media and hints, or the
    wallpaper's animation), how often it redraws, and **App hints**.
  See [Lights and art that go together](#8-lights-and-art-that-go-together).
- **Plugins.** Optional add-ons (Pomodoro, Mic mute, Broadcast Status, OpenRGB): see
  [Plugins](#9-plugins).
- **App.** Foxglove's own preferences:
  - **Profiles:** the setup you're editing (see [Profiles](#profiles) below).
  - **Appearance:** Dark, Light or System.
  - **Startup and updates:** **Start with Windows** and version checks.
  - **Troubleshooting:** **Copy diagnostics**, **Open log folder**, and the connection details
    (what the keyboard said when it connected: host link version, board type, the right half's
    link and battery, the relay and the screens).

### Profiles

A profile is a saved variation of your settings, for example "Game" with a different screen
rate, lights and art. Changes to screens, lights and art go into the profile you're editing.
Anything a profile doesn't change comes from **Default**.

- Switch from the tray (**Profile**), the tray panel, or the **Profile** picker at the window's
  top right. All three show the same profile. An imported profile called "Default" comes in as
  **Default (imported)**, so it can't be mistaken for the built-in Default.
- **Switch profile by program** picks a profile automatically when a given program comes to
  the front.
- **Share profiles** saves them to a file, or loads them from one. The files never include this
  PC's keyboard connection.

Don't confuse these with the keyboard's Bluetooth slots (the 1-5 boxes; ZMK calls them profiles), which are about
which device the keyboard types to.

## 6. It types on the cable but not on Bluetooth

The keyboard is almost always on the wrong Bluetooth slot, the one paired with another device.
Nothing is broken.

1. Look at the slot boxes on the left screen: the filled box is the active slot.
2. Hold both middle thumbs, then hold **Tab** (SYSTEM). Tap the key for this PC's slot:
   **Q** for slot 1, **W** for 2, **E** for 3, **R** for 4, **T** for 5. The block flashes
   inverted to confirm.
3. If you're not sure which slot is this PC's, plug the cable in. **Keyboard → Connection**
   shows "This PC's slot", numbered like the boxes.
4. Typing over the cable but want Bluetooth? SYSTEM + **U**. Back to the cable: SYSTEM + **Y**.

If the PC is missing from every slot, pick an empty one (its word says **PAIR**) and pair
again from Windows' Bluetooth settings. **SYSTEM + Left Ctrl** clears just the current slot
so it can pair fresh. Avoid **SYSTEM + Esc**, which clears every pairing.

If the halves stop talking to each other (the right screen freezes, right-hand keys do
nothing), switch both halves off and on again. If that doesn't help, flash both with the same
firmware ([section 7](#7-updating-the-keyboards-firmware)).

## 7. Updating the keyboard's firmware

Firmware updates come as two files, one per half: in a release, `foxglove-<version>-left.uf2`
and `foxglove-<version>-right.uf2`; in a CI build, `eyelash_corne_studio_left.uf2` and
`nice_view_custom-eyelash_corne_right-zmk.uf2`. Putting the right half's file on the left half
(or the other way round) stops that half working until it's flashed again, so let Foxglove or
the flasher do it: both check this for you.

**From Foxglove:** **Keyboard → Firmware → Update firmware…**, then pick the folder with the
files. It updates both halves, left first, and says what it will do before it starts.

**From the command line** (a CI build's folder; for a release's files, pass them with
`--left` and `--right`):

```powershell
python scripts/flash/foxglove_flash.py --firmware C:\path\to\firmware --half both
```

It:
- checks both files before writing anything (the right half, the right size);
- puts each half into its bootloader over the cable, so no button presses are needed with
  recent firmware;
- does the left half first and checks that it types, then does the right;
- reads back the version each half is running.

Every write is logged in `%LOCALAPPDATA%\Foxglove\flash-history.log`. `--dry-run` checks the
files without touching the keyboard. Details and options are in
[scripts/flash/README.md](../scripts/flash/README.md). In this project's agent setup, the
**On-call** session runs the flasher for you once you say go.

By hand, the old way: double-tap a half's reset button and a USB drive appears. Copy that
half's `.uf2` onto it, left half first. The bootloader checks nothing, so be sure which half
you're holding.

## 8. Lights and art that go together

Two labels in this section:
- **after 0.1** means the keyboard needs firmware newer than 0.1;
- **next app update** means the feature is finished but not in the app on `main` yet.

### Lighting presets *(next app update)*

**Lights → Presets** offers seven ready-made lighting presets, each matched to a
Bandit wallpaper family:

| preset | lights | right screen |
|---|---|---|
| Bandit | orange, steady | the Bandit emblem (built in) |
| Fury | red, slow breathe | FURY Print |
| Constellations | night-sky indigo, breathe | FURY Constellations |
| Hearth | candle amber, breathe | Cauldron Corner |
| Moon Garden | violet, steady | Moon Garden |
| Courier | quiet warm white | the Bandit emblem (built in) |
| Signal | rainbow swirl | the Bandit emblem (built in) |

- **Change the right screen with the preset** (on by default) shows the preset's art too. Pick
  "none" and your own art comes back.
- **Accent colour:** picking a preset turns off **Follow the Windows accent colour**, since the
  two would fight over the colour.
- **Profiles:** each profile can have its own preset, and switching profile switches the preset.

### The PC's case lights (HP OMEN 45L)

**Lights → Other devices** lists the lighting devices on this PC and how
Foxglove controls them:
- **Built-in support:** the OMEN 45L case. Pick a colour per zone (diamond display, interior
  light, the three front fans) or one of the swatches for all zones, then **Apply colours**.
  **Identify** blinks the case for a moment; **Off** turns it dark. **Match keyboard** makes
  the case follow the keyboard's light colour you set in Foxglove, or the Windows accent colour when
  the keyboard follows that. Foxglove puts your colours back when the PC starts.
  **Own effect** picks an effect the case plays by itself, also while Foxglove is closed:
  **Breathing** in your zone colours, or **Colour cycle**, **Wave** or **Radial** in their own
  colours. A scene draws over it while it runs. **Off** goes back to **Steady colours**.
  **Colour cycle**, **Wave** and **Radial** can't show your colours: picking one turns
  **Match keyboard** off, and **Apply colours** or turning **Match keyboard** on goes back to
  **Steady colours**.
- **Windows lighting**: any device Windows lists under Dynamic Lighting, such as a Logitech
  G502, a light strip or a headset. Its lamps are listed by what they are for ("Lamp 1 · Logo").
  You get a picker per lamp (up to 12 lamps; more lamps get one **All lamps** row), plus
  **Apply colours**, **Identify**, **Off** and **Match keyboard**, as for the case. Windows
  decides who drives these lights. It shows Foxglove's colours while Foxglove's window is in
  front, and in the background its own Dynamic Lighting takes over. The line under the device
  says which. Foxglove keeps your colours and puts them back when Windows hands the device
  back. A device you turned off in Settings > Personalization > Dynamic Lighting stays off.
- **Not controllable yet**, such as the OMEN liquid cooler or a wireless mouse Foxglove
  recognises: listed so you know it was seen. Hover or Tab to the ⓘ after **Not controllable
  yet** to read what its lights do instead and where to change that, on the device or in an
  app, with the effect or the app named when Foxglove knows them.

Lights Foxglove sets turn off when the display turns off or the PC sleeps. They come back once
the PC is awake and the display is on again. If the PC sleeps before Foxglove reaches a light,
that light keeps what it was showing.
Lights you haven't set in Foxglove keep their own look, even while a scene or a preview colours
them. A light on **Match keyboard** turns off too, and shows the keyboard's colour again
afterwards. So does a light an app is using: afterwards it shows the app's colours, or, if the app
has stopped, the colour it had before (white if Foxglove knew none). The case's diamond display
turns white instead of off, if Foxglove sets it.
Locking the PC alone changes nothing. Foxglove also leaves a light alone while it is paused, while
an app that fights over the device runs, or while Windows doesn't let Foxglove drive it.

Each device shows what it can do as small chips, such as **Per-zone RGB · 5 zones**,
**Per-LED RGB · 2 lamps**, or **Screen 160×68 · 1-bit · images & animations**. The controls
follow them: a device with one colour has no zone pickers, and one without lights has none.

**Gear Foxglove doesn't know.** **Add a device…** lists the devices it doesn't recognise. Pick
yours, give it a name, and pick the protocol it speaks if it's one Foxglove knows (or
**Unknown**, which only lists it). Then for each zone, click **Light zone N**, look at the
device, and type what lit up (leave it empty if nothing did). Each zone blinks for a moment
and goes back to how it was (dark if Foxglove never set it). Nothing is sent to the device
until you click. **Save** keeps the entry in `lighting-catalog.local.toml` next to your
settings; **More ▸ → Copy entry** on the device copies it to share, or to send to Foxglove so
everyone gets it, and **More ▸ → Remove…** forgets it (it asks again first).

**Calibrate…** on a device opens the colour calibrator as a dialog over the page. **Save**
keeps your matches; **Cancel**, Escape, leaving the page or closing the window puts the
previous calibration and colours back.

**Retiring OMEN Light Studio.** While Light Studio runs, the page says so: it may put its own
colours back over Foxglove's. Once the case looks right from Foxglove, remove it in
**Settings → Apps → Installed apps → OMEN Light Studio → Uninstall** (or set its
**Background app permissions** to **Never**). Keep **OMEN Command Center**: it runs the fans and
performance modes, not the case lights. The pump's LCD screen is separate and keeps working.

### Scenes: light that travels through the room

**Scenes** (in the sidebar, after Lights) runs one effect across every light at once, so a
scanline can run down the monitors, through the case's fans and on into the keys.
- **Room** shows your monitors, the case, the keyboard and the mouse where Foxglove placed them
  from Windows' display layout, with the scene playing over them. If a device stands somewhere
  else, drag it there; **Reset positions** puts everything back. The line under the map says
  which devices the scene lights: today the case (a colour per zone) and the keyboard (a colour
  per half on firmware with per-LED frames, otherwise one colour for both halves). Others, such
  as a Logitech mouse, are shown only.
- **Check LED map…** (Lights page, Keyboard card; the Scenes page shows it until the map is
  checked): a white dot runs along the keyboard's LEDs on both halves, and the drawing
  shows where Foxglove thinks it is, moving when the keyboard lights each LED (about 0.7 s an
  LED; **Dot speed** makes it slower or faster). Answer **Yes, it matches**, or under
  **Doesn't match?** say how it differs: **Runs backwards**, **Mirrored** (it starts on the
  other side of the half) or **Rows flipped** (it goes up where the drawing goes down); the dot
  runs again on the corrected map, so one to three answers settle it. When the two halves'
  dots run differently, pick **Left half** or **Right half** first and answer for that half
  alone. **None of these…** goes straight to clicking each LED. **Undo** takes an answer back,
  **Run again** restarts the dot; after about a minute the dot stops and the keyboard's own
  lights come back until you run it again. The Eyelash Corne comes with a map (shipped, not
  yet checked on a real one), so scenes use it from the start; a keyboard without one gets a
  guess (down and up each column, then the thumbs), and the button says **Find my LEDs…**.
- **Click each LED** (the dot test's **None of these…**, when the answers can't fix it): Foxglove lights
  one LED at a time in bright white. Click where you see it on the drawing, under a key or between keys; **Can't see
  it** skips one, **Back** lights the one before again, and the count shows how far along you
  are. **Save** at the end, and scenes light every LED where it is (on firmware that takes the
  LEDs' places, the keyboard keeps drawing the scene that way with Foxglove closed too). Cancel (or leaving the
  page) gives the lights back as they were. To check the map again, open **Check LED map…**:
  once saved, the map is yours (a later Foxglove's map for the board doesn't replace it), and
  to start over, **Click each LED…** under **Doesn't match?**.
- **Effect:** Scanline, Sweep, Ripple, Breathe, Gradient, Drift, Two-tone or **Tide effect**,
  then its colour (and background) or palette (**From wallpaper** takes the colours of the
  wallpaper on screen), speed, direction and width. Changes show on the map at once, and on
  the lights too while the scene runs.
- **Screen glow** (Effects): your lights take the colours at the edges of your screens, like a
  TV's ambient light. Each device follows the screen edge nearest to where it stands on the Room
  map; drag it to change that. The first Start asks whether Foxglove may read your screen. The
  picture never leaves Foxglove and is never saved. While it reads, the tray icon shows an eye,
  and **Stop** is in the tray panel. **Stop allowing** (under the effect) takes the yes back.
  **Smoothing:** Quick, Even or Calm. It pauses during full-screen games (not borderless ones),
  while the PC is locked or the display is off, and with Pause Foxglove. Some streaming services
  show as black to other apps, so the lights stay dim during them.
- **Temperature** (Effects, needs Hideout): your lights show how warm the PC is, from a cool
  colour to a hot one. It needs Foxglove running inside Hideout with the **PC sensors** app on
  and allowed to share its readings with Foxglove; when one of those is missing, the card says
  which, and **Open Apps page** takes you to where you fix it. **Cool at** and **Hot at** set
  the two ends (20 to 100 °C in steps of 5, at least 10 apart). The colour changes at most
  about once a second (once in ten seconds while a game runs). With no reading the lights show
  a steady calm colour; a missing reading is never shown as 0.
- **Sound** (Effects): your lights get brighter as your PC gets louder, in the palette's colours,
  and rest at a dim colour when nothing plays or the sound is muted. **Smoothing:** Calm or
  Quick (Calm only while Windows' animation effects are off). The bar under it shows the level
  from quiet to loud while the scene runs. Foxglove only reads how loud your PC's sound is. It
  records nothing and never uses the microphone. While you play a game the keyboard holds one
  steady colour and the PC's lights keep following. It follows the speakers or headset Windows
  plays through, and pauses while the PC is locked, the display is off or Foxglove is paused.
- **Start** sends the scene to the lights; **Stop** puts back the colours from before (or the
  ones you picked for the keyboard or the case meanwhile). A plugin's notification still shows
  over a scene, and nothing is sent while the PC is locked, the display is off or Foxglove is
  paused.
- **Looks:** a look is a saved scene: its effect, palette or colour, speed, direction and
  width. Pick one to load it. To keep your own, type a name under **Save as look** and click
  **Save**; it shows under **Yours**, and **Remove** deletes one of yours.
- **Wallpapers:** when a Wallpaper Engine wallpaper on your PC comes with looks for Foxglove
  (a `foxglove.json` in its folder, such as the Bandit wallpapers), its looks show first under
  **Wallpapers**, in its own colours. They work with any wallpaper on screen, or none. The one
  Wallpaper Engine shows now says **On screen**. Tick **Right screen too** and, while one of
  them runs, the right screen shows that wallpaper's art; Stop puts your art back. A wallpaper
  that follows Foxglove gets the scene's clock as soon as the scene starts or its look changes.
  With no such wallpaper, the group isn't there.

- **Triggers** (under Effect, each for the profile you are in):
  - **Start with this profile:** switching to this profile starts its scene, and switching to a
    profile without the box stops it again, unless you pressed Start yourself. With program
    rules (Settings, Profile, "Switch profile by program") a game can bring its own scene. On
    Base settings it starts the scene when Foxglove starts.
  - **Ripple on key press:** each key you press sends one ring of the scene's colour out from
    that key. Foxglove only learns where the key is, never what it types.
  - **Sweep on layer change:** changing layer sends one sweep across the room in that layer's
    overlay colour.
  - Ripples and sweeps show only while a scene runs.

Each profile keeps its own scene, so switching to Game can bring a different look; your saved
looks are the same in every profile.

### Cycling the right screen's art

**Screens → Showing now → Rotation** steps through what the keyboard holds: the piece that
comes with it (the Bandit emblem), then the ones you kept on it. With nothing kept, **Next ›**
from a piece sent from this PC shows the emblem, and from the emblem there is nothing else to
show. To change what Rotation shows, keep or remove pieces on the keyboard, or play a playlist.
- **Playlist** (#522; needs keyboard firmware with STORE, else each step sends its piece): open
  **Playlist** under Rotation, tick **Play the playlist**, and **Add a piece…** from this PC, the
  keyboard's own art or your kept pieces; **↑** moves one earlier, **Remove** takes it out.
  Turning it on lends the playlist two free places on the keyboard (**Lend a place** / **Give one
  back**). Right after each step Foxglove puts the next piece from this PC into the lent place
  that isn't showing, without showing it, so the step to it is instant. Without Foxglove the
  keyboard keeps showing what those two places hold. To spare the keyboard's flash, a place is
  written at most once an hour; a step whose piece isn't in a place yet sends it from this PC
  (about a second, not kept). The places lent stay out of **Keep on keyboard**.
- **Next piece** comes on any of these, in any mix:
  - **on the art key** *(after 0.1)*: hold SYSTEM (both middle thumbs + Tab), then **P** for
    next and **O** for previous. While Foxglove runs, the left screen shows **ART** with the
    piece's place (3/7), a triangle the way it stepped and the piece's name, for about a second.
    Paused, quit, or without the app, the keyboard steps through its own built-ins and saved
    slots, and the left screen shows **ART** with the place in that list (2/3), the triangle and
    **BUILT-IN** or **KEPT** for about a second (the keyboard doesn't know the pieces' names).
  - **Lights wake**: the next piece each time the keyboard's lights come back on.
  - **every N minutes**.
- **Wallpaper:** the right screen shows the art that goes with the wallpaper on
  screen. It works best with Wallpaper Engine, found in any Steam library. Without it, or while
  it isn't running, your Windows desktop wallpaper counts: name the image after a wallpaper in
  the art folder's `wallpapers.json` (for example `fury-stars.png`). If Wallpaper Engine is
  installed somewhere Steam doesn't know, set `FOXGLOVE_WALLPAPER_ENGINE_DIR` to its folder.
  Press **Refresh** after installing or moving it.
- **Layer art:** give a layer its own art, for example Bandit Radar for GAME. It shows while you
  hold the layer (after 0.4 s, so a quick tap doesn't flash it), then the art before comes back.
- **Priority:** your own pick (or an art-key press) wins, then layer art, then preset art, then
  the wallpaper, then Rotation.

### Keeping art on the keyboard

**After a firmware update** Screens says what happened to your kept pieces and the keyboard's
own. Kept pieces normally survive an update (they live above the firmware). If a connect finds
some gone (after a settings reset, say), Foxglove puts each back into its old place from the
copy on this PC, without showing it, and says "Foxglove put back N of M kept pieces"; pieces
this PC has no copy of are named. A restore cut short (the keyboard went) goes on at the next
connect. Firmware without STORE can't do it unseen: keep those pieces again by hand.

The right half keeps up to 8 pieces of your own, and they play without this PC. **Screens → On
the keyboard** shows how full it is ("Kept: 5 of 8 places") and what each place holds.
- **Show a piece from this PC:** click it under **On this PC**. It shows until the keyboard
  restarts (the badge says **SHOWING UNTIL RESTART**); Foxglove sends it again after a restart
  while it runs.
- **Keep on keyboard:** one click on the piece (or under **Showing now**). Foxglove sends it,
  keeps it in a free place and shows it from there. When all places are full, it asks which
  piece to replace, says whether this PC still has a copy of it and whether a layer uses it, or
  offers **Just show it for now**.
- **Remove from keyboard:** right-click a kept piece. It asks first, and warns when this PC has
  no copy (the keyboard can't send a piece back).
- **Use instead of…** (right-click a kept piece): it shows wherever a built-in is chosen, in
  layer art and presets. The firmware itself doesn't change.
- **Add art… → A folder of frames…** adds folders of `frame_N.png` + `meta.txt` sets (like
  `art-src\bandit\out`); each set shows under **On this PC** and is converted when you show or
  keep it.
- **The strip** under Showing now (and in the tray) says what is being sent, how it ended, and
  what to do when something goes wrong, for example "The right half is asleep. Press any key on
  it, then: Try again".
- **After a firmware update** the keyboard card says what happened to the art: whether your kept
  pieces are still there, and which pieces came or went with the new firmware. A built-in you
  picked follows its name, not its number, so it stays the same picture.
- **The tray panel's Screens part** shows the left screen's line with **Pause**, the right
  screen's piece and badge, **‹** / **Next ›** through Rotation, **Art…** (opens Screens) and
  the same strip. Adding files happens on the Screens page.

## 9. Plugins

**The Plugins page.** Each plugin runs as its own small program with only the permissions you
approve when you install it. Only signed plugins run, unless you turn on developer mode.
- **Installing:** the catalog lists the first-party plugins as "Coming soon" until they're
  published. For now a plugin installs from its file (**Install from file…**), which shows
  exactly what it may do first.
- **Plugins nobody has signed:** they install and run only with **Developer mode** on (at the
  foot of the Plugins page, off by default), and you OK each build once. They're marked
  SIDELOADED and UNSIGNED. With developer mode off they stay installed but off. To publish your
  own, see [Publishing your own plugin](local-api.md#publishing-your-own-plugin).
- **Managing:** each installed plugin has an on/off switch, **Remove** (two clicks), its status
  (running / restarting / stopped), its permissions, and **Options** for its own settings.
- **Keys for a plugin:** a plugin's actions (pause the timer, mute the mic) each get a key from
  **F13–F24**. Put that key on your keymap in ZMK Studio or VIA. It types nothing, and Foxglove
  passes it to the plugin. A key that another program already holds is flagged.

| plugin | what it does | you set up |
|---|---|---|
| **Pomodoro** | focus and rest periods; a big countdown on the left screen; red / green lights; a long rest every four rounds | keys for **Pause or resume** and **Start a new focus period** |
| **Mic mute** | MUTED (bright) / LIVE / ? on the left screen, red when muted; mutes Windows' default communications mic | keys for **toggle**, **mute**, **unmute**. Apps can still mute themselves separately |
| **Broadcast Status** | OBS: READY / REC / LIVE and the scene name on the left, red on the keyboard while live; it only listens | in OBS, **Tools → WebSocket Server Settings** (port 4455); paste its password into the plugin's settings (kept in Windows' credential store) |
| **OpenRGB (E1.31)** | OpenRGB colours your keyboard | in OpenRGB, add an E1.31 device at 127.0.0.1, universe 1. It listens on this PC only (UDP 5568) |
| **SignalRGB** | SignalRGB lights the keyboard with the rest of your setup | coming soon; listed in the catalog |

While a plugin's frame is on the left screen, it's in charge of it. Foxglove's own clock comes
back when the plugin lets go, or at the latest after a minute.

## 10. Other keyboards (VIA)

**Keyboard → Other keyboards** shows QMK keyboards with VIA (like a Keychron K5 Pro) in
the overlay, over USB. Foxglove only **reads** them: their keymap, layers and lights. It never
changes them.
- **Setup:** tick **Use VIA keyboards** and add the keyboard's VIA definition (the JSON from its
  maker) with **Add VIA definition (JSON)…**. Foxglove uses a definition for the keyboard
  whose vendor and product id match its `vendorId` and `productId` (a K5 Pro ANSI white is
  `0x3434` / `0x0253`). Keychron publishes its K Pro definitions on its own site, not in
  VIA's list. Then press **Refresh**.
- **No definition:** **Find any VIA or Vial keyboard** still finds it, with its lights but
  no keymap. Keychron's white (single-colour) boards have no lights over VIA.
- **No VIA definition to be found:** the same button also takes the keyboard's QMK
  `keyboard.json` or `info.json`. Foxglove draws the keys from its layout (the one for your
  variant's folder, else the file's first) and reads the layers from the keyboard; the board
  then says **Definition: from a loaded QMK layout**. QMK often keeps the ids and layouts in
  the folder above, so download the keyboard's whole folder, keep it as it is, and add the
  file in your variant's folder. For a Keychron K Pro board they're in Keychron's public QMK
  fork, for example the K5 Pro ANSI white:
  [keyboards/keychron/k5_pro/ansi/white](https://github.com/Keychron/qmk_firmware/tree/bluetooth_playground/keyboards/keychron/k5_pro/ansi/white)
  (its layouts are in `k5_pro/info.json`). The same board folder's
  [via_json](https://github.com/Keychron/qmk_firmware/tree/bluetooth_playground/keyboards/keychron/k5_pro/via_json)
  folder has VIA definitions too.
- **Let other apps use it** closes Foxglove's connection to it, so VIA or the maker's
  app can use it without two programs talking at once. **Resume** connects again.
- **Active layer:** stock firmware doesn't report it, so it shows as unknown.
- **The same keyboard on another port:** Foxglove asks whether it's the one you used before.

## 11. If something goes wrong

The keyboard types without the app, so first quit Foxglove (tray icon → **Quit**) and check
that typing works. Then find your case below.

### The left half stops typing after an update

1. Double-tap the left half's reset button. A USB drive appears.
2. Copy the **left** file onto it (`foxglove-<version>-left.uf2` in a release,
   `eyelash_corne_studio_left.uf2` in a CI build). The half restarts by itself.
3. Check that it types over the cable before you touch the right half.

### The right half doesn't talk (right screen frozen, right-hand keys dead)

1. Switch both halves off and on again.
2. Still dead: flash the right half again with the same release as the left
   ([section 7](#7-updating-the-keyboards-firmware)).

### Last resort: reset the saved settings

This wipes the halves' saved settings and every Bluetooth pairing.

1. Double-tap a half's reset button and copy the settings-reset file
   (`foxglove-<version>-settings-reset.uf2` in a release, `settings_reset-nice_nano_v2-zmk.uf2`
   in a CI build) onto the drive. Do the same for the other half.
2. Flash each half's normal file again, left first. The halves find each other on their own.
3. Pair the keyboard with Windows again (Settings → Bluetooth & devices → Add device →
   "Eyelash Corne"), on slot 1 ([section 6](#6-it-types-on-the-cable-but-not-on-bluetooth)).

### The keyboard went dark and won't wake (soft off)

**SYSTEM + M**, held for 2 seconds, switches both halves off. Keys can't wake them.

1. Press each half's reset button once (once, not twice, or you get the USB drive).

### When the keyboard's lights go dark on their own

- **On USB power** (the cable in): the lights stay on while the PC is awake, with Foxglove
  running. They go dark when the PC's screen turns off or the PC sleeps, and come back when the
  screen comes on or you unlock. Locking alone keeps them on. With Foxglove closed they stay on
  for 10 minutes after your last key.
- **On battery:** they go dark 30 seconds after your last key, and the half sleeps after 30
  minutes. A key wakes it.
- **The right half** keeps its battery rules while only the left is plugged in: it goes dark on
  its own to save its battery. Plug it in too to keep it lit.

### The lights stay stuck after Foxglove closes

A plugin or Foxglove set the colour and nothing changed it back.

1. Open Foxglove again and set the colour on the **Lights** page.
2. Or set them from the keyboard: hold the middle left thumb (NUMBER), then **X** on, **Z** off,
   **B** next effect, **comma** / **period** brighter or dimmer.

### The screen flickers black, or the PC is slow after sleep

On this kind of PC, the NVIDIA graphics driver sometimes resets (Windows logs "display driver
stopped responding"). It also misbehaves while the screen is off in Modern Standby. Foxglove
notices a reset and starts a fresh copy of itself, at most 3 times in 10 minutes. If the PC is
sluggish after sleep:

1. Update the NVIDIA driver and the NVIDIA app, and turn off the NVIDIA overlay.
2. If it's still slow, restart the PC. Restarting Foxglove alone doesn't fix it, since the
   problem is outside the app.

### The volume number moves but the sound stays the same

Some headsets and USB dongles take Windows' volume into their own hardware and sometimes don't
apply it: the knob, the volume keys and Windows' slider all move the number, and the sound stays
as loud. For those, Foxglove can set the volume itself: **Settings > Keyboard > Knob > MASTER
VOLUME > Foxglove sets this device's volume**. It is on by default for devices Foxglove knows do
this, and you can turn it on for any device whose volume Windows hands to the hardware. While it
is on, Foxglove holds the device itself near the top and turns each app down by master's amount
instead, so the knob, Windows' slider and the volume keys all change the sound. Windows' slider
goes back near the top after you let go of it; Foxglove's card above it shows the level you chose.
The card is a small window of its own that appears for a moment and never takes focus or clicks; it is
not shown over an exclusive full-screen game, while the PC is away, or while Foxglove is paused.
Windows' Volume mixer shows the lower app levels, and the knob shows each app's own. Apps that
take exclusive control of the device play at full volume. If Windows lets apps take exclusive
control, **Open Sound settings** opens Windows' Sound panel, where you can turn that off on the
device's Properties > Advanced tab. If you turn it off or quit Foxglove while master is muted,
the apps stay muted until you unmute the device, so nothing gets loud on a device that ignores its
mute too. Foxglove unmutes them when it sees the device unmuted, or at its next start. If Foxglove
ever stops without putting the levels back, it puts them back when it starts again; Windows'
**Settings > System > Sound > Volume mixer > Reset** also puts every app back at full volume.
If the Knob card says master volume is paused, quit and start Foxglove again; if it stays paused,
Windows' **Settings > System > Sound > Volume mixer > Reset** puts every app back at full volume.

### Reporting a problem

1. Open Foxglove's settings and click **Copy diagnostics** at the top right. It copies the app
   and firmware versions, the connection, plugins, Windows and the graphics card, and the last
   200 log lines. Your user name, PC name and passwords are left out.
2. Paste it into the issue or message.
3. The full log is in `%APPDATA%\Foxglove\logs\foxglove.log` (**App → Troubleshooting → Open log folder**, or the tray menu's **Open log folder**). If that folder couldn't be opened at start, the log goes to `%LOCALAPPDATA%\Foxglove\logs\` instead, and Keyboard health says so.

## Hideout: an app's saved secrets

Hideout keeps the secrets you enter for an app. It gives them to the app, and replaces or
removes them when the app asks, only while the app is allowed **Keep its own secrets**. Without
that, you can still save and remove them, the app's settings say Hideout doesn't give it what is
saved, and the saved values are kept. To change it, open **Apps** and press **Change…** under
the app's permissions. If the app is already running when you allow it, it gets them at once.
If Hideout can't tell that the running app is the one you allowed, the app's settings say so: on
the Apps page open **More actions** on its row, choose **Turn off**, then choose **Turn on**.

Where the permission is marked **Not limited**, the app can do this on its own, whatever is
chosen: an app that runs as an ordinary program is marked this way. Where it isn't marked,
turning it off doesn't take back what a running app has already read: it keeps that until it
stops.

A connection to one named host and port that you have never answered shows, for an app that
runs as an ordinary program, as plain information with no box: "Uses the network. Hideout doesn't
limit a program's own network use. Allow also lets it connect here through Hideout; you can turn
that off later in Apps." Allow records it as allowed (it counts in "Allow N", so the button never says "Allow none" while
such a row is shown), and in Apps it has a switch. If you turned a
network connection off or on before, every network item of that app keeps its box, and so does any
wide ask (a host such as \*.example.com, or any port).

If an update puts the app in a new folder, or
Hideout otherwise can't be sure it is the same app, it won't use the secrets saved before. To
enter them again:

1. Turn the app on.
2. Choose **Open** on its row.
3. Under **Settings**, type each secret and choose **Save**.

An app with no page in Hideout has no **Settings** there: set its secrets up again in the app itself.

Removing the app from Hideout deletes its saved secrets.

## Hideout: when Foxglove is already open

If Foxglove is on in Hideout and a Foxglove of its own is open when Hideout starts, or when you
turn it on, Hideout asks that copy to quit and then runs Foxglove itself. The row reads
**Closing the other copy of Foxglove…** meanwhile. If the copy stays open, Hideout starts
nothing and says so on **Apps** (and in a notification when its window is closed): quit Foxglove
from its tray icon, then press **Start again**. If this happens as Hideout starts, Foxglove stays
turned on in Hideout; the next time Hideout starts it tries again. Hideout can't close a copy for
you while Hideout runs as administrator and the copy doesn't. Foxglove's own settings and its
Start with Windows shortcut are not changed.

To go back, choose **Run Foxglove on its own** in Hideout's tray menu (there while Foxglove is
on in Hideout). Hideout turns Foxglove off, waits for it to close and then starts it on its own;
a notification says how it went. The Apps row reads **Runs on its own**. To bring it back into
Hideout, open **Apps** and press **Turn on** for Foxglove.

## Hideout: after it restarts

Hideout takes back the apps it left running, or ends them and starts them again. It ends only
what it can tell it started. When it couldn't reconnect to an app, the app's row on **Apps**
says when it was started again.

If a row says **Not started** and names an earlier copy, Hideout starts no second one. Restart
your PC to end that copy.

A permission that says **Couldn't check** may not be limited: Hideout couldn't see how the app
runs. Restart your PC so Hideout can check again.

## Hideout: Gaming mode

While you play, Hideout holds back the heavy work that would take the PC's graphics card or
processor from the game: loading a local AI model, search, and making pictures. They carry on
by themselves when the hold ends.

Two things start the hold, and the tray menu says which. Right-click Hideout's tray icon:

- **Gaming mode: turned on by you.** You chose **Gaming mode** in the tray menu. It stays on,
  also after a restart, until you choose it again.
- **Gaming mode: Escape from Tarkov is running.** A game from Hideout's list of games is
  running. Two games read `Escape from Tarkov and Rust are running`, three or more
  `Escape from Tarkov and 2 other games are running`. Nothing is saved: the hold ends when the game closes.

When nothing holds, the item reads plain **Gaming mode**, with no check mark.

**I'm not gaming.** It is in the tray menu only while a game is what holds, right below **Gaming
mode**. Choose it when the game was caught by mistake, or you are only in its launcher, and work
carries on. The item then reads **Gaming mode: off, you said you're not gaming**, and **I'm not
gaming** goes. It lasts until that game closes. It is never remembered: start the game again,
start another one, or restart Hideout, and the hold comes back. Unchecking **Gaming mode** while
a game holds does the same thing. If you turned Gaming mode on yourself, **I'm not gaming** is
not shown: choose **Gaming mode** to turn it off.

If a program is caught again and again, add a word from its program name to `not_games` in
`%LOCALAPPDATA%\Hideout\games.toml` (next to `hideout.toml`), for example
`not_games = ["updater"]`, and restart Hideout. The same file lists your own games, one full
folder path per line in `games`; the last folder's name is the name the tray shows.

**Checking for games.** For a moment after Hideout starts, the item reads **Gaming mode:
checking for games…**. Nothing is held and nothing says "off" meanwhile. If it stays, quit Hideout
from the tray menu and start it again. If it reads **Gaming mode: can't check for games**, Hideout
can't see which games run, so nothing pauses for them: choose **Gaming mode** in the tray menu while you play.

**The keyboard's game layer** is only a hint. It pauses nothing, and nothing needs clearing.
To leave the layer, switch layers on the keyboard as usual (see "The layers").

**Where you see it.** In the Workbench, the Engines page, search and Making say what is paused and
why, for example `Paused while Escape from Tarkov is running. Not playing? Choose "I'm not gaming" in
the tray menu.` or `Paused because you turned on Gaming mode. Turn it off in the tray menu to continue.`
A turn that failed because of the pause says `...then press Retry.` At the command line,
`hideout --gaming` prints `on (...)`, `off` or `unknown (...)` and exits 3, 0 or 6; only 0 means
off and only 3 means on.

## Where things are kept

| what | where |
|---|---|
| Foxglove's settings, profiles, saved looks, plugin settings | `%APPDATA%\Foxglove\foxglove.toml` (one file; older `*.ini` files are imported once and renamed `*.migrated`) |
| the overlay's own settings (KeyPeek's) | `%APPDATA%\Foxglove\config\settings.ini` |
| keymap cache | `%APPDATA%\Foxglove\config\keymap-*.studio` |
| art library (pushed animations, wallpaper art, converted source sets) | `%APPDATA%\Foxglove\config\art\` |
| installed plugins | `%APPDATA%\Foxglove\plugins\` |
| plugin passwords and tokens | Windows Credential Manager (`Foxglove/plugin/<id>/<name>`), never in a file |
| updates downloaded | `%LOCALAPPDATA%\Foxglove\updates\` |
| firmware flash history | `%LOCALAPPDATA%\Foxglove\flash-history.log` |
| Foxglove's log (two files, about 2 MB at most) | `%APPDATA%\Foxglove\logs\foxglove.log` and `foxglove.1.log` |
| the Hideout hub's settings, bound keys and tile layout | `%LOCALAPPDATA%\Hideout\hideout.toml` |
| the apps the Hideout hub has seen run | `%LOCALAPPDATA%\Hideout\apps-seen.txt` |

**Workbench conversations:** the Workbench keeps its conversations in its own data folder and
copies them there once from the older folder (`%LOCALAPPDATA%\Hideout\workbench`). The copy never changes or
deletes the older folder. If you go back to an older Hideout and then update again, conversations
saved meanwhile stay in the older folder and aren't listed; Hideout tells you on the Workbench page.

**Hideout and privacy:** Hideout notices when other apps that your apps work with (like OBS or
iCUE) start or quit, so their tiles show up. It keeps a list of those apps on this PC only.
**Settings → Forget seen apps** clears that list.

To try Foxglove without touching your real settings, run a test copy from PowerShell:

1. Open a new PowerShell window.
2. Choose an empty settings folder:
   `$env:FOXGLOVE_CONFIG_DIR = "$env:TEMP\foxglove-try"`
3. Allow the copy's windows:
   `$env:FOXGLOVE_LAB_REAL_WINDOWS = "1"`
4. Allow its tray icon:
   `$env:FOXGLOVE_LAB_REAL_TRAY = "1"`
5. Start it:
   `& "$env:LOCALAPPDATA\Programs\Foxglove\foxglove.exe"`

   If you skipped step 4, this window prints the copy's stop line. Copy it now: the next command's output can cover it.
6. When you're done, choose **Quit** from the copy's tray icon. If your usual Foxglove is running,
   there are two icons.
7. Close that PowerShell window.

The test copy doesn't open your keyboard, change lights or volume, control Wallpaper Engine, show
notifications, or ask online for updates or the published plugin catalog.

**Set both steps 3 and 4.** Without them the copy can run unseen, and starting it again won't show
it. To stop an unseen copy, run the `Stop-Process` line the PowerShell window printed. If it's covered, run step 5 again in that window: it prints the line again and doesn't start a second copy.

If that window is closed, run `notepad "$env:TEMP\foxglove-try\logs\foxglove.log"` to open the
copy's log. Find the last line with `Stop-Process -Id` and a number. Run `Get-Process -Id` with
that number. Run that `Stop-Process` line only if `Get-Process` shows `foxglove`. The running
copy may have written no such line (tray icon or older build). If there's none, quit your usual
Foxglove from its tray icon, end `foxglove.exe` in Task Manager's **Details** tab, then start
your usual Foxglove from the Start menu.

Set `FOXGLOVE_CONFIG_DIR` only in that PowerShell window. Set for your Windows account, it
makes every start of Foxglove a hidden test copy.
