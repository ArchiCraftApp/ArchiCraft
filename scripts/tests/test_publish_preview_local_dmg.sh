#!/bin/sh
# Self-test of scripts/publish-preview-with-local-dmg.sh, which publishes a preview whose
# Package (macOS) leg got no runner with a DMG built on this Mac. Runs the script in a scratch
# repository with a stub scripts/package-macos.sh and stub gh, shasum and uname on PATH, so it
# needs no Mac, no network and no GitHub; scripts/guards-selftest.sh calls it in CI.
# Checks that it publishes the run's three packages, the local DMG and SHA256SUMS.txt under the
# run's tag with the workflow's notes, cancels a run still in progress, and refuses (before
# cancelling or building anything) a checkout at another commit or with changes, a leg other
# than macOS that did not pass, a macOS leg that passed, a release that exists, a try-run started
# with -f publish=false (or a prepare log that does not show the input), a run of another workflow
# and a machine that is not a Mac with Apple silicon.
# Usage: scripts/tests/test_publish_preview_local_dmg.sh
set -eu
root="$(git rev-parse --show-toplevel)"
scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT
failures=0

fail() {
    echo "FAIL: $1"
    failures=$((failures + 1))
}

# The scratch repository: the script, the workflow it takes the notes from, the manifest it
# takes the version from and a stub package-macos.sh that "builds" a DMG.
repo="$scratch/repo"
mkdir -p "$repo/scripts" "$repo/.github/workflows"
cp "$root/scripts/publish-preview-with-local-dmg.sh" "$repo/scripts/"
cp "$root/.github/workflows/preview-release.yml" "$repo/.github/workflows/"
cat >"$repo/Cargo.toml" <<'EOF'
[workspace.package]
version = "0.1.0"
EOF
cat >"$repo/scripts/package-macos.sh" <<'EOF'
#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
echo "building" >&2
echo package-macos >>"$STUB_LOG"
mkdir -p target/dmg
echo "dmg of $(git rev-parse HEAD)" >target/dmg/ArchiCraft-0.1.0-macos-${STUB_ARCH:-arm64}.dmg
echo target/dmg/ArchiCraft-0.1.0-macos-${STUB_ARCH:-arm64}.dmg
EOF
chmod +x "$repo/scripts/package-macos.sh"
echo /target/ >"$repo/.gitignore"
git -C "$repo" init -q
git -C "$repo" add -A
git -C "$repo" -c user.name=t -c user.email=t@example.invalid commit -q -m scratch
sha="$(git -C "$repo" rev-parse HEAD)"
sha7="$(printf %s "$sha" | cut -c1-7)"
id="0.1.0-20261112-$sha7"
tag="preview-$id"

# Stubs: every call goes to $STUB_LOG, one line per call. gh answers from $STUB_DIR.
bin="$scratch/bin"
mkdir -p "$bin"
cat >"$bin/gh" <<'EOF'
#!/bin/sh
set -eu
echo "gh $*" >>"$STUB_LOG"
case "$1 $2" in
"run view")
    case "$*" in
    # Like gh, which serves a run's logs only once the whole run has finished.
    *--log*) echo "stub gh: run view --log is not available while the run goes on" >&2; exit 1 ;;
    *) cat "$STUB_DIR/run.json" ;;
    esac
    ;;
"api repos/{owner}/{repo}/actions/jobs/101/logs")
    # The job-log endpoint, served for a finished job while the run goes on.
    cat "$STUB_DIR/prepare.log"
    ;;
"run download")
    shift 3
    dir=
    while [ $# -gt 0 ]; do
        case "$1" in
        -D) dir="$2"; shift 2 ;;
        -n)
            # Several artifacts land in one directory each, named after the artifact.
            asset="${2#preview-}"
            mkdir -p "$dir/$2"
            echo "$asset" >"$dir/$2/ArchiCraft-$STUB_ID-$asset"
            shift 2
            ;;
        *) shift ;;
        esac
    done
    ;;
"run cancel") ;;
"release view")
    if [ -f "$STUB_DIR/created" ] || [ -f "$STUB_DIR/exists" ]; then
        echo '{"url": "https://example.invalid/releases/tag/'"$3"'"}'
    else
        echo "release not found" >&2
        exit 1
    fi
    ;;
"release list")
    cat "$STUB_DIR/releases.json"
    ;;
