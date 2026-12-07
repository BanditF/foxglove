"""The lab's permission list (#1449): what the lab scripts ask Foxglove's pipe for and what a lab
build gives them in a lab run are one list. Reads sources only: nothing is started or connected.

- `labkit.LAB_PERMISSIONS` is `LAB_PERMISSIONS` in `app/src/foxglove/pipe_run.rs`, in its order.
- Every permission a lab script names is in that list, reads freely, or is asked only to be refused
  (`labkit.LAB_REFUSED`).
- Every entry of the list is asked for by a lab script, or by a tool a script runs.
- What the lab tool (`foxglove-lab`) asks for is inside the list.

The `hideout_*.py` scripts are left out: they talk to the Hideout hub, not to this pipe.

    python -m unittest discover -s scripts -p test_lab_permissions.py
"""
import ast
import os
import re
import sys
import unittest
from pathlib import Path

SCRIPTS = Path(__file__).resolve().parent
REPO = SCRIPTS.parent
LAB = SCRIPTS / 'lab'
sys.path.insert(0, str(LAB))
os.environ.setdefault('APPDATA', str(Path.home()))  # labkit reads it at import (CI is Linux)
import labkit  # noqa: E402

LISTS = ('LAB_PERMISSIONS', 'LAB_REFUSED')  # labkit's own definitions ask for nothing


def read(path):
    return (REPO / path).read_text(encoding='utf-8')


def rust_list(path, name):
    """The strings of `const <name>: &[&str] = &[...];` in a Rust source."""
    found = re.search(rf'const {name}: &\[&str\] = &\[(.*?)\];', read(path), re.S)
    if not found:
        raise AssertionError(f'no {name} list in {path}')
    return re.findall(r'"([^"]*)"', found[1])


def permission_spellings():
    """(whole permission names, prefixes of the ones that carry a pattern), as the contract writes
    them."""
    source = read('crates/hideout-contract/src/permission.rs')
    body = source[source.index('impl From<Permission> for String'):]
    body = body[:body.index('\n}\n')]
    names = set(re.findall(r'=> "([a-z0-9._]+)"\.into\(\)', body))
    prefixes = tuple(re.findall(r'format!\(\s*"([a-z.]+:)', body))
    return names, prefixes


def reads_freely(permission):
    """A fact pattern an outside tool reads without asking (`tool_free_fact`). The one other free
    permission of this pipe, `devices.read`, is in the lab's list by name."""
    if not permission.startswith('facts.read:'):
        return False
    pattern = permission[len('facts.read:'):]
    for entry in rust_list('crates/hideout-contract/src/permission.rs', 'TOOL_FREE_FACTS'):
        if '<id>' in entry:
            before, after = entry.split('<id>')
            middle = pattern[len(before):len(pattern) - len(after)]
            if pattern.startswith(before) and pattern.endswith(after) and middle and '*' not in middle:
                return True
        elif entry.endswith('*'):
            if pattern.startswith(entry[:-1]):
                return True
        elif pattern == entry:
            return True
    return False


def scripts():
    """{file name: syntax tree} of the lab scripts that can ask this pipe for something."""
    return {f.name: ast.parse(f.read_text(encoding='utf-8')) for f in sorted(LAB.glob('*.py'))
            if not f.name.startswith(('test_', 'hideout_'))}


def nodes(tree):
    """Every node of a script, but for labkit's definitions of the two lists."""
    for statement in tree.body:
        if isinstance(statement, ast.Assign) and any(getattr(t, 'id', None) in LISTS for t in statement.targets):
            continue
        yield from ast.walk(statement)


def named_permissions():
    """{permission: the scripts that write it out}."""
    names, prefixes = permission_spellings()
    found = {}
    for script, tree in scripts().items():
        built = {id(part) for n in nodes(tree) if isinstance(n, ast.JoinedStr) for part in n.values}
        for n in nodes(tree):
            if isinstance(n, ast.Constant) and isinstance(n.value, str) and id(n) not in built \
                    and (n.value in names or n.value.startswith(prefixes)):
                found.setdefault(n.value, set()).add(script)
    return found


def calls(tree, name):
    return [n for n in nodes(tree)
            if isinstance(n, ast.Call) and name in (getattr(n.func, 'id', None), getattr(n.func, 'attr', None))]


def command_line_fact_readers():
    """The scripts that run `foxglove-cli facts <pattern>` against the test app."""
    return {script for script, tree in scripts().items() for n in nodes(tree)
            if isinstance(n, ast.List) and len(n.elts) > 1 and getattr(n.elts[1], 'value', None) == 'facts'}


