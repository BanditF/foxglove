"""The firmware workflows pull the ZMK build container from our ghcr mirror by digest (#2001), and
the mirror workflow must carry the same digests. No workflow sits on docker.io again.

    python -m unittest discover -s scripts -p test_workflow_image_pins.py
"""
import re
import unittest
from pathlib import Path

WF = Path(__file__).resolve().parent.parent / '.github' / 'workflows'
GHCR = re.compile(r'image:\s*ghcr\.io/banditf/zmk-build-arm@(sha256:[0-9a-f]{64})')


def text(name):
    return (WF / name).read_text(encoding='utf-8')


class ImagePins(unittest.TestCase):
    def test_no_workflow_pulls_from_docker_hub(self):
        for f in sorted(WF.glob('*.yml')):
            body = f.read_text(encoding='utf-8')
            if f.name == 'mirror-build-image.yml':
                continue  # the one place that reads from Docker Hub, on purpose
            self.assertNotRegex(body, r'(?m)^\s*image:\s*(docker\.io/)?zmkfirmware/', f.name)
            self.assertNotRegex(body, r'(?m)^[^#\n]*(docker pull|image:)[^#\n]*docker\.io/', f.name)

    def test_pins_match_mirror(self):
        mirror = dict(re.findall(r'^\s+(\S+) (sha256:[0-9a-f]{64})$', text('mirror-build-image.yml'), re.M))
        self.assertEqual(set(mirror), {'3.5', 'stable'})
        self.assertEqual(GHCR.findall(text('zmk-sim.yml'))[0], mirror['3.5'])
        self.assertEqual(GHCR.findall(text('zmk-build-user-config.yml'))[0], mirror['stable'])

    def test_image_check_digest_matches_container_digest(self):
        for name in ('zmk-sim.yml', 'zmk-build-user-config.yml'):
            body = text(name)
            digests = set(re.findall(r'zmk-build-arm@(sha256:[0-9a-f]{64})', body))
            self.assertEqual(len(digests), 1, name)
            self.assertIn('image-check', body)

    def test_mirror_uses_no_latest_and_only_the_run_token(self):
        body = text('mirror-build-image.yml')
        self.assertNotIn(':latest', body)
        self.assertEqual(set(re.findall(r'secrets\.(\w+)', body)), {'GITHUB_TOKEN'})

    def test_callers_use_the_local_copy(self):
        for name in ('build.yml', 'build-toucan2.yml'):
            self.assertIn('uses: ./.github/workflows/zmk-build-user-config.yml', text(name))


if __name__ == '__main__':
    unittest.main()
