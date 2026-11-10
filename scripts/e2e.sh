#!/usr/bin/env bash
# End-to-end test of spec 2611.0006 (L1–L6) through the command-line actions of spec 2611.0007.
#
# It changes the real environment: it installs ~/Applications/Synonym.app, registers the File
# Provider domain "synonym" with the test account, and writes one folder /mydrive/hm-test-<16 hex>/
# on the NAS. Before it exits it deletes that folder (NAS recycle bin) and signs out, which removes
# the domain, the keychain item and the store. Other File Provider domains are only compared.
#
# Credentials: HM_TEST_ENV_FILE (default: .env in the repository root), a mode-600 file with
# HM_TEST_ACCOUNT, HM_TEST_PASSWORD, HM_TEST_BASE_URL and HM_TEST_CERT_SHA256. They are never printed.
set -uo pipefail

repo="$(cd "$(dirname "$0")/.." && pwd)"
env_file="${HM_TEST_ENV_FILE:-$repo/.env}"
team=5Q458ND242
host_id=tech.radiw.synonym
extension_id="$host_id.fileprovider"
app_group="$team.$host_id"
group="$HOME/Library/Group Containers/$app_group"
result_file="$group/cli-result.txt"
dev_credentials="$group/dev-credentials.env"
cloud="$HOME/Library/CloudStorage"
derived="$repo/build/DerivedData"
built_app="$derived/Build/Products/Debug/Synonym.app"
app="$HOME/Applications/Synonym.app"
helper="$repo/core/target/release/e2e-drive"
lsregister=/System/Library/Frameworks/CoreServices.framework/Versions/A/Frameworks/LaunchServices.framework/Versions/A/Support/lsregister
work="$repo/build/e2e"
hostapp_seconds=420
appear_seconds=60
listable_seconds=30
refresh_seconds=15
mib=1048576

account=""
password=""
base_url=""
cert_sha256=""
domain=""
folder=""
folder_created=false
signed_in=false
blocked=false
finishing=false
other_before=""
teardown_done=false

fail() {
  echo "FAIL $1: $2"
  $finishing || exit 1
}

pass() {
  echo "PASS $1"
}

# Runs a command, killing it after $1 seconds; returns 124 on timeout.
with_timeout() {
  local seconds=$1
  shift
  "$@" &
  local pid=$! ticks=0
  while kill -0 "$pid" 2>/dev/null; do
    if ((ticks >= seconds * 10)); then
      kill "$pid" 2>/dev/null
      wait "$pid" 2>/dev/null
      return 124
    fi
    sleep 0.1
    ((ticks++))
  done
  wait "$pid"
}

# Reads only the four keys; the file is data, never sourced.
load_credentials() {
  local key value
  [[ -f $env_file ]] || fail setup "no credentials file (set HM_TEST_ENV_FILE)"
  while IFS='=' read -r key value; do
    value="${value%$'\r'}"
    value="${value#\"}"
    value="${value%\"}"
    case "$key" in
      HM_TEST_ACCOUNT) account=$value ;;
      HM_TEST_PASSWORD) password=$value ;;
      HM_TEST_BASE_URL) base_url=$value ;;
      HM_TEST_CERT_SHA256) cert_sha256=$value ;;
    esac
  done < "$env_file"
  [[ -n $account && -n $password && -n $base_url && -n $cert_sha256 ]] ||
    fail setup "the credentials file lacks one of the four HM_TEST_* keys"
}

# The Drive API side; the credentials reach only this process.
drive() {
  HM_TEST_ACCOUNT="$account" HM_TEST_PASSWORD="$password" HM_TEST_BASE_URL="$base_url" \
    HM_TEST_CERT_SHA256="$cert_sha256" with_timeout 300 "$helper" "$@"
}

# Runs one command-line action of the HostApp and prints its result line.
# A running instance would not receive the arguments, so each action waits for the app to exit.
hostapp() {
  local action=$1 waited=0
  rm -f "$result_file"
  wait_for_app_exit
  with_timeout "$hostapp_seconds" open -W -a "$app" --args "--$action" > /dev/null 2>&1
  while [[ ! -f $result_file ]] && ((waited < hostapp_seconds * 10)); do
    sleep 0.1
    ((waited++))
  done
  wait_for_app_exit
  cat "$result_file" 2>/dev/null
}

