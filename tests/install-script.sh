#!/bin/bash
# Offline tests for install.sh covering pinned release downloads, checksum
# failure handling, fallback to Cargo source builds, flag handling, and dev
# checkout guards. Runs inside isolated temporary HOME directories.
set -euo pipefail

repo_root="$(cd -P "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
install_src="$repo_root/install.sh"

case "$(uname -m)" in
  x86_64) host_arch="x86_64" ;;
  aarch64 | arm64) host_arch="aarch64" ;;
  *)
    echo "Unsupported test host architecture: $(uname -m)" >&2
    exit 1
    ;;
esac
other_arch="aarch64"
[[ $host_arch == aarch64 ]] && other_arch="x86_64"

work="$(mktemp -d)"
trap 'rm -rf -- "$work"' EXIT

unset XDG_CACHE_HOME XDG_STATE_HOME XDG_CONFIG_HOME XDG_DATA_HOME
export TMPDIR="$work"

sys_bin="$work/sys-bin"
mkdir -p "$sys_bin"
for cmd in bash dirname pwd realpath uname sed head awk sha256sum mktemp rm mkdir install rsync cat chmod cp touch grep tr cmp; do
  resolved="$(command -v "$cmd")"
  ln -s "$resolved" "$sys_bin/$cmd"
done

make_plugin_tree() {
  local dir="$1"
  local version="$2"
  mkdir -p "$dir/backend" "$dir/share/checksums"
  cp "$install_src" "$dir/install.sh"
  chmod +x "$dir/install.sh"
  cat > "$dir/manifest.json" <<EOF
{
  "schemaVersion": 1,
  "id": "reavann.omamail",
  "name": "Omamail",
  "version": "$version"
}
EOF
  cat > "$dir/backend/Cargo.toml" <<EOF
[package]
name = "omamail"
version = "$version"
edition = "2024"
EOF
  cp "$repo_root/share/omamail.desktop" \
    "$repo_root/share/omamail-mailto.desktop" \
    "$repo_root/share/omamail.svg" \
    "$repo_root/share/omamail-watch.service" \
    "$repo_root/share/omamail-update-check.service" \
    "$repo_root/share/omamail-update-check.timer" \
    "$dir/share/"
}

write_common_stubs() {
  local bin_dir="$1"
  mkdir -p "$bin_dir"
  for tool in systemctl omarchy-shell omarchy zenity sleep; do
    cat > "$bin_dir/$tool" <<'EOF'
#!/bin/bash
exit 0
EOF
    chmod +x "$bin_dir/$tool"
  done
}

write_cargo_stub() {
  local target_path="$1"
  local log_file="$2"
  local payload="$3"
  mkdir -p "$(dirname "$target_path")"
  cat > "$target_path" <<EOF
#!/bin/bash
set -euo pipefail
printf '%s\n' "\$*" >> "$log_file"
if [[ \${1:-} == --version ]]; then
  echo "cargo 1.89.0"
  exit 0
fi
if [[ \${1:-} == build ]]; then
  out_dir="\${CARGO_TARGET_DIR:?}/release"
  mkdir -p "\$out_dir"
  printf '%s' "$payload" > "\$out_dir/omamail"
  chmod 0755 "\$out_dir/omamail"
  exit 0
fi
exit 1
EOF
  chmod +x "$target_path"
}

pass=0
fail() {
  echo "FAIL: $*" >&2
  exit 1
}

ok() {
  pass=$((pass + 1))
  echo "ok $pass - $*"
}

# 1. Prebuilt happy path without cargo
t="$work/t1"
mkdir -p "$t/home/.config/omarchy/plugins" "$t/stub"
plugin="$t/home/.config/omarchy/plugins/reavann.omamail"
make_plugin_tree "$plugin" "1.3.2"
write_common_stubs "$t/stub"