"release create")
    touch "$STUB_DIR/created"
    while [ $# -gt 0 ]; do
        if [ "$1" = --notes-file ]; then
            cp "$2" "$STUB_DIR/notes.md"
        fi
        case "$1" in
        *.dmg | *.zip | *.tar.gz | *.flatpak | *SHA256SUMS.txt) basename "$1" >>"$STUB_DIR/assets" ;;
        esac
        shift
    done
    ;;
*)
    echo "stub gh: unexpected call: $*" >&2
    exit 64
    ;;
esac
EOF
cat >"$bin/shasum" <<'EOF'
#!/bin/sh
set -eu
echo "shasum $*" >>"$STUB_LOG"
[ "$1 $2" = "-a 256" ] || exit 64
shift 2
for f in "$@"; do
    echo "0000000000000000000000000000000000000000000000000000000000000000  $f"
done
EOF
cat >"$bin/uname" <<'EOF'
#!/bin/sh
case "${1:-}" in
-s) echo "${STUB_UNAME_S:-Darwin}" ;;
-m) echo "${STUB_UNAME_M:-arm64}" ;;
*) echo "${STUB_UNAME_S:-Darwin}" ;;
esac
EOF
chmod +x "$bin/gh" "$bin/shasum" "$bin/uname"

# job <name> <status> <conclusion>: one entry of the run's jobs.
job() {
    # The prepare job's id is 101: the stub serves only its log, so the script reads that one.
    case "$1" in
    "Name and CI status") job_id=101 ;;
    *) job_id=102 ;;
    esac
    printf '{"name": "%s", "status": "%s", "conclusion": "%s", "databaseId": %s}' "$1" "$2" "$3" "$job_id"
}

# write_run <run status> <macOS status> <macOS conclusion> [<job>=<status>/<conclusion>...]:
# the run's JSON in $STUB_DIR/run.json; the other legs passed unless named. The prepare job's
# log, in $STUB_DIR/prepare.log, shows the step's environment as the job-log endpoint prints it,
# with publish on unless $RUN_PUBLISH says otherwise (empty: no PUBLISH line at all).
write_run() {
    run_status="$1" mac_status="$2" mac_conclusion="$3"
    shift 3
    prepare=completed/success linux=completed/success flatpak=completed/success
    windows=completed/success
    for override in "$@"; do
        case "$override" in
        prepare=*) prepare="${override#*=}" ;;
        linux=*) linux="${override#*=}" ;;
        flatpak=*) flatpak="${override#*=}" ;;
        windows=*) windows="${override#*=}" ;;
        esac
    done
    {
        printf '{"headSha": "%s", "headBranch": "main", "status": "%s", ' "${RUN_SHA:-$sha}" "$run_status"
        printf '"url": "https://example.invalid/actions/runs/42", '
        printf '"workflowName": "%s", "jobs": [' "${RUN_WORKFLOW:-Preview release}"
        job "Name and CI status" "${prepare%/*}" "${prepare#*/}"
        printf ', '
        job "Package (macOS)" "$mac_status" "$mac_conclusion"
        printf ', '
        job "Package (Linux)" "${linux%/*}" "${linux#*/}"
        printf ', '
        job "Package (Linux Flatpak)" "${flatpak%/*}" "${flatpak#*/}"
        printf ', '
        job "Package (Windows)" "${windows%/*}" "${windows#*/}"
        if [ "$run_status" = completed ]; then
            printf ', '
            job "Publish the pre-release" completed cancelled
        fi
        printf ']}\n'
    } >"$STUB_DIR/run.json"
    {
        printf '2026-11-12T10:00:00.0000000Z ##[group]Run sha="$(git rev-parse HEAD)"\n'
        printf '2026-11-12T10:00:00.0000000Z env:\n'
        printf '2026-11-12T10:00:00.0000000Z   ALLOW_UNTESTED: false\n'
        if [ -n "${RUN_PUBLISH-true}" ]; then
            printf '2026-11-12T10:00:00.0000000Z   PUBLISH: %s\n' "${RUN_PUBLISH-true}"
        fi
        printf '2026-11-12T10:00:00.0000000Z ##[endgroup]\n'
    } >"$STUB_DIR/prepare.log"
}