wait_for_app_exit() {
  local ticks=0
  while pgrep -x Synonym > /dev/null && ((ticks < 300)); do
    sleep 0.1
    ((ticks++))
  done
}

other_domains() {
  {
    fileproviderctl dump 2>/dev/null | grep -E 'file-provider-domain-id:' | sed -E 's/^[[:space:]]+//' | grep -v "$host_id"
    find "$cloud" -mindepth 1 -maxdepth 1 ! -name 'Synonym-*' 2>/dev/null
  } | LC_ALL=C sort -u
}

domain_is_registered() {
  fileproviderctl dump "$extension_id/synonym" 2>/dev/null | grep '^domain:' > /dev/null
}

listable_within() {
  local path=$1 deadline=$((SECONDS + $2))
  while ((SECONDS < deadline)); do
    with_timeout 10 ls "$path" > /dev/null 2>&1 && return 0
    sleep 1
  done
  return 1
}

sha256_of() {
  shasum -a 256 "$1" | cut -d' ' -f1
}

finish() {
  local status=$? line other_after
  trap - EXIT
  finishing=true
  rm -f "$dev_credentials"
  if $folder_created; then
    drive rmdir "$folder" || { echo "FAIL L6: cannot delete $folder"; status=1; }
  fi
  if $signed_in && ! $blocked; then
    line=$(hostapp sign-out)
    [[ $line == "OK sign-out keychain=absent" ]] || { echo "FAIL L6: sign-out answered <$line>"; status=1; }
  fi
  if [[ -n $other_before ]]; then
    other_after=$(other_domains)
    if [[ $other_before != "$other_after" ]]; then
      echo "FAIL other-domains: $(diff <(echo "$other_before") <(echo "$other_after") | grep '^[<>]' | tr '\n' ' ')"
      status=1
    else
      echo "NOTE other File Provider domains are unchanged"
    fi
  fi
  if $teardown_done && ((status == 0)); then
    echo "teardown: OK"
  fi
  exit "$status"
}

build() {
  mkdir -p "$work"
  "$repo/scripts/build-core.sh" > "$work/build-core.log" 2>&1 || { tail -20 "$work/build-core.log"; fail build "build-core.sh failed"; }
  (cd "$repo" && xcodegen generate --quiet) || fail build "xcodegen generate failed"
  rm -rf "$derived"
  if ! xcodebuild -project "$repo/Synonym.xcodeproj" -scheme Synonym -configuration Debug -derivedDataPath "$derived" \
    -allowProvisioningUpdates -allowProvisioningDeviceRegistration DEVELOPMENT_TEAM="$team" build > "$work/xcodebuild.log" 2>&1; then
    grep -E 'error:' "$work/xcodebuild.log" | sort -u
    fail build "xcodebuild failed"
  fi
}

# The app must not be in a hidden folder, or System Settings does not list its extension.
install_app() {
  local installed_id
  if pgrep -x Synonym > /dev/null; then
    osascript -e 'quit app "Synonym"' > /dev/null 2>&1
    wait_for_app_exit
  fi
  if [[ -e $app ]]; then
    installed_id=$(/usr/libexec/PlistBuddy -c "Print :CFBundleIdentifier" "$app/Contents/Info.plist" 2>/dev/null)
    [[ $installed_id == "$host_id" ]] || fail install "refusing to replace $app: its bundle id is <$installed_id>"
    rm -rf "$app"
  fi
  mkdir -p "$(dirname "$app")"
  ditto "$built_app" "$app" || fail install "cannot copy Synonym.app to $app"
  "$lsregister" -u "$built_app"
  "$lsregister" -f "$app" || fail install "lsregister -f $app failed"
}

# A previous run may have left an account or a domain behind.
clean_start() {
  local status
  status=$(hostapp status)
  [[ $status == "OK status "* ]] || fail setup "status answered <$status>"
  if [[ $status != *"account=absent domain=absent"* ]]; then
    echo "NOTE leftover from an earlier run: ${status#OK status }"
    status=$(hostapp sign-out)
    [[ $status == "OK sign-out keychain=absent" ]] || fail setup "sign-out of the leftover answered <$status>"
  fi
  if fileproviderctl dump "$extension_id/spike" 2>/dev/null | grep '^domain:' > /dev/null; then
    echo "NOTE the old spike domain exists; the menu-bar app removes it when it starts"
  fi
}

