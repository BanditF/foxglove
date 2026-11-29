"""we_trace.py (#1120): sender counting over a fake WE runner and fake pipe; no GUI, no real WE. Run from scripts/lab: python -m unittest test_we_trace -v

The cases that run Arete's own code, which is outside this repo, are skipped unless FOXGLOVE_LAB_REAL_ARETE=1.
scripts/check.ps1 clears every FOXGLOVE_LAB_REAL_* switch, so the gate never runs them.
"""
import contextlib
import io
import os
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

LAB = Path(__file__).resolve().parent
sys.path.insert(0, str(LAB))
import we_trace as w  # noqa: E402

ARETE_SRC = Path(r'C:\src\arete\src')
REAL_ARETE = 'FOXGLOVE_LAB_REAL_ARETE'
EXE = 'C:/we/wallpaper64.exe'


def arete_skip(env, src=ARETE_SRC):
    """Why Arete's own code is not run, or None. Without the switch `src` is not even looked at."""
    if env.get(REAL_ARETE) != '1':
        return f"runs Arete's own code from outside this repo; set {REAL_ARETE}=1 to run it"
    if not (src / 'arete' / 'claim.py').exists():
        return 'Arete checkout not present'
    return None


ARETE_SKIP = arete_skip(os.environ)


class Counting(unittest.TestCase):
    def test_one_sender_passes(self):
        t = w.Trace()
        r = w.FakeRunner(t).as_sender('foxglove')
        r(EXE, '-control', 'pause')
        r(EXE, '-control', 'play')
        ok, text = w.report(t.records)
        self.assertTrue(ok)
        self.assertIn('foxglove', text)

    def test_two_senders_fail(self):
        t = w.Trace()
        rr = w.FakeRunner(t)
        rr.as_sender('foxglove')(EXE, '-control', 'applyProperties')
        rr.as_sender('arete')(EXE, '-control', 'pause')
        ok, _ = w.report(t.records)
        self.assertFalse(ok)
        self.assertEqual(set(w.senders(t.records)), {'foxglove', 'arete'})

    def test_pipe_clients_are_not_senders(self):
        t = w.Trace()
        fox = w.FakeRunner(t).as_sender('foxglove')
        w.FakePipe(t, lambda m, p: fox(EXE, '-control', 'pause')).call('arete', 'wallpaper-engine.pause')
        self.assertEqual(set(w.senders(t.records)), {'foxglove'})

    def test_via_hub_shape_one_sender_and_a_dead_caller_resumes(self):
        t = w.scenario(None, True)
        self.assertEqual(set(w.senders(t.records)), {'foxglove'})
        self.assertEqual(w.senders(t.records)['foxglove'], ['applyProperties', 'pause', 'play', 'pause', 'play'])
        pauses = [r for r in t.records if r['kind'] == 'pipe' and r['args'][0] == 'wallpaper-engine.pause']
        self.assertTrue(all(r['args'][1].get('reason') for r in pauses))
        self.assertEqual(t.provider.live, {})

    def test_fake_provider_keeps_callers_apart(self):
        sent = []
        p = w.FakeProvider(sent.append)
        a = p('wallpaper-engine.pause', {'reason': 'a'}, 'a')['lease']
        b = p('wallpaper-engine.pause', {'reason': 'b'}, 'b')['lease']
        self.assertEqual(p('wallpaper-engine.release', {'lease': a}, 'b')['error']['data']['id'], 'lease.unknown')
        self.assertEqual(p('wallpaper-engine.release', {'lease': a}, 'a'), {'played': False, 'why': 'held'})
        p.disconnect('b')
        self.assertEqual(sent, ['pause', 'play'])
        self.assertNotEqual(a, b)

    def test_other_exes_and_non_control_ignored(self):
        t = w.Trace()
        t.add('x', 'exe', ['C:/other/notepad.exe', '-control', 'pause'])
        t.add('y', 'exe', [EXE, '--version'])
        self.assertEqual(w.senders(t.records), {})

    def test_jsonl_roundtrip_and_cli(self):
        with tempfile.TemporaryDirectory() as d:
            p = Path(d) / 't.jsonl'
            t = w.Trace(str(p))
            w.FakeRunner(t).as_sender('foxglove')(EXE, '-control', 'pause')
            self.assertEqual(len(w.load(p)), 1)
            with contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(w.main(['analyze', str(p)]), 0)
                self.assertEqual(w.main(['analyze', str(p), '--expect-senders', '2']), 1)


class AreteOptIn(unittest.TestCase):
    def test_outside_code_needs_the_switch(self):
        src = mock.MagicMock()
        for env in ({}, {REAL_ARETE: ''}, {REAL_ARETE: '0'}, {REAL_ARETE: 'yes'}):
            self.assertIn(f'set {REAL_ARETE}=1', arete_skip(env, src))
        self.assertEqual(src.mock_calls, [])

    def test_with_the_switch_the_checkout_must_be_there(self):
        with tempfile.TemporaryDirectory() as d:
            self.assertEqual(arete_skip({REAL_ARETE: '1'}, Path(d)), 'Arete checkout not present')
            (Path(d) / 'arete').mkdir()
            (Path(d) / 'arete' / 'claim.py').write_bytes(b'')
            self.assertIsNone(arete_skip({REAL_ARETE: '1'}, Path(d)))


@unittest.skipIf(ARETE_SKIP is not None, ARETE_SKIP or '')
class RealAreteCode(unittest.TestCase):
    def test_today_both_apps_send(self):
        t = w.scenario(ARETE_SRC, False)
        self.assertEqual(set(w.senders(t.records)), {'foxglove', 'arete'})  # the #1120 gap: reported, not fixed

    def test_target_shape_via_hub_is_one_sender(self):
        t = w.scenario(ARETE_SRC, True)
        self.assertEqual(set(w.senders(t.records)), {'foxglove'})


if __name__ == '__main__':
    unittest.main()
