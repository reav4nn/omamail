#!/bin/bash
# Installs the Omamail backend and what `omarchy plugin add` cannot:
#   backend   ~/.local/lib/omamail/omamail, from a checksum-verified release
#             binary when available (x86_64, aarch64), or built from ./backend.
#             It lives outside the git checkout, so `omarchy plugin update` can
#             never swap in a binary; only an install run changes it.
#   launcher  ~/.local/share/applications/omamail.desktop + icon
#   links     ~/.local/share/applications/omamail-mailto.desktop, so mail links
#             can be opened with Omamail (it does not make itself the default)
#   service   ~/.config/systemd/user/omamail-watch.service (new-mail notifications)
#   timer     ~/.config/systemd/user/omamail-update-check.{service,timer}: a
#             daily check that notifies when the plugin has updates. It only
#             fetches; installing still goes through update.sh and its diff.
#
# Run it from the plugin folder after `omarchy plugin add`, and again after
# `omarchy plugin update reavann.omamail`. Run from a checkout elsewhere, it
# builds from local source and copies the plugin files there (development). A
# copy, not a symlink: `omarchy plugin update` follows links into git checkouts
# and can `git reset --hard` them, which would take uncommitted work with it.
set -euo pipefail

mode="auto"
if (($# > 1)); then
  echo "Usage: install.sh [--source | --prebuilt]" >&2
  exit 1
elif (($# == 1)); then
  case "$1" in
    --source) mode="source" ;;
    --prebuilt) mode="prebuilt" ;;
    -h | --help)
      echo "Usage: install.sh [--source | --prebuilt]"
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      echo "Usage: install.sh [--source | --prebuilt]" >&2
      exit 1
      ;;
  esac
fi

root="$(cd -P "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
plugins_dir="$HOME/.config/omarchy/plugins"
plugin_dir="$plugins_dir/reavann.omamail"

is_dev_checkout=0
if [[ -L $plugin_dir || $root != "$(realpath -m "$plugin_dir")" ]]; then
  is_dev_checkout=1
fi

if (( is_dev_checkout )) && [[ -d $plugin_dir/.git && ! -L $plugin_dir ]]; then
  echo "$plugin_dir is a plugin installed with 'omarchy plugin add'; leaving it alone" >&2
  exit 1
fi

if [[ $mode == auto ]] && (( is_dev_checkout )); then
  mode="source"
fi

tmp_dir=""
cleanup() {
  if [[ -n $tmp_dir ]]; then
    rm -rf -- "$tmp_dir"
  fi
}
trap cleanup EXIT

bin_path=""
if [[ $mode != source ]]; then
  case "$(uname -m)" in
    x86_64) arch="x86_64" ;;
    aarch64 | arm64) arch="aarch64" ;;
    *) arch="" ;;
  esac

  version=""
  if [[ -f "$root/backend/Cargo.toml" ]]; then
    version="$(sed -n '/^version = "\([0-9][0-9]*\.[0-9][0-9]*\.[0-9][0-9]*\)"$/{s//\1/p;q;}' "$root/backend/Cargo.toml")"
  fi

  asset=""
  expected_sha=""
  if [[ -n $arch && -n $version ]]; then
    asset="omamail-${arch}-linux"
    checksum_file="$root/share/checksums/v${version}.sha256"
    if [[ -f $checksum_file ]]; then
      expected_sha="$(awk -v f="$asset" 'NF == 2 && $2 == f && $1 ~ /^[0-9a-f]{64}$/ { print $1; exit }' "$checksum_file")"
    fi
  fi

  have_download_tools=1
  for tool in curl sha256sum; do
    if ! command -v "$tool" >/dev/null 2>&1; then
      have_download_tools=0
    fi
  done

  if [[ -n $expected_sha ]] && (( have_download_tools )); then
    tmp_dir="$(mktemp -d)"
    echo "Downloading Omamail v${version} (${arch})..."
    if curl -fsSL --proto '=https' --proto-redir '=https' --tlsv1.3 --max-time 120 \
      -o "$tmp_dir/$asset" \
      "https://github.com/reav4nn/omamail/releases/download/v${version}/${asset}"; then
      actual_sha="$(sha256sum "$tmp_dir/$asset" | awk '{ print $1 }')"
      if [[ $actual_sha != "$expected_sha" ]]; then
        echo "Checksum mismatch for $asset (v${version}): expected $expected_sha, got $actual_sha" >&2
        exit 1
      fi
      bin_path="$tmp_dir/$asset"
    elif [[ $mode == prebuilt ]]; then
      echo "Could not download release v${version} ($asset)." >&2
      exit 1
    else
      echo "Could not download release v${version} ($asset); building from source instead." >&2
    fi
  elif [[ $mode == prebuilt ]]; then
    if (( ! have_download_tools )); then
      echo "curl and sha256sum are required to download a prebuilt backend." >&2
    else
      echo "No pinned release binary for v${version:-unknown} on $(uname -m)." >&2
    fi
    exit 1
  fi
