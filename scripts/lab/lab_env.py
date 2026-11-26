"""What a lab run's Foxglove is started with (#1528): its environment and its local API name.

**A lab app changes nothing on the user's real devices or live app unless its case names that
device on purpose.** The shell a case runs in is the user's: whatever switch is set there would
reach every lab app started from it. So the app's environment is built here, from four lists
(stdlib only; `labkit.App` and `plugin_actions.py` use it, `scripts/check_lab_reach.py` checks
that every `FOXGLOVE_*` / `HIDEOUT_*` name the Rust sources read is in one of them):

- OPT_IN: one switch per class of real device. It reaches the app only when the case asked for
  that class (`real_keyboard=True`, ...) AND On-call set the switch to `1` in the shell. Never
  through a case's own `env`.
- DROPPED: switches that widen what the app does or point it somewhere. Never taken from the
  shell; a case that needs one says so in its own `env`. Every `HIDEOUT_*` name is dropped too:
  a lab Foxglove is started alone, never as a part of the user's running hub.
- SET: what the harness itself sets, last, so nothing overrides it.
- PASSES: read by some program in the tree, and neither a device nor a reach switch.
"""
import re
import secrets

# case argument -> the switch On-call sets to 1.
OPT_IN = {
    'real_mic': 'FOXGLOVE_LAB_REAL_MIC',            # the real microphone's mute (#1526)
    'real_keyboard': 'FOXGLOVE_LAB_REAL_KEYBOARD',  # the real keyboard: opened, written, held
    'real_lights': 'FOXGLOVE_LAB_REAL_LIGHTS',      # the PC's and the case's real lights
}

# name -> why it never comes from the shell.
DROPPED = {
    'FOXGLOVE_VIA_WRITES': "writes the keyboard's own settings",
    'FOXGLOVE_DEV_UNSIGNED_PLUGINS': 'runs add-ons nobody signed',
    'FOXGLOVE_DEV_UNSIGNED_KITS': 'takes kits nobody signed',
    'FOXGLOVE_PLUGINS_AUTOINSTALL': 'installs an add-on at start',
    'FOXGLOVE_PLUGIN_CATALOG_URL': 'points the catalogue somewhere else',
    'FOXGLOVE_WALLPAPER_ENGINE_DIR': 'points at a wallpaper folder',
    'FOXGLOVE_WALLPAPER_OVERRIDE': 'a test hook for the wallpaper on screen',
    'FOXGLOVE_AWAY_OVERRIDE': 'a test hook for the PC being away',
    'FOXGLOVE_FLASH_HISTORY': "points at a keyboard update history",
    'FOXGLOVE_FLASH_LOCK': "points at a keyboard update's lock",
    'FOXGLOVE_LAB_PANIC': 'a test hook that stops a page',
    'FOXGLOVE_SCENE_DEMO': 'starts a demo scene on the lights',
}
DROPPED_PREFIX = 'HIDEOUT_'

# What the harness sets itself.
SET = ('FOXGLOVE_CONFIG_DIR', 'FOXGLOVE_APP_OK', 'FOXGLOVE_PIPE')

# name -> why it may come from the shell.
PASSES = {
    'FOXGLOVE_DISABLE': 'turns parts of the app off for a measurement; opens nothing',
    'FOXGLOVE_DUMP_PANEL': 'writes the panel picture to a file the case names',
    'FOXGLOVE_GPU_RESETS': 'a diagnostic count',
    'FOXGLOVE_LIVE_ART_DUMP': 'writes frames to a folder for a diagnosis',
    'FOXGLOVE_TRACE_REPAINT': 'a repaint trace in the log',
    'FOXGLOVE_UI_PREVIEW_DIR': 'read by tests that write review pictures',
    'FOXGLOVE_UPDATE_VECTORS': 'read by tests that rewrite their expected values',
    'FOXGLOVE_TEST_PORT': 'read by an ignored hardware test only',
    'FOXGLOVE_TEST_STUDIO': 'read by an ignored hardware test only',
    'FOXGLOVE_GIT_SHA': 'read when the app is built',
    'FOXGLOVE_IDENTITY_PUBLISHER': 'read when the app is built',
    'FOXGLOVE_SPARSE_IDENTITY': 'read when the app is built',
    'FOXGLOVE_MSIX': 'a marker in a packaging template, not a variable',
    'FOXGLOVE_IDENTITY_RELAUNCHED': 'the app sets it for its own restart',
    'FOXGLOVE_LOCAL_TOML': "the lab tool's own settings file",
    'FOXGLOVE_LEFT_SERIAL': "the lab tool's port for the left half",
    'FOXGLOVE_RIGHT_SERIAL': "the lab tool's port for the right half",
    'FOXGLOVE_SLOT_READ_BACKUP': "the lab tool's backup file for one case",
    'FOXGLOVE_SLOT_READ_SLOT': "the lab tool's place for one case",
    'FOXGLOVE_LAB_INJECTIONS': "the lab's record of the input it sent itself",
    'FOXGLOVE_LAB_TEST_DIR': "set by the lab tool's own tests",
    'FOXGLOVE_UPDATE_KEY': 'read by the release signer, not the app',
    'FOXGLOVE_SIGN_PASSWORD': 'read by the add-on signer, not the app',
}


def dropped(name):
    """Whether `name` never reaches a lab app from the shell."""
    name = name.upper()  # Windows names ignore case
    return name in DROPPED or name.startswith(DROPPED_PREFIX) or name in OPT_IN.values()


def user_pipe(username):
    """The local API name of the user's own Foxglove (crates/plugin-host/src/pipe.rs)."""
    return r'\\.\pipe\foxglove-' + re.sub(r'[^A-Za-z0-9_-]', '', username or '')


def own_pipe(username):
    """A local API name of this run's own: the user's name, a dot, and letters and digits. The
    app serves no other shape, and a lab app refuses the user's name itself."""
    return user_pipe(username) + '.lab' + secrets.token_hex(8)


def child_env(shell, cfg, pipe, case_env=None, **asked):
    """The environment of a lab app: `shell` without the switches, the case's own `case_env`,
    the device switches the case asked for and On-call set, then what the harness sets."""
    unknown = set(asked) - set(OPT_IN)
    if unknown:
        raise TypeError(f'not a device switch: {sorted(unknown)}')
    env = {k: v for k, v in shell.items() if not dropped(k)}
    env.update(case_env or {})
    for flag, name in OPT_IN.items():
        for k in [k for k in env if k.upper() == name]:
            del env[k]
        if asked.get(flag) and shell.get(name) == '1':
            env[name] = '1'
    env.update({'FOXGLOVE_CONFIG_DIR': str(cfg), 'FOXGLOVE_APP_OK': '1', 'FOXGLOVE_PIPE': pipe})
    return env
