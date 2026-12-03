#!/usr/bin/env python3
"""Source lint (#1528): a lab or test run reaches no real device and no switch it wasn't given.

A copy of Foxglove started for a test runs on the user's PC, beside the user's own Foxglove, with
the user's keyboard and lights plugged in. It changes nothing on them unless its lab case names
that device on purpose. Two things keep it so, and this check fails when either slips:

    python scripts/check_lab_reach.py

1. Device opens. Every `.rs` file under ROOTS (recursively, test code included, comments left
   out) that names a call which lists or opens a real keyboard or light (OPENS: `HidApi::new`,
   `KeyboardApi::new`, `serialport::`, `open_serial(`, `open_ble(`, `LampArray::FromIdAsync`,
   `SerialTransport::open`, `PlatformBleTransport::connect_device`, `open_path(`,
   `open_device(`; and, in the device crates only (SCOPED), `TcpStream::connect` and
   `CreateFileW`, which the rest of the code uses for sockets and files that are no device)
   must be in GUARDED. An entry names the guard the file must still call, which refuses a run
   that may not reach that device (`foxglove_devices::reach`, the app's `lab_run`), or `None`
   with the reason the file needs none. A file not listed fails; so does a listed file that
   lost its guard or names no such call any more.

2. Switches. Every `"FOXGLOVE_*"` / `"HIDEOUT_*"` name in those sources must be in one of the
   lists of scripts/lab/lab_env.py (OPT_IN, DROPPED or its prefix, SET, PASSES), so a new switch
   can't reach a lab app from the shell without somebody deciding that it may. A listed name no
   source has any more fails too.

3. The forced scale is lab builds' code only (LAB_SCALE). Only those files call
   `set_zoom_factor`, each inside a function whose own `cfg` names the file's lab feature; the
   variable's name is declared under that feature; and the feature is not one the app builds by
   default. So a released program has nothing that draws at a scale the user's display isn't at.

Exit 0 when clean, 1 with one line per problem. `--self-test` checks the scanner on made-up text.
"""
import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.path.insert(0, str(Path(__file__).resolve().parent / 'lab'))
from check_audio_writes import code, rust_files  # noqa: E402  (the same comment-blind reader)
import lab_env  # noqa: E402

OPENS = ('HidApi::new', 'KeyboardApi::new', 'serialport::', 'open_serial(', 'open_ble(', 'LampArray::FromIdAsync',
         'SerialTransport::open', 'PlatformBleTransport::connect_device', 'open_path(', 'open_device(',
         'TcpStream::connect', 'CreateFileW')
# Calls that mean a device only where devices are spoken to: elsewhere they open the app's own
# sockets, pipes and files (the live feed, the local API, the hub), which are no device.
DEVICE_CRATES = ('crates/devices/', 'crates/via/', 'crates/foxglove-link/', 'crates/hostpanel/',
                 'crates/foxglove-lab/')
SCOPED = {'TcpStream::connect': DEVICE_CRATES, 'CreateFileW': DEVICE_CRATES}
OPEN = re.compile('|'.join(re.escape(o) for o in OPENS))
NAME = re.compile(r'"((?:FOXGLOVE|HIDEOUT)_[A-Z0-9_]+)"')

KEYBOARD = 'the keyboard is off in a lab or test run unless its case named it'
LIGHTS = "the PC's lights are off in a lab or test run unless its case named them"
HAND_TOOL = "a tool somebody runs by hand on the real devices; it says so at the top of main"

