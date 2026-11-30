---
name: preview-release
description: Publish an in-between (preview) release of ArchiCraft on GitHub — a macOS DMG, a Linux tarball, a Linux Flatpak bundle and a Windows zip of one pushed commit, as a pre-release — by starting .github/workflows/preview-release.yml and reporting the release link. Use when the user asks for a preview, in-between, test or nightly-style build or release, for installers or executables of the current state for testers, or invokes /preview-release.
argument-hint: "[branch or commit] [notes for testers]"
---

# Publishing a preview release

`.github/workflows/preview-release.yml` builds the commit at the tip of a branch on macOS
(Apple silicon), Linux and Windows (x86_64) and publishes the four packages (a DMG, a tarball,
a Flatpak bundle and a zip) with `SHA256SUMS.txt` as a GitHub pre-release tagged
`preview-<version>-<yyyymmdd>-<sha7>`. It is never marked as the latest release and starts none
of the `v*` release workflows. The Linux and Windows packages take their icon from
`ArchiCraft_Logo.png` in the repository root, the macOS one from the Icon Composer document
`packaging/macos/AppIcon.icon`. The repository is public: a preview is visible to everyone, so
start one only when the user asked for it.

Arguments (`$ARGUMENTS`): optionally a branch (default `main`), then optionally the notes for
testers. Do not invent notes: GitHub lists the merged pull requests since the previous preview
on its own.

## Steps

1. **The commit.** `git fetch --quiet origin` and resolve the branch on the remote:
   `git rev-parse origin/<branch>`. The workflow builds the remote tip, never local work. When
   the user means the branch of this worktree and it has commits that are not pushed
   (`git log origin/<branch>..HEAD`), say so and stop: pushing is the user's call (CLAUDE.md,
   conservative profile).
2. **CI on that commit.**
   `gh run list --workflow ci.yml --commit <sha> --limit 1 --json status,conclusion,url`.
   - `completed` / `success`: go on.
   - still running: say so with the run's link, watch it in the background
     (`gh run watch <id> --exit-status`) and go on when it passes.
   - failed or no run: stop and report it. Only when the user says to publish it anyway, add
     `-f allow_untested=true` below; the release then carries a CI warning in its run.
3. **Start the workflow.** GitHub starts it only once the workflow file is on `main`; a run
   uses the chosen branch's copy of it:

   ```bash
   gh workflow run preview-release.yml --ref <branch> -f notes="<notes or empty>"
   ```

4. **Find the run.** `gh run list --workflow preview-release.yml --event workflow_dispatch
   --limit 3 --json databaseId,headSha,status,url,createdAt` and take the newest run whose
   `headSha` is the commit of step 1 (it can take a few seconds to appear; list again).
   Tell the user in one line: the commit, the run's link, and that it takes about 20 to 40
   minutes (a cold release build; macOS runners can be slow to start).
5. **Wait without polling.** Run `gh run watch <id> --exit-status >/dev/null` with
   `run_in_background` and end the turn; you are notified when it exits.
6. **Report.**
   - Success: `gh release view preview-<id> --json url,assets --jq '.url, .assets[].name'`,
     and give the user the release link and the package names in two or three lines.
   - Failure: `gh run view <id> --log-failed | tail -n 80`, name the failed job and the error
     in a few lines. A failure in `Name and CI status` is usually a preview of the same commit
     from today or a CI run that did not pass; one in `Package (…)` is a build or packaging
     error of that package (`scripts/package-macos.sh`, `scripts/package-linux.sh`,
     `scripts/package-flatpak.sh`, `scripts/package-windows.sh`). Propose the fix; do not
     retry blindly. Two kinds of failure are outages, not errors:
     - A leg cancelled with the annotation "The job was not acquired by Runner of type hosted
       even after multiple attempts" got no runner. It is mostly `Package (macOS)`: GitHub's
       macOS arm64 runners run short at times.
     - `Package (Linux Flatpak)` failing in its install step although
       `scripts/ci-apt-install.sh` fell back to its mirror outside Canonical's DNS (the log
       shows "Temporary failure resolving" or time-outs on both), or in its build when Flathub,
       where it fetches the freedesktop runtime and SDK, is unreachable. Check
       https://status.canonical.com and the open issues of `actions/runner-images`.

     For either, tell the user what was down, and once it is back re-run the failed jobs with
     `gh run rerun <id> --failed`: the legs run independently, so the packages already built
     stay in the run, and the publish job runs again with the re-run legs.

     **No macOS runner: publish with a local DMG.** When `Package (macOS)` got no runner, or
     still waits for one long after the other legs finished, and the other three legs passed,
     the preview need not wait for GitHub's capacity to come back. Ask the user once: wait and
     re-run the failed jobs later, or publish now with a DMG built on this Mac. On "now", in a
     clean checkout of the run's commit on a Mac with Apple silicon and Xcode 26 or newer
     (`git worktree add --detach <scratch dir> <sha>`, then run it there):

     ```bash
     scripts/publish-preview-with-local-dmg.sh <id> "<the notes the run was started with>"
     ```

     It downloads the run's Linux, Flatpak and Windows packages, cancels the run if it is
     still going (so its macOS leg cannot publish later), builds the DMG with
     `scripts/package-macos.sh`, writes `SHA256SUMS.txt` and creates the pre-release under the
     run's tag with the workflow's notes plus a line saying where the DMG came from. Pass the
     run's notes again: a run's record does not keep its inputs. It refuses, before cancelling
     or building anything, a checkout at another commit or with changes, a leg other than
     macOS that did not pass, a macOS leg that passed (re-run the failed jobs instead), a
     try-run started with `-f publish=false` (it checked neither CI nor the release: start a
     real preview instead) and a release that exists. Report the release link it prints last, then remove the worktree.

## Trying a change to the workflow

A real run publishes a pre-release, so a change to the workflow or the packaging scripts is
tried with `publish` off before a preview needs it:

```bash
gh workflow run preview-release.yml --ref <branch> -f publish=false
```

That run uses the branch's copy of the workflow and builds the four packages as artifacts of
the run, with no tag, no release and no check of the commit's CI. Its concurrency group is
per branch, so it neither holds up a preview nor cancels one waiting.

## Cleaning up

`gh release list --limit 50 | grep preview-` lists the previews. Delete one only when the user
asks for that release by name or says to remove old previews, and confirm the list first:
`gh release delete <tag> --cleanup-tag --yes` removes the release and its tag for good.