# fresh: a new stub state with the previous preview listed, a clean checkout and no build.
fresh() {
    STUB_DIR="$scratch/state-$1"
    STUB_LOG="$STUB_DIR/log"
    mkdir -p "$STUB_DIR"
    : >"$STUB_LOG"
    echo '[{"tagName": "v0.0.9"}, {"tagName": "preview-0.1.0-20261111-fa1a176"}, {"tagName": "preview-0.1.0-20261020-0123456"}]' \
        >"$STUB_DIR/releases.json"
    git -C "$repo" checkout -q -- .
    rm -rf "$repo/target"
    export STUB_DIR STUB_LOG
}

# publish [args...]: runs the script in the scratch repository; output in $STUB_DIR/out.
publish() {
    (cd "$repo" && PATH="$bin:$PATH" STUB_ID="$id" scripts/publish-preview-with-local-dmg.sh "$@") \
        >"$STUB_DIR/out" 2>&1
}

# refuses <case> <message part>: the script failed, said why and neither cancelled the run,
# built a DMG nor created a release.
refuses() {
    if publish 42; then
        fail "$1: published although it should refuse"
        return
    fi
    if ! grep -qF -- "$2" "$STUB_DIR/out"; then
        fail "$1: refused without '$2': $(cat "$STUB_DIR/out")"
        return
    fi
    if grep -qE '^(gh run cancel|package-macos|gh release create)' "$STUB_LOG"; then
        fail "$1: refused only after acting: $(cat "$STUB_LOG")"
        return
    fi
    echo "ok: $1 refused"
}

# --- A run still waiting for a macOS runner: cancel it, build, publish. ---
fresh waiting
write_run in_progress queued ""
if ! publish 42 "Try the new stair tool."; then
    fail "waiting run: did not publish: $(cat "$STUB_DIR/out")"
else
    log="$(cat "$STUB_LOG")"
    for want in "gh run download 42" "gh run cancel 42" package-macos "shasum -a 256" \
        "gh release create $tag" "--target $sha" "--prerelease" "--latest=false" \
        "--title ArchiCraft $id (preview)" "--generate-notes" \
        "--notes-start-tag preview-0.1.0-20261111-fa1a176"; do
        case "$log" in
        *"$want"*) ;;
        *) fail "waiting run: no '$want' in the calls: $log" ;;
        esac
    done
    # The run is cancelled before the long local build, so its macOS leg cannot publish later.
    if ! grep -nE '^(gh run cancel|package-macos)' "$STUB_LOG" | head -n 1 | grep -q 'gh run cancel'; then
        fail "waiting run: the run was not cancelled before the build: $log"
    fi
    sorted="$(sort "$STUB_DIR/assets" | tr '\n' ' ')"
    want_assets="ArchiCraft-$id-linux-x86_64.flatpak ArchiCraft-$id-linux-x86_64.tar.gz ArchiCraft-$id-macos-arm64.dmg ArchiCraft-$id-windows-x86_64.zip SHA256SUMS.txt "
    if [ "$sorted" != "$want_assets" ]; then
        fail "waiting run: published '$sorted', expected '$want_assets'"
    fi
    sums="$repo/target/preview/$id/SHA256SUMS.txt"
    if [ "$(grep -c "  ArchiCraft-$id-" "$sums" 2>/dev/null)" != 4 ]; then
        fail "waiting run: SHA256SUMS.txt does not list the four packages: $(cat "$sums" 2>&1)"
    fi
    if ! grep -q "dmg of $sha" "$repo/target/preview/$id/ArchiCraft-$id-macos-arm64.dmg" 2>/dev/null; then
        fail "waiting run: the published DMG is not the local build"
    fi
    notes="$STUB_DIR/notes.md"
    if [ "$(head -n 1 "$notes")" != "An in-between build of \`$sha7\` on \`main\` for testing, not a release." ]; then
        fail "waiting run: first notes line: $(head -n 1 "$notes")"
    fi
    for want in "Try the new stair tool." "### Install" "- **macOS** (Apple silicon" \
        "\`SHA256SUMS.txt\` lists the checksums of the packages." \
        "The macOS DMG was built outside GitHub Actions" "https://example.invalid/actions/runs/42"; do
        if ! grep -qF -- "$want" "$notes"; then
            fail "waiting run: notes lack '$want': $(cat "$notes")"
        fi
    done
    # The heredoc's indentation in the workflow is gone.
    if grep -q '^ ' "$notes"; then
        fail "waiting run: notes keep the workflow's indentation: $(grep '^ ' "$notes")"
    fi
    if [ "$(grep -c . "$notes")" -lt 8 ]; then
        fail "waiting run: notes are too short: $(cat "$notes")"
    fi
    if ! tail -n 1 "$STUB_DIR/out" | grep -qF "https://example.invalid/releases/tag/$tag"; then
        fail "waiting run: did not print the release link last: $(tail -n 3 "$STUB_DIR/out")"
    fi
    echo "ok: waiting run published"
