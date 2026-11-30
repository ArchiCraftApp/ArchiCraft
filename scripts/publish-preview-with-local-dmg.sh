#!/usr/bin/env bash
# Publishes a preview whose Package (macOS) leg got no runner, with a DMG built on this Mac.
# Usage: scripts/publish-preview-with-local-dmg.sh <run id> [notes for testers]
#
# .github/workflows/preview-release.yml publishes only when all four legs passed. When GitHub's
# macOS arm64 runners have no capacity ("The job was not acquired by Runner of type hosted"),
# the other three packages are built but nothing is published. This script does what the
# release job would have done, with the DMG from scripts/package-macos.sh on this Mac:
#   1. checks that the run is a Preview release run whose legs other than macOS passed and whose
#      macOS leg did not, that it was started to publish (its prepare job's log shows the input
#      PUBLISH: true; a try-run with -f publish=false checked neither CI nor the release), that
#      this checkout is at the run's commit without changes (the DMG's Info.plist names the
#      commit with `git describe --dirty`) and this is a Mac with Apple silicon;
#   2. downloads the Linux, Flatpak and Windows packages of the run and takes the preview's id
#      and tag from their names; refuses when the release exists already;
#   3. cancels the run if it is still going, so its macOS leg cannot publish later;
#   4. builds the DMG and names it ArchiCraft-<id>-macos-arm64.dmg, writes SHA256SUMS.txt;
#   5. writes the workflow's release notes (its heredoc, read from the workflow file of this
#      checkout) with one line naming where the DMG came from, and creates the pre-release as
#      the workflow does.
# The run's notes input is not readable from its record: pass the same notes again.
# Files go to target/preview/<id>/. Tested by scripts/tests/test_publish_preview_local_dmg.sh.
# The repository is public: run it only when a preview was asked for (.claude/skills/preview-release).
set -euo pipefail
cd "$(dirname "$0")/.."

if [ $# -lt 1 ] || [ $# -gt 2 ] || [ -z "$1" ]; then
    echo "Usage: scripts/publish-preview-with-local-dmg.sh <run id> [notes for testers]" >&2
    exit 64
fi
run="$1"
notes="${2:-}"
workflow=.github/workflows/preview-release.yml

die() {
    echo "publish-preview-with-local-dmg: $*" >&2
    exit 1
}

if [ "$(uname -s)" != Darwin ] || [ "$(uname -m)" != arm64 ]; then
    die "needs a Mac with Apple silicon (the preview's DMG is macos-arm64), this is $(uname -s) $(uname -m)"
fi

# The run: its commit, branch, state, link and prepare job, then one line per job that stops the
# publish. Jobs not created yet (the release job waits for the legs) are simply absent.
run_json="$(gh run view "$run" --json headSha,headBranch,status,url,workflowName,jobs)"
facts="$(printf '%s' "$run_json" | python3 -c '
import json, sys
run = json.load(sys.stdin)
print(run["headSha"])
print(run["headBranch"])
print(run["status"])
print(run["url"])
print(run["workflowName"])
print(next((job["databaseId"] for job in run["jobs"] if job["name"] == "Name and CI status"), ""))
for job in run["jobs"]:
    state = "%s/%s" % (job["status"], job["conclusion"] or "")
    if job["name"] == "Package (macOS)":
        if state == "completed/success":
            print("Package (macOS) passed: re-run the failed jobs of the run instead (gh run rerun --failed)")
    elif job["name"] == "Publish the pre-release":
        pass
    elif state != "completed/success":
        print("%s: %s" % (job["name"], state))
')"
sha="$(sed -n 1p <<<"$facts")"
branch="$(sed -n 2p <<<"$facts")"
run_status="$(sed -n 3p <<<"$facts")"
run_url="$(sed -n 4p <<<"$facts")"
run_workflow="$(sed -n 5p <<<"$facts")"
prepare_job="$(sed -n 6p <<<"$facts")"
problems="$(sed -n '7,$p' <<<"$facts")"

if [ "$run_workflow" != "Preview release" ]; then
    die "run $run is a run of $run_workflow, not of Preview release ($workflow)"
fi
if [ -n "$problems" ]; then
    die "run $run cannot be published with a local DMG; only the macOS leg may have missed:
$problems"
fi
# A try-run (-f publish=false) skipped the prepare job's CI and release checks and may be of a
# change branch: it must never become a preview. The run's inputs are not in its record, but the
# prepare job's log shows the step's environment, PUBLISH among it. The job's own log endpoint
# serves it while the run goes on (gh run view --log waits for the whole run to finish).
publish_input="$(gh api "repos/{owner}/{repo}/actions/jobs/$prepare_job/logs" |
    sed -nE 's/^.*[[:space:]]PUBLISH: ([a-z]+)[[:space:]]*$/\1/p' | head -n 1)"
case "$publish_input" in
true) ;;
false) die "run $run ran with publish off (a try-run, -f publish=false): its prepare job checked neither CI nor the release; start a preview instead" ;;
*) die "the log of run $run's prepare job (Name and CI status) shows no PUBLISH input; cannot tell a preview from a try-run" ;;
esac
if [ "$(git rev-parse HEAD)" != "$sha" ]; then
    die "this checkout is at $(git rev-parse HEAD), not at the run's commit $sha: build the DMG in a
