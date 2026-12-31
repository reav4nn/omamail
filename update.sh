#!/bin/bash
# The panel checks for updates without touching the checkout.
# Installation always shows the changes in a terminal and asks first.
# Read the entire script before running it: an update can replace this file.
{
  set -uo pipefail
  plugin_dir="$HOME/.config/omarchy/plugins/reavann.omamail"
  pause=0
  locked=0
  unset GUM_CONFIRM_TIMEOUT
  if [[ ${1:-} == --pause ]]; then
    pause=1
    shift
  fi

  finish() {
    if ((locked)); then flock -u 9; exec 9<&-; fi
    if ((pause)); then read -rp "Press Enter to close. " _; fi
    exit "$1"
  }

  # The files are in place by now, whether or not the shell comes back.
  restart() {
    omarchy restart shell || echo "Omamail is installed. To load it, run: omarchy restart shell" >&2
  }

  newer() {
    [[ $1 != "$2" ]] && printf '%s\n' "$2" "$1" | LC_ALL=C sort -VC
  }

  if [[ -L $plugin_dir || -L $plugin_dir/.git ]]; then
    echo "Update the original checkout instead of a symbolic link." >&2
    finish 1
  fi

  if [[ ${1:-} != --check ]]; then
    # Keep two terminals from reviewing or installing different updates.
    exec 9<"$plugin_dir" || finish 1
    if ! flock -n 9; then
      echo "An update is already open." >&2
      finish 1
    fi
    locked=1
  fi
  if [[ ${1:-} == --check || ${1:-} == --release ]]; then
    version_re='^(0|[1-9][0-9]{0,8})\.(0|[1-9][0-9]{0,8})\.(0|[1-9][0-9]{0,8})$'
    installed=$(jq -er '.version' "$plugin_dir/manifest.json") || finish 1
    [[ $installed =~ $version_re ]] || finish 1
    if [[ $1 == --check && -n ${2:-} && $installed != "$2" ]]; then
      echo mismatch
      finish 0
    fi
  fi

  # Match omarchy plugin update, which fetches origin HEAD. The checkout
  # can be ahead of the latest release or can track a different repository.
  if [[ -d $plugin_dir/.git && ${1:-} == --check ]]; then
    before=$(git -C "$plugin_dir" rev-parse HEAD) || finish 1
    remote=$(GIT_TERMINAL_PROMPT=0 GIT_ASKPASS=false GIT_SSH_COMMAND='ssh -o BatchMode=yes' \
      timeout --kill-after=2 15 git -C "$plugin_dir" ls-remote --exit-code origin HEAD) || finish 1
    head=${remote%%[[:space:]]*}
    [[ $head =~ ^[0-9a-f]{40}([0-9a-f]{24})?$ ]] || finish 1
    # Your own commits on top of the remote one are not an update.
    if git -C "$plugin_dir" merge-base --is-ancestor "$head" "$before" 2>/dev/null; then
      echo current
    else
      echo managed
    fi
    finish 0
  fi

  if [[ ${1:-} == --check || ${1:-} == --release ]]; then
    [[ ! -e $plugin_dir/.git ]] || finish 1
    if [[ $1 == --check ]]; then
      tag=$(curl -q -fsS --proto '=https' --max-time 15 --max-filesize 262144 \
        https://api.github.com/repos/reav4nn/omamail/releases/latest |
        jq -er 'select(.draft != true and .prerelease != true) | .tag_name | strings') || finish 1
      [[ $tag == v* && ${tag#v} =~ $version_re ]] || finish 1
      if newer "${tag#v}" "$installed"; then
        printf '%s\n' "${tag#v}"
      else
        echo current
      fi
      finish 0
    fi
    if [[ ! ${2:-} =~ $version_re ]] || ! newer "$2" "$installed"; then
      echo "No newer release selected. Check for updates again." >&2
      finish 1
    fi
  elif (($#)); then
    echo "Usage: update.sh [--pause] [--check | --release VERSION]" >&2
    finish 1
  fi

  # install.sh copies a development build without its .git directory.
  # Stage the tag elsewhere, leaving the developer's checkout alone.
  review_release() {
    local version=$1 tree="$work/release" metadata="$work/git" result
    export GIT_TERMINAL_PROMPT=0
    mkdir "$tree" || return 1
    git init --quiet --bare "$metadata" || return 1
    timeout --kill-after=5 120 git --git-dir="$metadata" fetch --quiet --depth=1 --no-tags \
      https://github.com/reav4nn/omamail.git "refs/tags/v$version" || return 1
    git -C "$tree" --git-dir="$metadata" --work-tree="$tree" checkout FETCH_HEAD -- . || return 1
    omarchy plugin validate "$tree" || return 1
    jq -e --arg version "$version" '.id == "reavann.omamail" and .version == $version' \
      "$tree/manifest.json" >/dev/null || return 1
    # install.sh picks the backend by this version.
    if ! grep -qxF "version = \"$version\"" "$tree/backend/Cargo.toml"; then
      echo "The release's plugin and backend versions differ." >&2
      return 1
    fi
    echo "Changes to the installed copy of Omamail:"
    git --no-pager diff --no-index --no-ext-diff --no-textconv --no-color -- "$plugin_dir" "$tree" | cat -v
    result=("${PIPESTATUS[@]}")
    ((result[0] <= 1 && result[1] == 0)) || return 1
    echo "This replaces the installed copy, including local edits, and restarts the shell."
    echo "Your original source checkout stays where it is."
    if ! gum confirm --default=false --timeout=0s "Install Omamail $version?"; then
      echo "Nothing was installed."
      return 0
    fi
    # The release's own script, as reviewed above: it knows every file the
    # new version needs. --prebuilt never falls back to building.
    "$tree/install.sh" --prebuilt || return 1
    restart
    echo "Omamail $version installed."
  }

  if [[ ! -d $plugin_dir/.git ]]; then
    if [[ ${1:-} != --release || -e $plugin_dir/.git ]]; then
      echo "Open About in Omamail to check for a release, or run install.sh from your updated checkout." >&2
      finish 1
    fi
    work=$(mktemp -d) || finish 1
    trap 'rm -rf -- "$work"' EXIT
    if ! review_release "$2"; then
      echo "Could not install Omamail $2. See the error above." >&2
      finish 1
    fi
    finish 0
  fi

  before="$(git -C "$plugin_dir" rev-parse HEAD)" || finish 1
  omarchy plugin update reavann.omamail
  status=$?
  after="$(git -C "$plugin_dir" rev-parse HEAD)" || finish 1
  if [[ $before == "$after" ]]; then
    if ((status != 0)); then
      echo "The update failed or was declined (see above); nothing was installed." >&2
      finish 1
    fi
    echo "Nothing was updated."
    finish 0
  fi

  if ((status != 0)); then
    # Running this again would see no new commits and build nothing.
    echo "The checkout moved but the update reported an error (see above), so nothing was built." >&2
    echo "Once it looks right, build and load it with: $plugin_dir/install.sh && omarchy restart shell" >&2
    finish 1
  fi
  if ! "$plugin_dir/install.sh"; then
    echo "The update was downloaded but installation failed; fix the error above and run $plugin_dir/install.sh." >&2
    finish 1
  fi
  restart
  echo "Omamail is up to date."
  finish 0
}