fi

# --- A run GitHub ended itself (macOS leg cancelled, no runner): no cancel, no notes input. ---
fresh ended
write_run completed completed cancelled
echo '[{"tagName": "v0.0.9"}]' >"$STUB_DIR/releases.json"
if ! publish 42; then
    fail "ended run: did not publish: $(cat "$STUB_DIR/out")"
else
    if grep -q '^gh run cancel' "$STUB_LOG"; then
        fail "ended run: cancelled a completed run"
    fi
    if grep -q -- '--notes-start-tag' "$STUB_LOG"; then
        fail "ended run: --notes-start-tag without a previous preview"
    fi
    if [ "$(sed -n 2p "$STUB_DIR/notes.md")" != "" ] || ! sed -n 3p "$STUB_DIR/notes.md" | grep -q 'built outside GitHub Actions'; then
        fail "ended run: the notes do not go on with the DMG's origin: $(head -n 4 "$STUB_DIR/notes.md")"
    fi
    echo "ok: ended run published"
fi

# --- Refusals ---
fresh other-commit
RUN_SHA=0123456789abcdef0123456789abcdef01234567
write_run in_progress queued ""
unset RUN_SHA
refuses "checkout at another commit" "not at the run's commit 0123456789abcdef0123456789abcdef01234567"

fresh dirty
write_run in_progress queued ""
echo "# changed" >>"$repo/Cargo.toml"
refuses "checkout with changes" "has uncommitted changes"

fresh linux-failed
write_run completed completed cancelled linux=completed/failure
refuses "Linux leg failed" "Package (Linux): completed/failure"

fresh windows-running
write_run in_progress queued "" windows=in_progress/
refuses "Windows leg still running" "Package (Windows): in_progress/"

fresh prepare-failed
write_run completed completed cancelled prepare=completed/failure
refuses "Name and CI status failed" "Name and CI status: completed/failure"

fresh macos-passed
write_run in_progress completed success
refuses "macOS leg passed" "Package (macOS) passed"

# A run still going, so that the check would notice the refusal moving after the cancel.
fresh exists
write_run in_progress queued ""
touch "$STUB_DIR/exists"
refuses "release exists" "Release $tag exists already"

# A try-run (-f publish=false) skipped the prepare job's CI and release checks: never publish it.
fresh publish-off
RUN_PUBLISH=false
write_run in_progress queued ""
unset RUN_PUBLISH
refuses "try-run with publish off" "ran with publish off"

fresh publish-unknown
RUN_PUBLISH=
write_run in_progress queued ""
unset RUN_PUBLISH
refuses "prepare log without the publish input" "shows no PUBLISH input"

fresh other-workflow
RUN_WORKFLOW=CI
write_run completed completed cancelled
unset RUN_WORKFLOW
refuses "run of another workflow" "is a run of CI, not of Preview release"

fresh intel
write_run in_progress queued ""
export STUB_UNAME_M=x86_64
refuses "Intel Mac" "needs a Mac with Apple silicon"
unset STUB_UNAME_M

fresh linux
write_run in_progress queued ""
export STUB_UNAME_S=Linux
refuses "not a Mac" "needs a Mac with Apple silicon"
unset STUB_UNAME_S

fresh no-args
write_run in_progress queued ""
if (cd "$repo" && PATH="$bin:$PATH" scripts/publish-preview-with-local-dmg.sh) >"$STUB_DIR/out" 2>&1 \
    || ! grep -q '^Usage:' "$STUB_DIR/out" || [ -s "$STUB_LOG" ]; then
    fail "no arguments: no usage or acted anyway: $(cat "$STUB_DIR/out")"
else
    echo "ok: no arguments refused"
fi

if [ "$failures" -ne 0 ]; then
    echo "$failures publish-preview-with-local-dmg check(s) failed"
    exit 1
fi
echo "publish-preview-with-local-dmg checks passed"