fi

if [[ -z $bin_path ]]; then
  if ! command -v cargo >/dev/null 2>&1 || ! cargo --version >/dev/null 2>&1; then
    for dir in "$HOME/.cargo/bin" "$HOME/.local/share/mise/shims"; do
      if [[ -x "$dir/cargo" ]] && "$dir/cargo" --version >/dev/null 2>&1; then
        export PATH="$dir:$PATH"
        break
      fi
    done
  fi

  if ! command -v cargo >/dev/null 2>&1 || ! cargo --version >/dev/null 2>&1; then
    echo "Rust and Cargo are needed to build the backend from source. Install them through Omarchy’s development tools first." >&2
    exit 1
  fi
  # --locked: an update that changes Cargo.toml without the reviewed lockfile
  # fails here instead of fetching (and running build scripts of) new crates.
  # Build output stays out of the plugin folder: the shell watches that tree
  # and would reload plugins for every file cargo writes.
  export CARGO_TARGET_DIR="${XDG_CACHE_HOME:-$HOME/.cache}/omamail/target"
  cargo build --release --locked --manifest-path "$root/backend/Cargo.toml"
  bin_path="$CARGO_TARGET_DIR/release/omamail"
fi

install -Dm755 "$bin_path" "$HOME/.local/lib/omamail/omamail"
# A backend kept signed in from before runs the old build: stop it so the
# next window starts the new one.
pkill -u "$(id -u)" -xf "$HOME/.local/lib/omamail/omamail serve --linger" 2>/dev/null || true

if (( is_dev_checkout )); then
  mkdir -p "$plugins_dir"
  [[ -L $plugin_dir ]] && rm "$plugin_dir"
  rsync -a --delete --exclude .git --exclude /backend/target/ "$root/" "$plugin_dir/"
fi

install -Dm644 "$root/share/omamail.desktop" "$HOME/.local/share/applications/omamail.desktop"
# Offered for mail links; which program opens them stays your choice. Desktop
# entries know no ~, so the backend's full path is filled in here.
mailto_entry="$(<"$root/share/omamail-mailto.desktop")"
printf '%s\n' "${mailto_entry//@HOME@/"$HOME"}" > "$HOME/.local/share/applications/omamail-mailto.desktop"
if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database -q "$HOME/.local/share/applications" || true
fi
install -Dm644 "$root/share/omamail.svg" "$HOME/.local/share/icons/hicolor/scalable/apps/omamail.svg"
install -Dm644 "$root/share/omamail-watch.service" "$HOME/.config/systemd/user/omamail-watch.service"
install -Dm644 "$root/share/omamail-update-check.service" "$HOME/.config/systemd/user/omamail-update-check.service"
install -Dm644 "$root/share/omamail-update-check.timer" "$HOME/.config/systemd/user/omamail-update-check.timer"
# The update timer is enabled once; the marker keeps a timer you disabled
# disabled on later runs.
timer_marker="${XDG_STATE_HOME:-$HOME/.local/state}/omamail/update-timer-enabled"
if systemctl --user daemon-reload 2>/dev/null; then
  systemctl --user enable omamail-watch.service >/dev/null
  # Starts now if an account is already signed in; otherwise signing in starts it.
  systemctl --user restart omamail-watch.service || true
  if [[ ! -e $timer_marker ]] && systemctl --user enable --now omamail-update-check.timer >/dev/null; then
    install -Dm600 /dev/null "$timer_marker"
  fi
else
  echo "No user session bus: run 'systemctl --user enable --now omamail-watch.service omamail-update-check.timer' from your desktop session." >&2
fi

omarchy-shell shell rescanPlugins >/dev/null 2>&1 || true
sleep 1
if ! omarchy plugin enable reavann.omamail >/dev/null; then
  echo "Could not enable the plugin yet; run: omarchy plugin enable reavann.omamail" >&2
fi

if ! command -v zenity >/dev/null; then
  echo "Note: install zenity to use the attachment file picker." >&2
fi

echo "Omamail installed. Open it from the app launcher, or with: omarchy-shell shell toggle reavann.omamail '{}'"