checkout of it (git worktree add --detach <dir> $sha)"
fi
if [ -n "$(git status --porcelain --untracked-files=no)" ]; then
    die "this checkout has uncommitted changes; the DMG must be built from the run's commit $sha alone"
fi

# The three packages; their names carry the id the workflow's prepare job chose.
out="target/preview"
download="$out/download-$run"
rm -rf "$download"
mkdir -p "$download"
gh run download "$run" -D "$download" \
    -n preview-linux-x86_64.tar.gz -n preview-linux-x86_64.flatpak -n preview-windows-x86_64.zip
tarball="$(find "$download" -type f -name 'ArchiCraft-*-linux-x86_64.tar.gz')"
if [ -z "$tarball" ] || [ "$(wc -l <<<"$tarball")" -ne 1 ]; then
    die "run $run has no single Linux tarball (found: ${tarball:-none})"
fi
id="$(basename "$tarball")"
id="${id#ArchiCraft-}"
id="${id%-linux-x86_64.tar.gz}"
# The workspace version, as the prepare job reads it (macOS's python3 3.9 has no tomllib).
version="$(awk '
    /^\[/ { section = $0; next }
    section == "[workspace.package]" && $1 == "version" { gsub(/[" ]/, "", $3); print $3; exit }
' Cargo.toml)"
if ! [[ "$id" =~ ^${version//./\\.}-[0-9]{8}-${sha:0:7}$ ]]; then
    die "the run's packages are named for $id, not for version $version at ${sha:0:7}"
fi
tag="preview-$id"
dist="$out/$id"
rm -rf "$dist"
mkdir -p "$dist"
for asset in linux-x86_64.tar.gz linux-x86_64.flatpak windows-x86_64.zip; do
    file="$(find "$download" -type f -name "ArchiCraft-$id-$asset")"
    if [ -z "$file" ] || [ "$(wc -l <<<"$file")" -ne 1 ]; then
        die "run $run has no single ArchiCraft-$id-$asset"
    fi
    mv "$file" "$dist/"
done
rm -rf "$download"

if gh release view "$tag" --json url >/dev/null 2>&1; then
    die "Release $tag exists already"
fi

# From here on the run must not publish on its own: a macOS runner could still pick up the leg.
if [ "$run_status" != completed ]; then
    echo "Cancelling run $run so that its macOS leg cannot publish later" >&2
    gh run cancel "$run"
fi

# Each packaging script prints the package's path on its last line.
dmg="$(scripts/package-macos.sh | tail -n 1)"
case "$dmg" in
*-macos-arm64.dmg) ;;
*) die "scripts/package-macos.sh built $dmg, not an arm64 DMG" ;;
esac
cp "$dmg" "$dist/ArchiCraft-$id-macos-arm64.dmg"
(cd "$dist" && shasum -a 256 ArchiCraft-* >SHA256SUMS.txt)
cat "$dist/SHA256SUMS.txt"

# The workflow's notes: its first line, the notes for testers, then its heredoc, here with the
# DMG's origin after the first line. The heredoc is the block between `cat <<'EOF'` and the
# `EOF` line of the release job, without the YAML block's indentation (that of the `EOF` line).
install_notes="$(awk '
    !inside && /cat <<'"'"'EOF'"'"'[[:space:]]*$/ { inside = 1; n = 0; next }
    inside && /^[[:space:]]*EOF[[:space:]]*$/ {
        indent = match($0, /[^ ]/) - 1
        for (i = 1; i <= n; i++) print substr(lines[i], indent + 1)
        exit
    }
    inside { lines[++n] = $0 }
' "$workflow")"
if ! grep -q '^### Install' <<<"$install_notes"; then
    die "found no install notes (the heredoc after cat <<'EOF') in $workflow"
fi
{
    echo "An in-between build of \`${sha:0:7}\` on \`$branch\` for testing, not a release."
    echo
    echo "The macOS DMG was built outside GitHub Actions with \`scripts/package-macos.sh\` at the same commit, because GitHub's macOS arm64 runners had no capacity for $run_url; the other packages come from that run."
    echo
    if [ -n "$notes" ]; then
        printf '%s\n\n' "$notes"
    fi
    printf '%s\n' "$install_notes"
} >"$dist/notes.md"

# The generated notes list the pull requests since the previous preview.
start=()
prev="$(gh release list --limit 100 --json tagName | python3 -c '
import json, sys
tags = [r["tagName"] for r in json.load(sys.stdin) if r["tagName"].startswith("preview-")]
print(tags[0] if tags else "")
')"
if [ -n "$prev" ]; then
    start=(--notes-start-tag "$prev")
fi
gh release create "$tag" "$dist"/ArchiCraft-* "$dist/SHA256SUMS.txt" \
    --target "$sha" \
    --prerelease \
    --latest=false \
    --title "ArchiCraft $id (preview)" \
    --notes-file "$dist/notes.md" \
    --generate-notes ${start[@]+"${start[@]}"}
gh release view "$tag" --json url | python3 -c 'import json, sys; print(json.load(sys.stdin)["url"])'