sign_in() {
  local line
  (umask 077 && printf 'HM_TEST_ACCOUNT=%s\nHM_TEST_PASSWORD=%s\nHM_TEST_BASE_URL=%s\nHM_TEST_CERT_SHA256=%s\n' \
    "$account" "$password" "$base_url" "$cert_sha256" > "$dev_credentials")
  signed_in=true
  line=$(hostapp dev-sign-in)
  [[ ! -e $dev_credentials ]] || fail L1 "dev-credentials.env still exists after --dev-sign-in"
  case "$line" in
    "OK dev-sign-in "*) echo "NOTE registration: ${line#OK dev-sign-in }" ;;
    "ERROR dev-sign-in user-disabled")
      blocked=true
      cat <<EOF
BLOCKED user-disabled
macOS registered the domain "synonym" as disabled. The domain and the test account stay in place so
that the switch is visible. To continue:
  1. Turn on "Synonym" in System Settings > General > Login Items & Extensions > File Providers.
  2. Check that "fileproviderctl dump $extension_id/synonym" no longer shows user-disabled.
  3. Run this script again (it signs out the leftover first).
To undo instead: open -W -a "$app" --args --sign-out
EOF
      exit 2
      ;;
    "ERROR dev-sign-in LocalNetworkDenied")
      cat <<EOF
BLOCKED local-network
macOS denies Synonym the local network. Allow it in System Settings > Privacy & Security >
Local Network, then run this script again.
EOF
      exit 2
      ;;
    *) fail L1 "dev-sign-in answered <$line>" ;;
  esac
}

