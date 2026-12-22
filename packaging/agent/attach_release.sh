#!/usr/bin/env bash
# Attach the agent archives of a release, and the bundles made from them, to its GitHub Release.
#
# Usage: TAG=v1.7.0 VERSION=1.7.0 GH_TOKEN=... GH_REPO=owner/repo bash attach_release.sh
#
# The archives (zycode-agent-*) must be in the folder `archives`. The current directory must be a
# checkout of the tag: the bundles are made with the
# packaging/agent/build.py of the tag. The Release workflow runs this after its job
# `github-release` (the release holds the zypi and pi-rust files then); the Agent binaries
# workflow runs it to repair the release of a tag (`workflow_dispatch` with `tag`). Both take this
# script from the commit of the workflow run, so a repair of an old tag works too.
set -euo pipefail
: "${TAG:?}" "${VERSION:?}"

ls -l archives
if ! gh release view "$TAG" >/dev/null 2>&1; then
  # Another run may create it between the check and here; then the upload is enough.
  gh release create "$TAG" --title "$TAG" --notes "Agent binaries for $TAG." --verify-tag \
    || gh release view "$TAG" >/dev/null
fi

# The agent archives go first: the VS Code extension and the ACP registry entry use them,
# and a bundle that fails below must not hold them back.
gh release upload "$TAG" archives/zycode-agent-* --clobber

# A bundle is the zypi file of the release and the agent archive of the same platform,
# and from the release after 1.5.0 also the pi-rust file of the release: pi-rust is the
# default engine of an interactive zypi, and zycode-agent stays for `zypi -p`,
# `zypi --setup` and ZYCODE_ENGINE=python.
# The build.py of a tag from before the bundles has no --bundle-from-archive. That tag
# gets no bundle, because this step is also the way to repair the release of an old tag.
# The build.py of a tag from before pi-rust became the default (1.5.0 and older) has no
# --rust-agent-binary, and its zypi starts zycode-agent: that bundle gets no pi-rust.
# From the release after 1.9.0 a bundle also holds the zycode-daemon file of the release, which
# `zypi attach` starts. The build.py of an older tag has no --daemon-binary.
help_text="$(python3 packaging/agent/build.py --help)"
case "$help_text" in
  *--bundle-from-archive*) bundles=yes ;;
  *)
    bundles=no
    echo "::notice::build.py of $TAG has no --bundle-from-archive, so this tag gets no bundles."
    ;;
esac
case "$help_text" in
  *--rust-agent-binary*) with_rust=yes ;;
  *) with_rust=no ;;
esac
case "$help_text" in
  *--daemon-binary*) with_daemon=yes ;;
  *) with_daemon=no ;;
esac

if [ "$bundles" = yes ]; then
  mkdir -p tui-downloads
  made=()
  # Each one must work. A missing input or a failed download stops the step.
  # Without a bundle, the download links in the README and on the web site give a 404,
  # and the run would still be green.
  # Windows: the agent archive and the bundle are .zip files (build.py), and the
  # bundle holds zypi.exe, zycode-agent.exe, pi-rust.exe and zycode-daemon.exe.
  # Each entry: the zypi file, the target of the agent archive, the pi-rust file. The name of the
  # zycode-daemon file ends as that of the pi-rust file does.
  for entry in "zypi-linux-x86_64:linux-x86_64:pi-rust-linux-x86_64" "zypi-linux-aarch64:linux-aarch64:pi-rust-linux-aarch64" "zypi-macos-arm64:darwin-aarch64:pi-rust-macos-arm64" "zypi-windows-x86_64.exe:windows-x86_64:pi-rust-windows-x86_64.exe"; do
    asset="${entry%%:*}"
    rest="${entry#*:}"
    target="${rest%%:*}"
    rust_asset="${rest#*:}"
    ext=tar.gz
    case "$target" in windows-*) ext=zip ;; esac
    tui_bin="tui-downloads/$asset"
    agent_archive="archives/zycode-agent-$target-$VERSION.$ext"
    bundle="archives/zycode-$target-$VERSION.$ext"
    # Releases up to 1.2.0 have no Windows zypi. A release that should have one has
    # it, because the Release workflow creates no release when that build fails.
    if [ "$target" = windows-x86_64 ] && ! gh release view "$TAG" --json assets --jq '.assets[].name' | grep -Fxq "$asset"; then
      echo "::notice::The release $TAG has no $asset, so it gets no Windows bundle."
      continue
    fi
    gh release download "$TAG" -p "$asset" -D tui-downloads
    [ -f "$tui_bin" ] || { echo "::error::The release $TAG has no file $asset."; exit 1; }
    [ -f "$agent_archive" ] || { echo "::error::There is no agent archive $agent_archive."; exit 1; }
    chmod +x "$tui_bin"
    rust_args=()
    if [ "$with_rust" = yes ]; then
      # The zypi of this tag starts pi-rust by default, so a bundle without it would
      # not start: a missing pi-rust file stops the step.
      gh release download "$TAG" -p "$rust_asset" -D tui-downloads
      [ -f "tui-downloads/$rust_asset" ] || { echo "::error::The release $TAG has no file $rust_asset."; exit 1; }
      chmod +x "tui-downloads/$rust_asset"
      rust_args=(--rust-agent-binary "tui-downloads/$rust_asset")
    fi
    if [ "$with_daemon" = yes ]; then
      # Without it, `zypi attach` of the bundle would not start: a missing file stops the step.
      daemon_asset="zycode-daemon-${rust_asset#pi-rust-}"
      gh release download "$TAG" -p "$daemon_asset" -D tui-downloads
      [ -f "tui-downloads/$daemon_asset" ] || { echo "::error::The release $TAG has no file $daemon_asset."; exit 1; }
      chmod +x "tui-downloads/$daemon_asset"
      rust_args+=(--daemon-binary "tui-downloads/$daemon_asset")
    fi
    python3 packaging/agent/build.py \
      --bundle-from-archive "$agent_archive" \
      --tui-binary "$tui_bin" \
      "${rust_args[@]}" \
      --target "$target" \
      --version "$VERSION" \
      --out archives
    [ -f "$bundle" ] || { echo "::error::build.py did not make $bundle."; exit 1; }
    made+=("$bundle")
  done
  gh release upload "$TAG" "${made[@]}" --clobber

  # The release must now hold every bundle (the Windows one when it has a Windows zypi).
  assets="$(gh release view "$TAG" --json assets --jq '.assets[].name')"
  expected="linux-x86_64-$VERSION.tar.gz linux-aarch64-$VERSION.tar.gz darwin-aarch64-$VERSION.tar.gz"
  if printf '%s\n' "$assets" | grep -Fxq zypi-windows-x86_64.exe; then
    expected="$expected windows-x86_64-$VERSION.zip"
  fi
  for name in $expected; do
    printf '%s\n' "$assets" | grep -Fxq "zycode-$name" \
      || { echo "::error::The release $TAG has no bundle zycode-$name."; exit 1; }
  done
fi

gh release view "$TAG" --json assets --jq '.assets[] | "\(.name) \(.size) \(.digest)"'
