#!/usr/bin/env bash
# Attach the three packaged desktop apps to the GitHub Release of a tag, and copy them to the
# latest-only Cloudflare R2 mirror when its secrets are set.
#
# Usage: TAG=v1.7.0 VERSION=1.7.0 GH_TOKEN=... GITHUB_REPOSITORY=owner/repo \
#        [R2_ACCOUNT_ID=... R2_BUCKET=... AWS_ACCESS_KEY_ID=... AWS_SECRET_ACCESS_KEY=...] \
#        bash attach_release.sh
#
# The apps must be in the folder `release-upload` under their release names
# (zycode-desktop-<platform>-<version>...). The Release workflow runs this after its job
# `github-release`; desktop-app.yml runs it to repair the apps of a release (`workflow_dispatch`
# with `tag`).
#
# The signed update (optional): when the folder `update-upload` holds `latest.json`, its archives,
# `latest.json` and `latest.json.sig` go on the release too, and to R2 under `desktop/update/`,
# where the installed apps look for updates (`updater.url` in apps/zycode-app/nsh.json). The
# archives have versioned names and are never overwritten; `latest.json.sig` and then
# `latest.json` go last, so that a client that reads the new manifest finds its archives.
# The job `update-manifest` of desktop-app.yml makes and checks that folder
# (docs/specs/2026-12-15-desktop-app-auto-update.md, section 4.3).
set -euo pipefail
: "${TAG:?}" "${VERSION:?}" "${GITHUB_REPOSITORY:?}"

ls -l release-upload
test "$(ls release-upload | wc -l)" -eq 3 \
  || { echo "::error::Expected 3 packaged apps (Linux, macOS, Windows)." >&2; exit 1; }
gh release upload "$TAG" release-upload/* --clobber --repo "$GITHUB_REPOSITORY"

update_files=()
if [ -f update-upload/latest.json ]; then
  ls -l update-upload
  test -f update-upload/latest.json.sig \
    || { echo "::error::update-upload has latest.json but no latest.json.sig." >&2; exit 1; }
  update_files=(update-upload/*)
  gh release upload "$TAG" "${update_files[@]}" --clobber --repo "$GITHUB_REPOSITORY"
elif grep -q '"updater"' apps/zycode-app/nsh.json 2>/dev/null; then
  echo "::warning::The app looks for updates, but this release has no signed update (see the job update-manifest)."
fi

# Latest-only R2 mirror: overwrites the 3 fixed desktop object keys in place (no historical versions).
if [ -z "${R2_ACCOUNT_ID:-}" ] || [ -z "${R2_BUCKET:-}" ] || [ -z "${AWS_ACCESS_KEY_ID:-}" ] || [ -z "${AWS_SECRET_ACCESS_KEY:-}" ]; then
  echo "R2 secrets are not configured; skipping Cloudflare R2 upload."
  exit 0
fi
export AWS_DEFAULT_REGION=auto AWS_REQUEST_CHECKSUM_CALCULATION=when_required AWS_RESPONSE_CHECKSUM_VALIDATION=when_required

endpoint="https://${R2_ACCOUNT_ID}.r2.cloudflarestorage.com"
upload_one() {
  local src="release-upload/$1"
  local key="$2"
  test -f "$src" || { echo "::error::Missing $src" >&2; exit 1; }
  aws s3 cp "$src" "s3://${R2_BUCKET}/${key}" \
    --endpoint-url "$endpoint" \
    --cache-control "public, max-age=300" \
    --content-disposition "attachment; filename=\"$1\"" \
    --no-progress
}

upload_one "zycode-desktop-macos-arm64-${VERSION}.tar.gz" "zycode-desktop-macos-arm64.tar.gz"
upload_one "zycode-desktop-windows-x86_64-${VERSION}-setup.exe" "zycode-desktop-windows-x86_64-setup.exe"
upload_one "zycode-desktop-linux-x86_64-${VERSION}.tar.gz" "zycode-desktop-linux-x86_64.tar.gz"

if [ "${#update_files[@]}" -eq 0 ]; then
  exit 0
fi
# The signed update: the archives first (versioned names, cached for long), then the signature
# and the manifest (not cached, so a client does not mix an old one with a new one for long).
upload_update() {
  local src="update-upload/$1"
  local cache="$2"
  aws s3 cp "$src" "s3://${R2_BUCKET}/desktop/update/$1" \
    --endpoint-url "$endpoint" \
    --cache-control "$cache" \
    --no-progress
}
for path in "${update_files[@]}"; do
  name="$(basename "$path")"
  case "$name" in
    latest.json | latest.json.sig) ;;
    *) upload_update "$name" "public, max-age=31536000, immutable" ;;
  esac
done
upload_update latest.json.sig "no-cache"
upload_update latest.json "no-cache"