# file: (the guard it must call, or None; why).
GUARDED = {
    'app/src/device_discovery.rs': ('lab_run::keyboard()', KEYBOARD),
    'app/src/foxglove/link.rs': ('lab_run::keyboard_guard()', KEYBOARD),
    'app/src/foxglove/reconnect.rs': ('lab_run::keyboard_guard()', KEYBOARD),
    'app/src/protocols/mod.rs': ('lab_run::keyboard_guard()', KEYBOARD),
    'app/src/protocols/via.rs': ('lab_run::keyboard_guard()', KEYBOARD),
    'app/src/protocols/vial.rs': ('lab_run::keyboard_guard()', KEYBOARD),
    'app/src/protocols/zmk_rpc.rs': ('lab_run::keyboard_guard()', KEYBOARD),
    'app/src/foxglove/keymap_cache.rs':
        (None, 'open_serial is called only from protocols/zmk_rpc.rs, behind its guard, and from an ignored hardware test'),
    'app/src/foxglove/pc_lights.rs': ('lab_run::lights()', LIGHTS),
    'app/src/foxglove/scene_lamps.rs': ('lab_run::lights_guard()', LIGHTS),
    'crates/devices/src/pc_lighting/hid.rs': ('reach::guard_device(Class::Lights)', LIGHTS),
    'crates/devices/src/hidpp/hid.rs': ('reach::guard_device(Class::Lights)', LIGHTS),
    'crates/devices/src/pc_lighting/openrgb/client.rs': ('reach::guard_device(Class::Lights)', LIGHTS),
    'crates/via/src/hid.rs': ('reach::guard_device(Class::Keyboard)', KEYBOARD),
    'crates/via/src/location.rs': (None, 'an ignored test somebody runs by hand; it only lists'),
    'crates/foxglove-link/src/link.rs': ('crate::hid::guard()', KEYBOARD),
    'crates/foxglove-link/src/devices.rs': ('crate::hid::guard()', KEYBOARD),
    'crates/foxglove-link/src/hid.rs': ('guard()?', KEYBOARD),
    'crates/foxglove-link/src/hid_input_windows.rs':
        (None, 'its open is called only from hid.rs of the same crate, behind that guard'),
    'crates/hostpanel/src/main.rs': ('reach::hand_tool(', HAND_TOOL),
    'crates/foxglove-lab/src/rates.rs': (None, "the lab tool's own measurement; main.rs says it is run by hand"),
    'crates/foxglove-lab/src/studio.rs': (None, "the lab tool's own keyboard session; main.rs says it is run by hand"),
}


# The forced-scale files: (the variable they read, the cargo feature that is never released).
LAB_SCALE = {
    'app/src/foxglove/lab_scale.rs': ('FOXGLOVE_LAB_SCALE', 'lab-hooks'),
    'crates/hideout-shell/src/lab_scale.rs': ('HIDEOUT_LAB_SCALE', 'lab-switches'),
}
ZOOM = 'set_zoom_factor'
FN = re.compile(r'^\s*(?:pub(?:\([^)]*\))?\s+)?(?:const\s+)?fn\s+\w+')


def attributes_above(lines, i):
    """The attributes in the unbroken block of attribute and comment lines above line `i`."""
    out = []
    j = i - 1
    while j >= 0 and lines[j].strip().startswith(('#[', '//')):
        if lines[j].strip().startswith('#['):
            out.append(lines[j].strip())
        j -= 1
    return ' '.join(out)


def gated(attributes, feature):
    return f'feature = "{feature}"' in attributes and 'not(' not in attributes


def check_scale(files, app_toml, sites=None):
    """One line per way the forced scale could reach a released program."""
    sites = LAB_SCALE if sites is None else sites
    problems = []
    for rel in sorted(files):
        if rel not in sites and ZOOM in code(files[rel]):
            problems.append(f'{rel}: calls {ZOOM}; a forced scale belongs in a lab_scale.rs listed in '
                            f'LAB_SCALE (scripts/check_lab_reach.py)')
    for rel, (name, feature) in sorted(sites.items()):
        if rel not in files:
            problems.append(f'{rel}: listed in LAB_SCALE but not there')
            continue
        raw = files[rel].replace('\r\n', '\n').split('\n')
        seen = code(files[rel]).replace('\r\n', '\n').split('\n')
        for i, line in enumerate(seen):
            if ZOOM in line:
                f = next((j for j in range(i, -1, -1) if FN.match(raw[j])), None)
                if f is None or not gated(attributes_above(raw, f), feature):
                    problems.append(f'{rel}:{i + 1}: {ZOOM} outside a function gated on {feature}')
        declared = [i for i, line in enumerate(seen) if 'const' in line and f'"{name}"' in line]
        if len(declared) != 1 or not gated(attributes_above(raw, declared[0]), feature):
            problems.append(f'{rel}: {name} must be declared once, directly under cfg(feature = "{feature}")')
    default = re.search(r'^default\s*=\s*\[(.*?)\]', app_toml, re.M | re.S)
    if default and 'lab-hooks' in default.group(1):
        problems.append('app/Cargo.toml: lab-hooks is a default feature; a release would carry the lab hooks')
    return problems


