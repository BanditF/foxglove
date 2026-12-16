# CI build image (ghcr mirror)

The firmware builds (`build.yml`, `build-toucan2.yml`) and the ZMK simulator (`zmk-sim.yml`) run
inside ZMK's `zmk-build-arm` container. Docker Hub limits anonymous pulls, and GitHub's shared
runners hit that limit (HTTP 429, #2001). So the container comes from a copy we keep on
`ghcr.io/banditf/zmk-build-arm`, pinned by digest. No secret is involved: the copy is made with the
run's own `GITHUB_TOKEN`, and pulls are anonymous.

| Use | Docker Hub source | Digest |
| --- | --- | --- |
| `zmk-sim.yml` | `zmkfirmware/zmk-build-arm:3.5` | `sha256:0979a8de...5cde` |
| `zmk-build-user-config.yml` (used by `build.yml` and `build-toucan2.yml`) | `zmkfirmware/zmk-build-arm:stable` | `sha256:edb1c953...afc5` |

`zmk-build-user-config.yml` is a vendored copy of ZMK v0.3.0's reusable `build-user-config.yml`
(MIT), because the upstream one hard-codes the Docker Hub image and cannot be overridden. It differs
only in the image, an `image-check` job, and a `contents: read` permission.

## One-time setup (the owner, in the GitHub UI)

A package a workflow creates is **private**, and a workflow cannot make it public. After the first
mirror run:

1. Actions > **Mirror build image** > Run workflow (on `main`). It copies both digests.
2. Open `https://github.com/users/BanditF/packages/container/zmk-build-arm/settings`.
3. Package settings > Danger Zone > **Change visibility > Public**. Confirm by typing the package name.
4. Same page, "Manage Actions access": add `BanditF/foxglove` with the Write role (only needed if a
   later mirror run is refused with permission_denied).

Until step 3 is done, the builds fail on purpose in the `image-check` job with the message "Build
image not available" and these steps, not with a registry error.

## Manual re-run

- Failed build: Actions > the run > Re-run failed jobs. If `image-check` is the failure, do the setup above.
- Mirror: Actions > Mirror build image > Run workflow. It also runs weekly and does nothing when both
  digests are already present. The copy retries Docker Hub with backoff.

## Updating the image

Look up the new digest of the Docker Hub tag, then change it in three places in one PR: `PINS` in
`mirror-build-image.yml`, the `image:` and `IMAGE:` in the matching workflow. `scripts/test_workflow_image_pins.py`
fails if they differ or if a workflow pulls from `docker.io` again. Run the mirror before the PR
merges, or its builds fail at `image-check`.