prebuilt_payload="prebuilt-binary-v1.3.2"
printf '%s' "$prebuilt_payload" > "$t/payload"
host_sha="$(sha256sum "$t/payload" | awk '{ print $1 }')"
other_sha="$(printf 'other-%s' "$other_arch" | sha256sum | awk '{ print $1 }')"
cat > "$plugin/share/checksums/v1.3.2.sha256" <<EOF
$other_sha  omamail-${other_arch}-linux
$host_sha  omamail-${host_arch}-linux
EOF

cat > "$t/stub/curl" <<EOF
#!/bin/bash
set -euo pipefail
out=""
url=""
expected_url="https://github.com/reav4nn/omamail/releases/download/v1.3.2/omamail-${host_arch}-linux"
saw_proto=0
saw_redir=0
saw_tls=0
while ((\$# > 0)); do
  case "\$1" in
    --proto) [[ \${2:-} == "=https" ]] && saw_proto=1; shift 2 ;;
    --proto-redir) [[ \${2:-} == "=https" ]] && saw_redir=1; shift 2 ;;
    --tlsv1.3) saw_tls=1; shift ;;
    -o) out="\${2:-}"; shift 2 ;;
    https://*) url="\$1"; shift ;;
    *) shift ;;
  esac
done
(( saw_proto && saw_redir && saw_tls )) || { echo "missing tls flags" >&2; exit 2; }
[[ \$url == "\$expected_url" ]] || { echo "bad url: \$url" >&2; exit 2; }
cp "$t/payload" "\$out"
EOF
chmod +x "$t/stub/curl"

HOME="$t/home" PATH="$t/stub:$sys_bin" "$plugin/install.sh" >"$t/out" 2>"$t/err" \
  || fail "t1 prebuilt install exited non-zero: $(cat "$t/err")"
[[ -x "$t/home/.local/lib/omamail/omamail" ]] || fail "t1 binary not installed"
cmp -s "$t/payload" "$t/home/.local/lib/omamail/omamail" || fail "t1 installed binary differs"
mailto="$t/home/.local/share/applications/omamail-mailto.desktop"
grep -qxF "Exec=\"$t/home/.local/lib/omamail/omamail\" compose %u" "$mailto" || fail "t1 mail link handler does not run the backend"
grep -qxF "MimeType=x-scheme-handler/mailto;" "$mailto" || fail "t1 mail link handler takes no mail links"
[[ ! -e "$t/home/.config/mimeapps.list" ]] || fail "t1 changed the default mail program"
ok "prebuilt download verifies checksum and installs without cargo"

# 2. Checksum mismatch hard-fails without source fallback
t="$work/t2"
mkdir -p "$t/home/.config/omarchy/plugins" "$t/stub"
plugin="$t/home/.config/omarchy/plugins/reavann.omamail"
make_plugin_tree "$plugin" "1.3.2"
write_common_stubs "$t/stub"
write_cargo_stub "$t/stub/cargo" "$t/cargo.log" "source-binary"
printf '%s  omamail-%s-linux\n' "$host_sha" "$host_arch" > "$plugin/share/checksums/v1.3.2.sha256"
cat > "$t/stub/curl" <<'EOF'
#!/bin/bash
set -euo pipefail
out=""
while (($# > 0)); do
  case "$1" in
    -o) out="$2"; shift 2 ;;
    *) shift ;;
  esac
done
printf 'tampered-bytes' > "$out"
EOF
chmod +x "$t/stub/curl"

if HOME="$t/home" PATH="$t/stub:$sys_bin" "$plugin/install.sh" >"$t/out" 2>"$t/err"; then
  fail "t2 expected checksum mismatch failure"
fi
grep -q "Checksum mismatch" "$t/err" || fail "t2 missing checksum error message"
[[ ! -e "$t/home/.local/lib/omamail/omamail" ]] || fail "t2 installed binary on mismatch"
[[ ! -e "$t/cargo.log" ]] || fail "t2 fell back to cargo on checksum mismatch"
ok "checksum mismatch fails closed without installing or falling back to cargo"

