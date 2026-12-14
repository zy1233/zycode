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
set -euo pipefail
: "${TAG:?}" "${VERSION:?}" "${GITHUB_REPOSITORY:?}"

ls -l release-upload
test "$(ls release-upload | wc -l)" -eq 3 \
  || { echo "::error::Expected 3 packaged apps (Linux, macOS, Windows)." >&2; exit 1; }
gh release upload "$TAG" release-upload/* --clobber --repo "$GITHUB_REPOSITORY"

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
