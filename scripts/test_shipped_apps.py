"""Apps shipped beside hideout.exe (scripts/ops/shipped-apps.json, A3 S6): each one's crate is a
licence root of check_hub_deps.py (MIT, clean-room, the same rule as the hub), its manifest is in
the repo and names the program as run[0]. Reads files only."""
import json
import re
import unittest
from pathlib import Path

import check_hub_deps as hd

REPO = Path(__file__).resolve().parent.parent
SHIPPED = REPO / 'scripts' / 'ops' / 'shipped-apps.json'


def apps():
    return json.loads(SHIPPED.read_text(encoding='utf-8'))['apps']


class ShippedApps(unittest.TestCase):
    def test_every_shipped_app_is_a_licence_root(self):
        self.assertTrue(apps())
        for app in apps():
            with self.subTest(app=app['id']):
                ws = app.get('workspace')
                roots = hd.OTHER_WORKSPACES.get(ws, ()) if ws and ws != 'Cargo.toml' else hd.ROOTS
                self.assertIn(app['crate'], roots, f"{app['crate']} must be a root in check_hub_deps.py")

    def test_every_manifest_runs_the_named_program(self):
        for app in apps():
            with self.subTest(app=app['id']):
                text = (REPO / app['manifest']).read_text(encoding='utf-8')
                self.assertRegex(text, r'(?m)^id = "' + re.escape(app['id']) + '"$')
                self.assertRegex(text, r'(?m)^run = \["' + re.escape(app['program']) + r'"\]$')
                self.assertRegex(app['folder'], r'^[a-z][a-z0-9-]*$')
                self.assertTrue(app['mark'].startswith('hideout-app: '))

    def test_folders_and_ids_are_unique(self):
        self.assertEqual(len({a['folder'] for a in apps()}), len(apps()))
        self.assertEqual(len({a['id'] for a in apps()}), len(apps()))


if __name__ == '__main__':
    unittest.main()