# 3. Download failure falls back to source build
t="$work/t3"
mkdir -p "$t/home/.config/omarchy/plugins" "$t/stub"
plugin="$t/home/.config/omarchy/plugins/reavann.omamail"
make_plugin_tree "$plugin" "1.3.2"
write_common_stubs "$t/stub"
write_cargo_stub "$t/stub/cargo" "$t/cargo.log" "source-fallback-binary"
printf '%s  omamail-%s-linux\n' "$host_sha" "$host_arch" > "$plugin/share/checksums/v1.3.2.sha256"
cat > "$t/stub/curl" <<'EOF'
#!/bin/bash
exit 22
EOF
chmod +x "$t/stub/curl"

HOME="$t/home" PATH="$t/stub:$sys_bin" "$plugin/install.sh" >"$t/out" 2>"$t/err" \
  || fail "t3 fallback to source build failed: $(cat "$t/err")"
grep -q "build --release --locked --manifest-path" "$t/cargo.log" || fail "t3 cargo did not build locked"
[[ "$(cat "$t/home/.local/lib/omamail/omamail")" == "source-fallback-binary" ]] || fail "t3 wrong binary installed"
ok "download failure falls back to locked cargo build"

# 4. --prebuilt fails on download error without source fallback
t="$work/t4"
mkdir -p "$t/home/.config/omarchy/plugins" "$t/stub"
plugin="$t/home/.config/omarchy/plugins/reavann.omamail"
make_plugin_tree "$plugin" "1.3.2"
write_common_stubs "$t/stub"
write_cargo_stub "$t/stub/cargo" "$t/cargo.log" "source-binary"
printf '%s  omamail-%s-linux\n' "$host_sha" "$host_arch" > "$plugin/share/checksums/v1.3.2.sha256"
cat > "$t/stub/curl" <<'EOF'
#!/bin/bash
exit 22
EOF
chmod +x "$t/stub/curl"

if HOME="$t/home" PATH="$t/stub:$sys_bin" "$plugin/install.sh" --prebuilt >"$t/out" 2>"$t/err"; then
  fail "t4 --prebuilt should fail when download fails"
fi
[[ ! -e "$t/cargo.log" ]] || fail "t4 --prebuilt invoked cargo"
[[ ! -e "$t/home/.local/lib/omamail/omamail" ]] || fail "t4 --prebuilt installed binary"
ok "--prebuilt refuses source fallback on download failure"

# 5. --source skips download even when checksum file exists
t="$work/t5"
mkdir -p "$t/home/.config/omarchy/plugins" "$t/stub"
plugin="$t/home/.config/omarchy/plugins/reavann.omamail"
make_plugin_tree "$plugin" "1.3.2"
write_common_stubs "$t/stub"
write_cargo_stub "$t/stub/cargo" "$t/cargo.log" "forced-source-binary"
printf '%s  omamail-%s-linux\n' "$host_sha" "$host_arch" > "$plugin/share/checksums/v1.3.2.sha256"
cat > "$t/stub/curl" <<EOF
#!/bin/bash
touch "$t/curl.called"
exit 99
EOF
chmod +x "$t/stub/curl"

HOME="$t/home" PATH="$t/stub:$sys_bin" "$plugin/install.sh" --source >"$t/out" 2>"$t/err" \
  || fail "t5 --source failed: $(cat "$t/err")"
[[ ! -e "$t/curl.called" ]] || fail "t5 --source invoked curl"
grep -q "build --release --locked" "$t/cargo.log" || fail "t5 --source did not invoke cargo"
[[ "$(cat "$t/home/.local/lib/omamail/omamail")" == "forced-source-binary" ]] || fail "t5 wrong binary"
ok "--source skips download and builds from source"