def opens(text, rel):
    """(line number, call) for every device open named in `text` (file `rel`) outside comments."""
    return [(n, m.group(0)) for n, line in enumerate(code(text).split('\n'), 1) for m in OPEN.finditer(line)
            if rel.startswith(SCOPED.get(m.group(0), ''))]


def check_opens(files, guarded=None):
    """One line per problem in `files` ({repo-relative path: text})."""
    guarded = GUARDED if guarded is None else guarded
    problems, used = [], set()
    for rel in sorted(files):
        found = opens(files[rel], rel)
        if not found:
            continue
        if rel not in guarded:
            n, name = found[0]
            problems.append(f'{rel}:{n}: {name}: lists or opens a real device outside the guarded files; ask '
                            f'foxglove_devices::reach (or the app\'s lab_run) first, then list the file in '
                            f'scripts/check_lab_reach.py')
            continue
        used.add(rel)
        guard = guarded[rel][0]
        if guard and guard not in code(files[rel]):
            problems.append(f'{rel}: no longer calls {guard}, the guard scripts/check_lab_reach.py lists for it')
    for rel in sorted(set(guarded) - used):
        problems.append(f'{rel}: listed in scripts/check_lab_reach.py but names no device open now; take it off the list')
    return problems


def names(files):
    """Every FOXGLOVE_* / HIDEOUT_* name in a string of `files`, outside comments."""
    return {m.group(1) for text in files.values() for m in NAME.finditer(code(text))}


def listed(name, env=lab_env):
    return (name in env.OPT_IN.values() or name in env.DROPPED or name.startswith(env.DROPPED_PREFIX)
            or name in env.SET or name in env.PASSES)


def check_names(files, env=lab_env):
    """One line per switch that no list of lab_env decides, or that a list still has for nothing."""
    found = names(files)
    problems = [f'{name}: read in the Rust sources but in no list of scripts/lab/lab_env.py; say whether a lab '
                f"app may get it from the shell (PASSES) or not (DROPPED, or OPT_IN for a real device)"
                for name in sorted(found) if not listed(name, env)]
    lists = (('OPT_IN', set(env.OPT_IN.values())), ('DROPPED', set(env.DROPPED)), ('SET', set(env.SET)),
             ('PASSES', set(env.PASSES)))
    for title, have in lists:
        for name in sorted(have - found):
            problems.append(f'{name}: in {title} of scripts/lab/lab_env.py but no Rust source names it now; take it off')
    seen = {}
    for title, have in lists:
        for name in sorted(have):
            if name in seen:
                problems.append(f'{name}: in both {seen[name]} and {title} of scripts/lab/lab_env.py')
            seen[name] = title
    return problems


