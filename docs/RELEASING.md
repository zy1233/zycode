# How to release zycode

This page gives the steps of a release of the repository: the Python packages on PyPI, the crates on
crates.io, and the GitHub Release (zypi, `zycode-daemon`, `pi-rust`, the agent archives and bundles,
and the desktop apps). The VS Code extension has its own page, `vscode/RELEASING.md`; step 4 below
starts it.

The flow changed on 2026-12-14 (after 1.6.0). For 1.6.0, the time from the tag to the extension on
the Marketplace was 2 hours 47 minutes; the measurements are in the pull request of the change.

## 1. One release pull request

Put all of these in one pull request:

- the versions of the release (the Python packages, the crates, the desktop app);
- the `CHANGELOG.md` section of the version;
- the README files, `docs/` and `web/` that name the new version;
- for a new extension: the `version` in `vscode/package.json` and its `vscode/CHANGELOG.md`
  entry. Do not run `npm run pin-agent`: the archives of the new agent are not there yet, and step 4
  pins them.

Before 1.7.0 the README, site and extension changes were a second pull request after the tag, and
its CI took about 40 minutes.

Wait for the checks of the pull request, then squash-merge it. Do not push other commits to `main`
before the tag if you can: the Release workflow skips the Python tests and the desktop tests only
when a successful run of `ci.yml` and of `desktop-app.yml` tested the same git tree (step 2).

**Risk:** README and the site show the new version from the merge, and the release files come about
40 minutes after the tag. Push the tag soon after the merge.

## 2. Push the tag

```bash
git checkout main && git pull
git tag -a v1.7.0 -m "zycode 1.7.0"
git push origin v1.7.0
```

The Release workflow (`release.yml`) then does this:

1. `plan`: reads the version, and asks the GitHub API for a successful `pull_request` or `push`
   run of `ci.yml` and of `desktop-app.yml` on the same git tree
   (`scripts/release_tested_tree.py`). The squash merge of an up-to-date branch has the tree of the
   last commit of the pull request.
2. At the same time: the Python tests (skipped when `ci.yml` passed on the tree), the Python
   packages, four zypi builds, five `zycode-daemon`/`pi-rust` builds, the crates dry run, and the
   agent archives (`agent-binaries.yml`, called with `build_only`). The zypi builds restore the
   compiled dependencies that `tui-release-cache.yml` keeps on `main`.
3. The desktop apps (`desktop-app.yml`, called with the agent archives of this run; the tests are
   skipped when `desktop-app.yml` passed on the tree).
   When `apps/zycode-app/nsh.json` has an `"updater"`, each build also packs its app as an update
   archive, and the job `update-manifest` signs `latest.json` with the secret `NSH_UPDATER_KEY`
   and checks it (`packaging/desktop/check_update_manifest.py`). Without the secret the release
   has no update (a warning); a failure of that job does not stop the installers. See
   `docs/specs/2026-12-15-desktop-app-auto-update.md`.
4. PyPI, the GitHub Release, crates.io, then `attach-agent` (the agent archives and the bundles,
   `packaging/agent/attach_release.sh`) and `attach-desktop` (the desktop apps and the R2 copy,
   `packaging/desktop/attach_release.sh`; with a signed update, also the update archives and
   `latest.json` on the release and under `desktop/update/` on R2, `latest.json` last).

## 3. If a part fails

- A failed build stops PyPI and the GitHub Release; nothing is published. Fix it on `main` and push
  a new tag (a version that PyPI has not seen).
- `attach-agent` or `attach-desktop` failed after the release exists: re-run the failed job. If the
  run is too old, run `agent-binaries.yml` (Actions > "Agent binaries" > Run workflow, `tag`) or
  `desktop-app.yml` (`tag`, `ref`, `version`) by hand. Both attach to the existing release.
- crates.io: re-run `publish-crates`; it continues where it stopped.

## 4. The VS Code extension

When the release has the agent archives (job `attach-agent`), run Actions > "VS Code extension" >
Run workflow on `main` with `publish` ticked and `agent_tag` = the tag (for example `v1.7.0`). The
job `package` pins the agent of that release before it packages, so no pull request is needed for
the pin. The pin in the repository (`vscode/agent-assets.json`, `zycodeAgentVersion`) stays at the
older agent until a later pull request runs `npm run pin-agent`; that is optional. The rest is in
`vscode/RELEASING.md`.

## 5. After the release

Check the release page (all assets), PyPI, crates.io, and the extension pages. Write what was not
checked in the release notes of the next version, as before.