# 6. Cargo discovery in $HOME/.cargo/bin when omitted from PATH
t="$work/t6"
mkdir -p "$t/home/.config/omarchy/plugins" "$t/stub"
plugin="$t/home/.config/omarchy/plugins/reavann.omamail"
make_plugin_tree "$plugin" "1.3.2"
write_common_stubs "$t/stub"
write_cargo_stub "$t/home/.cargo/bin/cargo" "$t/cargo.log" "home-cargo-binary"

HOME="$t/home" PATH="$t/stub:$sys_bin" "$plugin/install.sh" --source >"$t/out" 2>"$t/err" \
  || fail "t6 home cargo discovery failed: $(cat "$t/err")"
grep -q "build --release --locked" "$t/cargo.log" || fail "t6 cargo not discovered"
[[ "$(cat "$t/home/.local/lib/omamail/omamail")" == "home-cargo-binary" ]] || fail "t6 wrong binary"
ok "discovers cargo in ~/.cargo/bin when missing from PATH"

# 7. Missing cargo when source build is needed
t="$work/t7"
mkdir -p "$t/home/.config/omarchy/plugins" "$t/stub"
plugin="$t/home/.config/omarchy/plugins/reavann.omamail"
make_plugin_tree "$plugin" "1.3.2"
write_common_stubs "$t/stub"

if HOME="$t/home" PATH="$t/stub:$sys_bin" "$plugin/install.sh" >"$t/out" 2>"$t/err"; then
  fail "t7 should fail without checksum file and cargo"
fi
grep -q "Rust and Cargo are needed to build the backend from source" "$t/err" || fail "t7 missing cargo error message"
ok "missing cargo fails with a clear message when source build is required"

# 8. Dev checkout refuses before overwriting binary if $plugin_dir/.git exists,
#    and otherwise defaults to building from local source and syncing plugin files
t="$work/t8"
mkdir -p "$t/home/.config/omarchy/plugins/reavann.omamail/.git" "$t/home/.local/lib/omamail" "$t/dev" "$t/stub"
make_plugin_tree "$t/dev" "1.3.2"
write_common_stubs "$t/stub"
write_cargo_stub "$t/stub/cargo" "$t/cargo.log" "dev-source-binary"
printf '%s  omamail-%s-linux\n' "$host_sha" "$host_arch" > "$t/dev/share/checksums/v1.3.2.sha256"
cat > "$t/stub/curl" <<EOF
#!/bin/bash
touch "$t/curl.called"
exit 99
EOF
chmod +x "$t/stub/curl"
printf 'keep-me' > "$t/home/.local/lib/omamail/omamail"

if HOME="$t/home" PATH="$t/stub:$sys_bin" "$t/dev/install.sh" >"$t/out" 2>"$t/err"; then
  fail "t8a expected refusal when plugin_dir/.git exists"
fi
grep -q "omarchy plugin add" "$t/err" || fail "t8a missing refusal message"
[[ "$(cat "$t/home/.local/lib/omamail/omamail")" == "keep-me" ]] || fail "t8a overwrote existing binary before refusing"
[[ ! -e "$t/cargo.log" ]] || fail "t8a ran cargo before checking plugin_dir/.git"

rm -rf "$t/home/.config/omarchy/plugins/reavann.omamail"
HOME="$t/home" PATH="$t/stub:$sys_bin" "$t/dev/install.sh" >"$t/out" 2>"$t/err" \
  || fail "t8b dev checkout install failed: $(cat "$t/err")"
[[ ! -e "$t/curl.called" ]] || fail "t8b dev checkout called curl instead of building local source"
grep -q "build --release --locked" "$t/cargo.log" || fail "t8b dev checkout did not build from source"
[[ "$(cat "$t/home/.local/lib/omamail/omamail")" == "dev-source-binary" ]] || fail "t8b wrong dev binary"
[[ -f "$t/home/.config/omarchy/plugins/reavann.omamail/manifest.json" ]] || fail "t8b did not sync plugin files"
ok "dev checkout guards installed git checkout early and defaults to source build"