def self_test():
    import types
    f = 'crates/x/src/y.rs'
    for line in ('let api = HidApi::new()?;', 'let api = hidapi::HidApi::new_without_enumerate();',
                 'KeyboardApi::new(vid, pid, 0xff60, None)', 'serialport::available_ports()',
                 'serialport::new(port, 115_200).open()', 'StudioClient::open_serial(&port)',
                 'StudioClient::<T>::open_ble(id)', 'LampArray::FromIdAsync(&id)',
                 'SerialTransport::open(&port)', 'PlatformBleTransport::connect_device(&id).await',
                 'api.open_path(&c.path)', 'api.open_device(&api, &info)'):
        assert check_opens({f: f'fn f() {{ {line} }}\n'}, {}), line
        assert not check_opens({f: f'// {line}\n/* {line} */\nfn f() {{}}\n'}, {}), line
    for line in ('TcpStream::connect_timeout(&addr, timeout)', 'TcpStream::connect(addr)',
                 'CreateFileW(PCWSTR(path.as_ptr()), 0, share, None, OPEN_EXISTING, flags, None)'):
        for crate in DEVICE_CRATES:  # a device where devices are spoken to...
            assert check_opens({crate + 'src/y.rs': f'fn f() {{ {line} }}\n'}, {}), (crate, line)
        for other in ('app/src/foxglove/live_feed.rs', 'crates/plugin-host/src/pipe.rs'):  # ...no device elsewhere
            assert not check_opens({other: f'fn f() {{ {line} }}\n'}, {}), (other, line)
    opened = 'fn f() { guard()?; HidApi::new() }\n'
    assert not check_opens({f: opened}, {f: ('guard()?', 'why')})
    assert not check_opens({f: opened}, {f: (None, 'why')})
    assert 'no longer calls' in check_opens({f: 'fn f() { HidApi::new() }\n'}, {f: ('guard()?', 'why')})[0]
    assert 'no longer calls' in check_opens({f: '// guard()?\nfn f() { HidApi::new() }\n'}, {f: ('guard()?', 'why')})[0]
    assert 'take it off' in check_opens({f: 'fn f() {}\n'}, {f: ('guard()?', 'why')})[0]
    assert 'take it off' in check_opens({}, {f: (None, 'why')})[0]

    env = types.SimpleNamespace(OPT_IN={'real_x': 'FOXGLOVE_LAB_REAL_X'}, DROPPED={'FOXGLOVE_WIDE': ''},
                                DROPPED_PREFIX='HIDEOUT_', SET=('FOXGLOVE_CONFIG_DIR',), PASSES={'FOXGLOVE_TRACE': ''})
    src = ('fn f() { var("FOXGLOVE_LAB_REAL_X"); var("FOXGLOVE_WIDE"); var("HIDEOUT_ANY"); '
           'var("FOXGLOVE_CONFIG_DIR"); var("FOXGLOVE_TRACE"); }\n')
    assert not check_names({f: src}, env), check_names({f: src}, env)
    new = check_names({f: src + 'fn g() { var_os("FOXGLOVE_NEW_SWITCH"); }\n'}, env)
    assert len(new) == 1 and new[0].startswith('FOXGLOVE_NEW_SWITCH: read'), new
    assert not check_names({f: src + '// var("FOXGLOVE_IN_A_COMMENT")\n'}, env)
    stale = check_names({f: src.replace('var("FOXGLOVE_TRACE"); ', '')}, env)
    assert len(stale) == 1 and 'in PASSES' in stale[0], stale
    env.PASSES['FOXGLOVE_WIDE'] = ''
    assert any('in both DROPPED and PASSES' in p for p in check_names({f: src}, env))

    at = 'a/lab_scale.rs'
    sites = {at: ('FOXGLOVE_X_SCALE', 'lab-hooks')}
    gate = '#[cfg(feature = "lab-hooks")]\n'
    good = (gate + 'pub const S: &str = "FOXGLOVE_X_SCALE";\n\n/// Words.\n' + gate
            + 'pub fn start(c: &C) {\n    c.set_zoom_factor(1.5);\n}\n')
    toml = '[features]\ndefault = []\nlab-hooks = []\n'
    assert not check_scale({at: good}, toml, sites), check_scale({at: good}, toml, sites)
    assert not check_scale({at: good.replace('\n', '\r\n')}, toml, sites)
    for bad in (good.replace(gate + 'pub fn', 'pub fn'),
                good.replace(gate + 'pub fn', '#[cfg(not(feature = "lab-hooks"))]\npub fn'),
                good.replace(gate + 'pub const', 'pub const'),
                good.replace(gate + 'pub fn', gate + '\npub fn')):
        assert check_scale({at: bad}, toml, sites), bad
    assert check_scale({at: good, 'a/other.rs': 'fn f(c: &C) { c.set_zoom_factor(2.0) }\n'}, toml, sites)
    assert check_scale({at: good}, '[features]\ndefault = ["lab-hooks"]\n', sites)
    assert check_scale({}, toml, sites)
    print('check_lab_reach: self-test ok')


def main(argv):
    if '--self-test' in argv:
        self_test()
        return 0
    files = rust_files()
    app_toml = (Path(__file__).resolve().parent.parent / 'app' / 'Cargo.toml').read_text(encoding='utf-8')
    problems = check_opens(files) + check_names(files) + check_scale(files, app_toml)
    for p in problems:
        print(p)
    if problems:
        print(f'check_lab_reach: {len(problems)} problem(s)')
        return 1
    print(f'check_lab_reach: ok ({len(files)} files, {len(GUARDED)} with device opens, {len(names(files))} switch names)')
    return 0


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