class OneList(unittest.TestCase):
    def test_the_scripts_and_the_app_hold_the_same_list(self):
        self.assertEqual(list(labkit.LAB_PERMISSIONS),
                         rust_list('app/src/foxglove/pipe_run.rs', 'LAB_PERMISSIONS'))
        self.assertEqual(len(labkit.LAB_PERMISSIONS), len(set(labkit.LAB_PERMISSIONS)))

    def test_every_entry_is_a_permission_and_none_is_one_asked_to_be_refused(self):
        names, prefixes = permission_spellings()
        for permission in (*labkit.LAB_PERMISSIONS, *labkit.LAB_REFUSED):
            self.assertTrue(permission in names or permission.startswith(prefixes), permission)
        self.assertEqual(labkit.LAB_REFUSED, ('secrets',))
        self.assertFalse(set(labkit.LAB_REFUSED) & set(labkit.LAB_PERMISSIONS))


class WhatTheScriptsAsk(unittest.TestCase):
    def test_the_scan_sees_the_scripts(self):
        asked = named_permissions()
        self.assertIn('api_tools.py', asked['secrets'])
        self.assertTrue(reads_freely('facts.read:keyboard.connected'))
        self.assertTrue(reads_freely('facts.read:module.foxglove.state'))
        self.assertFalse(reads_freely('facts.read:module.*.state'))
        self.assertFalse(reads_freely('facts.read:*'))
        self.assertFalse(reads_freely('lighting.write'))

    def test_everything_a_script_names_is_listed_free_or_asked_to_be_refused(self):
        for permission, by in named_permissions().items():
            self.assertTrue(permission in labkit.LAB_PERMISSIONS or permission in labkit.LAB_REFUSED
                            or reads_freely(permission),
                            f'{permission} (asked in {", ".join(sorted(by))}) is not in LAB_PERMISSIONS')

    def test_a_permission_built_at_run_time_is_only_the_fact_wait_and_its_keys_are_covered(self):
        _, prefixes = permission_spellings()
        built, keys = [], []
        for script, tree in scripts().items():
            wait = {id(n) for f in nodes(tree) if isinstance(f, ast.FunctionDef) and f.name == 'wait_fact'
                    for n in ast.walk(f)}
            for n in nodes(tree):
                if isinstance(n, ast.JoinedStr) and str(getattr(n.values[0], 'value', '')).startswith(prefixes):
                    built.append((script, 'wait_fact' if id(n) in wait else f'line {n.lineno}'))
            for call in calls(tree, 'wait_fact'):
                self.assertIsInstance(call.args[1], ast.Constant, f'{script}: write the fact key out')
                keys.append(call.args[1].value)
        self.assertEqual(built, [('labkit.py', 'wait_fact')])
        self.assertTrue(keys)
        for key in keys:
            permission = f'facts.read:{key}'
            self.assertTrue(permission in labkit.LAB_PERMISSIONS or reads_freely(permission), permission)

    def test_every_entry_is_asked_for(self):
        asked = set(named_permissions())
        # foxglove-cli asks for every fact when a script reads facts through it.
        cli = read('crates/foxglove-cli/src/main.rs')
        self.assertTrue(command_line_fact_readers())
        self.assertRegex(cli, r'"permissions": \[[^\]]*"facts\.read:\*"')
        asked.add('facts.read:*')
        self.assertEqual([p for p in labkit.LAB_PERMISSIONS if p not in asked], [])

    def test_the_lab_tool_asks_for_nothing_outside_the_list(self):
        # What each call asks for is in `permissions` of the lab's wire (#1736).
        wire = read('crates/foxglove-lab/src/app_api/wire.rs')
        body = wire[wire.index('pub fn permissions('):]
        body = body[:body.index('\n}')]
        lists = re.findall(r'&\[([^\]]*)\]', body)
        self.assertTrue(lists)
        for found in lists:
            asks = re.findall(r'"([^"]*)"', found)
            self.assertTrue(asks)
            self.assertEqual([p for p in asks if p not in labkit.LAB_PERMISSIONS], [])

    def test_the_scripts_left_out_do_not_ask_this_pipe(self):
        left_out = sorted(LAB.glob('hideout_*.py'))
        for path in left_out:
            tree = ast.parse(path.read_text(encoding='utf-8'))
            imported = {a.name for n in ast.walk(tree) if isinstance(n, ast.ImportFrom) and n.module == 'labkit'
                        for a in n.names}
            used = {n.attr for n in ast.walk(tree)
                    if isinstance(n, ast.Attribute) and getattr(n.value, 'id', None) == 'labkit'}
            self.assertFalse((imported | used) & {'Api', 'connect', 'wait_fact', '*'}, path.name)


if __name__ == '__main__':
    unittest.main()