scenario_l1() {
  local line expected actual
  line=$(hostapp domain-path)
  [[ $line == "OK domain-path "* ]] || fail L1 "domain-path answered <$line>"
  domain=${line#OK domain-path }
  [[ $(dirname "$domain") == "$cloud" ]] || fail L1 "domain folder is not directly in ~/Library/CloudStorage"
  listable_within "$domain" "$listable_seconds" || fail L1 "${domain/#$HOME/~} was not listable within ${listable_seconds}s"
  drive views > "$work/views" || fail L1 "cannot list the views"
  expected=$(LC_ALL=C sort "$work/views")
  actual=$(with_timeout 30 ls -1 "$domain" | LC_ALL=C sort)
  [[ $actual == "$expected" ]] || fail L1 "the domain folder does not list exactly the $(wc -l < "$work/views" | tr -d ' ') views"
  echo "NOTE L1 domain folder: ${domain/#$HOME/~}"
  pass L1
}

wait_for_file() {
  local path=$1 deadline=$((SECONDS + appear_seconds))
  while ((SECONDS < deadline)); do
    with_timeout 10 ls "$(dirname "$path")" > /dev/null 2>&1 && [[ -f $path ]] && return 0
    sleep 2
  done
  return 1
}

scenario_l2() {
  local line placeholder
  folder="hm-test-$(openssl rand -hex 8)"
  drive mkdir "$folder" || fail L2 "cannot create the test folder"
  folder_created=true
  head -c $((5 * mib)) /dev/urandom > "$work/l2.bin"
  drive upload "$folder" "$work/l2.bin" l2.bin > /dev/null || fail L2 "cannot upload l2.bin"
  line=$(hostapp poll)
  [[ $line == "OK poll journal_added="* ]] || fail L2 "poll answered <$line>"
  placeholder="$domain/My Drive/$folder/l2.bin"
  wait_for_file "$placeholder" || fail L2 "l2.bin did not appear in Finder within ${appear_seconds}s"
  # shellcheck disable=SC2010
  ls -lO "$placeholder" | grep dataless > /dev/null || fail L2 "l2.bin is not dataless before reading"
  [[ $(stat -f %z "$placeholder") == $((5 * mib)) ]] || fail L2 "l2.bin does not declare 5 MiB"
  with_timeout 60 cat "$placeholder" > "$work/l2.read" || fail L2 "cannot read l2.bin"
  [[ $(sha256_of "$work/l2.read") == $(sha256_of "$work/l2.bin") ]] || fail L2 "l2.bin content differs"
  pass L2
}

# Prints "<file_id> <size>" of a name in the test folder, or nothing.
remote_entry() {
  drive ls "$folder" | awk -F '\t' -v name="$1" '$2 == name { print $1, $3 }'
}

wait_for_remote() {
  local name=$1 deadline=$((SECONDS + appear_seconds)) entry
  while ((SECONDS < deadline)); do
    entry=$(remote_entry "$name")
    [[ -n $entry ]] && { echo "$entry"; return 0; }
    sleep 2
  done
  return 1
}

wait_for_remote_gone() {
  local name=$1 deadline=$((SECONDS + appear_seconds))
  while ((SECONDS < deadline)); do
    [[ -z $(remote_entry "$name") ]] && return 0
    sleep 2
  done
  return 1
}

l3_id=""

scenario_l3() {
  local local_dir="$domain/My Drive/$folder" entry
  head -c $((256 * 1024)) /dev/urandom > "$work/l3.bin"
  cp "$work/l3.bin" "$local_dir/l3.bin" || fail L3 "cannot write l3.bin in Finder"
  entry=$(wait_for_remote l3.bin) || fail L3 "l3.bin did not reach the NAS within ${appear_seconds}s"
  l3_id=${entry%% *}
  [[ ${entry##* } == $((256 * 1024)) ]] || fail L3 "l3.bin has the wrong size on the NAS"
  drive cat "$folder" l3.bin "$work/l3.remote" || fail L3 "cannot download l3.bin"
  cmp -s "$work/l3.bin" "$work/l3.remote" || fail L3 "l3.bin content differs on the NAS"
  pass L3
}

scenario_l4() {
  local local_dir="$domain/My Drive/$folder" entry
  mv "$local_dir/l3.bin" "$local_dir/l4.bin" || fail L4 "cannot rename in Finder"
  entry=$(wait_for_remote l4.bin) || fail L4 "the new name did not reach the NAS within ${appear_seconds}s"
  [[ ${entry%% *} == "$l3_id" ]] || fail L4 "the renamed file has a new file_id"
  wait_for_remote_gone l3.bin || fail L4 "the old name is still listed"
  rm "$local_dir/l4.bin" || fail L4 "cannot delete in Finder"
  wait_for_remote_gone l4.bin || fail L4 "the deleted file is still listed after ${appear_seconds}s"
  pass L4
}

scenario_l5() {
  local line added deadline expected
  head -c $((5 * mib)) /dev/urandom > "$work/l5.bin"
  drive upload "$folder" "$work/l5.bin" l2.bin > /dev/null || fail L5 "cannot upload the new version"
  line=$(hostapp poll)
  [[ $line == "OK poll journal_added="* ]] || fail L5 "poll answered <$line>"
  added=${line#OK poll journal_added=}
  ((added >= 1)) || fail L5 "poll found no change (journal_added=$added)"
  expected=$(sha256_of "$work/l5.bin")
  deadline=$((SECONDS + refresh_seconds))
  while ((SECONDS < deadline)); do
    if with_timeout 30 cat "$domain/My Drive/$folder/l2.bin" > "$work/l5.read" 2>/dev/null &&
      [[ $(sha256_of "$work/l5.read") == "$expected" ]]; then
      echo "NOTE L5 journal_added=$added"
      pass L5
      return
    fi
    sleep 2
  done
  fail L5 "Finder did not show the new content within ${refresh_seconds}s"
}

scenario_l6() {
  local line
  drive rmdir "$folder" || fail L6 "cannot delete the test folder"
  folder_created=false
  line=$(hostapp sign-out)
  signed_in=false
  [[ $line == "OK sign-out keychain=absent" ]] || fail L6 "sign-out answered <$line>"
  ! domain_is_registered || fail L6 "the domain is still in fileproviderctl dump"
  [[ ! -e $domain ]] || fail L6 "${domain/#$HOME/~} still exists"
  teardown_done=true
  pass L6
}

main() {
  load_credentials
  [[ $(stat -f %Lp "$env_file") == 600 ]] || fail setup "the credentials file must be mode 600"
  mkdir -p "$work"
  (cd "$repo/core" && PATH="/opt/homebrew/opt/rustup/bin:$PATH" cargo build --quiet --release -p syn-ffi --features e2e --bin e2e-drive) ||
    fail setup "cannot build e2e-drive"
  drive views > /dev/null || fail setup "the Drive API pre-flight failed; nothing was changed"
  other_before=$(other_domains)
  trap finish EXIT
  build
  install_app
  clean_start
  sign_in
  scenario_l1
  scenario_l2
  scenario_l3
  scenario_l4
  scenario_l5
  scenario_l6
}

main
