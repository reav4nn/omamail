#!/bin/bash
# Exercise both installation layouts with a local release and no desktop.
set -euo pipefail
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
export GIT_CONFIG_GLOBAL="$work/gitconfig"
export HOME="$work/home with spaces" PATH="$work/bin:$PATH"
plugin="$HOME/.config/omarchy/plugins/reavann.omamail"
mkdir -p "$plugin" "$work/bin"
cp update.sh "$plugin"
printf '{"version":"1.8.0"}\n' > "$plugin/manifest.json"
cat > "$work/bin/curl" <<'SH'
#!/bin/bash
[[ ${!#} == https://api.github.com/repos/reav4nn/omamail/releases/latest ]] || exit 9
[[ $RELEASE != offline ]] || exit 22
printf '%s\n' "$RELEASE"
SH
cat > "$work/bin/omarchy" <<'SH'
#!/bin/bash
printf '%s\n' "$*" >> "$HOME/commands"
[[ ! -v GUM_CONFIRM_TIMEOUT ]] || exit 1
case "$*" in
  'plugin validate '*) exit 0 ;;
  'plugin update reavann.omamail') exit 0 ;;
  'restart shell') [[ ! -e "$HOME/slow" ]]; exit ;;
  *) exit 1 ;;
esac
SH
cat > "$work/bin/gum" <<'SH'
#!/bin/bash
[[ ! -v GUM_CONFIRM_TIMEOUT && $1 == confirm && $2 == --default=false && $3 == --timeout=0s && $ACCEPT == yes ]]
SH
chmod +x "$work/bin/"*
export GUM_CONFIRM_TIMEOUT=1s
export RELEASE='{"tag_name":"v1.10.2"}'
check() { "$plugin/update.sh" --check; }
[[ $(check) == 1.10.2 ]]
[[ $("$plugin/update.sh" --check 1.7.9) == mismatch ]]
[[ $(RELEASE='{"tag_name":"v1.8.0"}' check) == current ]]
[[ $(RELEASE='{"tag_name":"v1.7.9"}' check) == current ]]
for bad in offline '{}' '{"tag_name":"v2.0.0-rc1"}' '{"tag_name":"v1.9.0;id"}' '{"tag_name":"v1.9.0","draft":true}'; do
  if RELEASE="$bad" check; then exit 1; fi
done
[[ ! -e "$HOME/commands" ]]
echo 'ok - checking a release is read-only, compares numeric versions and rejects bad replies'

# A copy made by install.sh has no .git. Keep its original source untouched.
repo="$work/release"
git init -q "$repo"
printf '{"version":"1.10.2","id":"reavann.omamail"}\n' > "$repo/manifest.json"
mkdir "$repo/backend"
printf 'version = "1.10.2"\n' > "$repo/backend/Cargo.toml"
printf '%s\n' '#!/bin/bash' 'echo "install $*" >> "$HOME/commands"' '[[ ! -e "$HOME/broken" ]]' > "$repo/install.sh"
printf '%s\n' '#!/bin/bash' 'echo "old installer" >> "$HOME/commands"' > "$plugin/install.sh"
chmod +x "$repo/install.sh" "$plugin/install.sh"
git -C "$repo" add .
git -C "$repo" -c user.name=test -c user.email=test@example.test -c commit.gpgsign=false commit -qm release
git -C "$repo" tag v1.10.2
git config --global "url.file://$repo.insteadOf" https://github.com/reav4nn/omamail.git
export GIT_ALLOW_PROTOCOL=file
ACCEPT=no "$plugin/update.sh" --release 1.10.2 > "$work/output"
grep -q '1.10.2' "$work/output"
if grep -Eq '^(install|restart)' "$HOME/commands"; then exit 1; fi
if flock "$plugin" "$plugin/update.sh" --release 1.10.2 2>/dev/null; then exit 1; fi
# A download that fails its check leaves the running shell alone.
touch "$HOME/broken"
if ACCEPT=yes "$plugin/update.sh" --release 1.10.2 > "$work/output" 2>&1; then exit 1; fi
if grep -qx 'restart shell' "$HOME/commands"; then exit 1; fi
rm "$HOME/broken" "$HOME/commands"
ACCEPT=yes "$plugin/update.sh" --release 1.10.2 > "$work/output"
grep -qx 'install --prebuilt' "$HOME/commands"
grep -qx 'restart shell' "$HOME/commands"
if grep -qx 'old installer' "$HOME/commands"; then exit 1; fi
# The shell may be slow to come back; the update is installed all the same.
touch "$HOME/slow"
ACCEPT=yes "$plugin/update.sh" --release 1.10.2 > "$work/output" 2>&1
grep -q 'To load it, run: omarchy restart shell' "$work/output"
rm "$HOME/slow"
# A backend of another version is refused before anything is asked.
printf 'version = "1.10.1"\n' > "$repo/backend/Cargo.toml"
printf '{"version":"1.10.3","id":"reavann.omamail"}\n' > "$repo/manifest.json"
git -C "$repo" -c user.name=test -c user.email=test@example.test -c commit.gpgsign=false commit -qam mismatch
git -C "$repo" tag v1.10.3
if ACCEPT=yes "$plugin/update.sh" --release 1.10.3 > "$work/output" 2>&1; then exit 1; fi
grep -q 'versions differ' "$work/output"
[[ $(grep -c '^install' "$HOME/commands") == 2 ]]
if "$plugin/update.sh" --release '1.10.2;exit' 2>/dev/null; then exit 1; fi
if "$plugin/update.sh" --release 1.7.9 2>/dev/null; then exit 1; fi
echo 'ok - source installs require a newer release and explicit approval'

git init -q "$plugin"
git -C "$plugin" remote add origin "$repo"
git -C "$plugin" fetch -q origin HEAD
git -C "$plugin" reset -q --soft FETCH_HEAD
[[ $(RELEASE=offline check) == current ]]
# A commit of your own on top is not an update.
git -C "$plugin" -c user.name=test -c user.email=test@example.test -c commit.gpgsign=false commit --allow-empty -qm mine
[[ $(RELEASE=offline check) == current ]]
git -C "$plugin" reset -q --soft FETCH_HEAD
git -C "$repo" -c user.name=test -c user.email=test@example.test -c commit.gpgsign=false commit --allow-empty -qm new
[[ $(RELEASE=offline check) == managed ]]
if "$plugin/update.sh" --release 1.10.2; then exit 1; fi
"$plugin/update.sh" > "$work/output"
grep -qx 'plugin update reavann.omamail' "$HOME/commands"
[[ $(grep -c '^install' "$HOME/commands") == 2 ]]
echo 'ok - a managed install uses the interactive Omarchy updater'
