#!/usr/bin/env bash
# End-to-end test of spec 2611.0006 (its live scenarios) and spec 2611.0008 (its live scenarios) through the
# command-line actions of spec 2611.0007.
#
# It changes the real environment: it installs the Debug app (Synonym Dev, tech.radiw.synonym.dev,
# its own App Group and keychain group) as ~/Applications/Synonym.app, registers its File Provider
# domain "synonym" with the test account, and writes one folder /mydrive/hm-test-<16 hex>/ on the
# NAS. The release app in /Applications and its account are not touched. From "Rust reaches the NAS
# through the relay" to "Serve mode ends cleanly without leaks" a
# `--serve` instance of the app runs the extension's relay. Before it exits it stops that instance,
# deletes the folder (NAS recycle bin) and signs out, which removes the domain, the keychain item
# and the store. Other File Provider domains are only compared.
#
# Credentials: HM_TEST_ENV_FILE (default: .env in the repository root), a mode-600 file with
# HM_TEST_ACCOUNT, HM_TEST_PASSWORD, HM_TEST_BASE_URL and HM_TEST_CERT_SHA256. They are never
# printed, and neither are the relay token or any address.
set -uo pipefail

repo="$(cd "$(dirname "$0")/.." && pwd)"
env_file="${HM_TEST_ENV_FILE:-$repo/.env}"
team=5Q458ND242
host_id=tech.radiw.synonym.dev
extension_id="$host_id.fileprovider"
app_group="$team.$host_id"
group="$HOME/Library/Group Containers/$app_group"
result_file="$group/cli-result.txt"
dev_credentials="$group/dev-credentials.env"
relay_file="$group/relay.json"
serve_log="$group/serve-log.txt"
cloud="$HOME/Library/CloudStorage"
derived="$repo/build/DerivedData"
built_app="$derived/Build/Products/Debug/Synonym.app"
app="$HOME/Applications/Synonym.app"
executable="$app/Contents/MacOS/Synonym"
serve_pattern="^$executable --serve"
helper="$repo/core/target/release/e2e-drive"
lsregister=/System/Library/Frameworks/CoreServices.framework/Versions/A/Frameworks/LaunchServices.framework/Versions/A/Support/lsregister
work="$repo/build/e2e"
extension_log="$work/extension.log"
bench="$work/bench.bin"
hostapp_seconds=420
appear_seconds=60
listable_seconds=30
refresh_seconds=15
serve_seconds=30
stop_seconds=10
mib=1048576

account=""
password=""
base_url=""
nas_host=""
cert_sha256=""
domain=""
folder=""
folder_created=false
signed_in=false
blocked=false
finishing=false
other_before=""
teardown_done=false
serve_pid=""
log_pid=""
relay_token=""
probe=""
denied=unknown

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
  nas_host=${base_url#*://}
  nas_host=${nas_host%%/*}
  nas_host=${nas_host%:*}
}

# The Drive API side; the credentials reach only this process.
drive() {
  HM_TEST_ACCOUNT="$account" HM_TEST_PASSWORD="$password" HM_TEST_BASE_URL="$base_url" \
    HM_TEST_CERT_SHA256="$cert_sha256" with_timeout 300 "$helper" "$@"
}

# Like `drive`, with every connection through the relay of the `--serve` instance.
drive_via_relay() {
  HM_E2E_RELAY_FILE="$relay_file" drive "$@"
}

# Runs one command-line action of the HostApp and prints its result line. `open -n` starts a new
# instance even while `--serve` runs; the result file, not `open`, tells when the action is done.
hostapp() {
  local action=$1 waited=0
  rm -f "$result_file"
  wait_for_app_exit
  with_timeout 30 open -n -a "$app" --args "--$action" > /dev/null 2>&1
  while [[ ! -f $result_file ]] && ((waited < hostapp_seconds * 10)); do
    sleep 0.1
    ((waited++))
  done
  wait_for_app_exit
  cat "$result_file" 2>/dev/null
}

# Pids of the installed Debug app's processes other than the `--serve` instance. The release app
# in /Applications has the same executable name, so the match is on the full path.
other_app_pids() {
  pgrep -f "^$executable" | grep -vx "${serve_pid:-none}"
}

wait_for_app_exit() {
  local ticks=0
  while other_app_pids > /dev/null && ((ticks < 300)); do
    sleep 0.1
    ((ticks++))
  done
}

other_domains() {
  {
    fileproviderctl dump 2>/dev/null | grep -E 'file-provider-domain-id:' | sed -E 's/^[[:space:]]+//' | grep -v "$host_id"
    find "$cloud" -mindepth 1 -maxdepth 1 ! -name 'Synonym-SynonymDev' 2>/dev/null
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

# Sends SIGTERM to every `--serve` instance of the installed app and waits for them to end.
# $1 says why, for the NOTE line.
stop_any_serve() {
  local pids ticks=0
  pids=$(pgrep -f "$serve_pattern")
  [[ -n $pids ]] || return 0
  echo "NOTE stopping a --serve instance $1"
  # shellcheck disable=SC2086
  kill -TERM $pids 2>/dev/null
  while pgrep -f "$serve_pattern" > /dev/null && ((ticks < stop_seconds * 10)); do
    sleep 0.1
    ((ticks++))
  done
}

# SIGTERM to the `--serve` instance; true when it ended within stop_seconds.
stop_serve() {
  local ticks=0
  [[ -n $serve_pid ]] || return 0
  kill -TERM "$serve_pid" 2>/dev/null
  while kill -0 "$serve_pid" 2>/dev/null && ((ticks < stop_seconds * 10)); do
    sleep 0.1
    ((ticks++))
  done
  if kill -0 "$serve_pid" 2>/dev/null; then
    return 1
  fi
  serve_pid=""
}

# The number of lines in a file that match a pattern; 0 when the file does not exist.
count_lines() {
  local n
  n=$(grep -c -e "$1" "$2" 2>/dev/null)
  echo "${n:-0}"
}

relay_sessions() {
  count_lines 'allowed kind=' "$serve_log"
}

# The relay carried bytes both ways for a listed target: an `allowed kind=listed` line and a
# closed session with up > 0 and down > 0.
relay_carried_data() {
  grep -q 'allowed kind=listed' "$serve_log" 2>/dev/null || return 1
  awk '/ closed up=[0-9]+ down=[0-9]+$/ {
         split($0, parts, "up="); split(parts[2], counts, " down=")
         if (counts[1] + 0 > 0 && counts[2] + 0 > 0) found = 1
       }
       END { exit !found }' "$serve_log" 2>/dev/null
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
  stop_serve || { echo "FAIL cleanup: the --serve instance did not end"; status=1; }
  stop_any_serve "without a known pid"
  if pgrep -f "$serve_pattern" > /dev/null; then
    echo "FAIL cleanup: a --serve instance is still running"
    status=1
  fi
  if [[ -e $relay_file ]]; then
    echo "FAIL cleanup: relay.json still exists"
    status=1
  fi
  rm -f "$serve_log" "$bench" "$work/bench.read"
  [[ -z $log_pid ]] || kill "$log_pid" 2>/dev/null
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
  if ! xcodebuild -project "$repo/Synonym.xcodeproj" -scheme Synonym -configuration Debug -derivedDataPath "$derived" -packageAuthorizationProvider netrc \
    -allowProvisioningUpdates -allowProvisioningDeviceRegistration DEVELOPMENT_TEAM="$team" build > "$work/xcodebuild.log" 2>&1; then
    grep -E 'error:' "$work/xcodebuild.log" | sort -u
    fail build "xcodebuild failed"
  fi
}

# "Only the host app may listen": the extension keeps network.client alone.
scenario_e0() {
  local app_entitlements extension_entitlements
  app_entitlements=$(codesign -d --entitlements - --xml "$built_app" 2>/dev/null)
  extension_entitlements=$(codesign -d --entitlements - --xml "$built_app/Contents/PlugIns/FileProviderExtension.appex" 2>/dev/null)
  [[ -n $extension_entitlements ]] || fail E0 "cannot read the extension's entitlements"
  [[ $app_entitlements == *com.apple.security.network.server* ]] || fail E0 "Synonym.app lacks com.apple.security.network.server"
  [[ $extension_entitlements != *com.apple.security.network.server* ]] || fail E0 "the extension has com.apple.security.network.server"
  pass E0
}

# The app must not be in a hidden folder, or System Settings does not list its extension.
install_app() {
  local installed_id
  stop_any_serve "left by an earlier run"
  if pgrep -f "^$executable" > /dev/null; then
    osascript -e "quit app id \"$host_id\"" > /dev/null 2>&1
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
  pgrep -f "^$executable" > /dev/null && fail install "a Synonym Dev process is still running"
  rm -f "$relay_file" "$serve_log"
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
  1. Turn on "Synonym Dev" in System Settings > General > Login Items & Extensions > File Providers.
  2. Check that "fileproviderctl dump $extension_id/synonym" no longer shows user-disabled.
  3. Run this script again (it signs out the leftover first).
To undo instead: open -n -a "$app" --args --sign-out
EOF
      exit 2
      ;;
    "ERROR dev-sign-in LocalNetworkDenied")
      cat <<EOF
BLOCKED local-network
macOS denies Synonym Dev the local network. Allow it in System Settings > Privacy & Security >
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

# The extension's log lines, for "Extension denial state is recorded". Without access to them it
# reports "unknown".
start_extension_log() {
  : > "$extension_log"
  log stream --style compact --level info \
    --predicate "subsystem == \"$host_id\" AND category == \"extension\"" > "$extension_log" 2>&1 &
  log_pid=$!
  sleep 2
}

# "Extension denial state is recorded": before the relay runs, the first listing that needs the NAS shows whether macOS denies
# the extension the local network. Never fails.
scenario_e1a() {
  local listed=false
  probe=$(grep -vx 'My Drive' "$work/views" | head -1)
  [[ -n $probe ]] || probe="My Drive"
  if [[ -e $relay_file ]]; then
    echo "NOTE E1 relay.json existed before --serve; removed"
    rm -f "$relay_file"
  fi
  start_extension_log
  with_timeout 30 ls "$domain/$probe" > /dev/null 2>&1 && listed=true
  local deadline=$((SECONDS + 20))
  while ((SECONDS < deadline)) && ! grep -q 'localNetworkDenied=true' "$extension_log"; do
    sleep 1
  done
  if grep -q 'localNetworkDenied=true' "$extension_log"; then
    denied=true
  elif $listed; then
    denied=false
  else
    denied=unknown
  fi
  case "$denied" in
    unknown) echo "NOTE E1 denial state unknown" ;;
    *) echo "NOTE E1 extension denied=$denied" ;;
  esac
}

start_serve() {
  local line waited=0
  rm -f "$result_file"
  with_timeout 30 open -n -a "$app" --args --serve > /dev/null 2>&1
  while ((waited < serve_seconds * 10)); do
    line=$(cat "$result_file" 2>/dev/null)
    [[ $line == "OK serve pid="* && -e $relay_file ]] && break
    sleep 0.1
    ((waited++))
  done
  [[ $line == "OK serve pid="* && -e $relay_file ]] || fail E1 "serve answered <${line:-nothing}>"
  serve_pid=${line#OK serve pid=}
  if ! [[ $serve_pid =~ ^[0-9]+$ ]] || ! kill -0 "$serve_pid" 2>/dev/null; then
    fail E1 "the --serve instance is not running"
  fi
  relay_token=$(sed -nE 's/.*"token": *"([0-9a-fA-F]{64})".*/\1/p' "$relay_file")
  [[ -n $relay_token ]] || fail E1 "relay.json has no token"
}

# "Rust reaches the NAS through the relay": through the relay, the extension reaches the NAS.
scenario_e1b() {
  local denial_lines_before late listed=false deadline
  denial_lines_before=$(count_lines 'localNetworkDenied=true' "$extension_log")
  start_serve
  if [[ $denied == false ]]; then
    echo "NOTE E1 the relay is checked after L2"
    return
  fi
  deadline=$((SECONDS + 60))
  while ((SECONDS < deadline)); do
    listed=false
    with_timeout 30 ls "$domain/$probe" > /dev/null 2>&1 && listed=true
    $listed && relay_carried_data && break
    sleep 2
  done
  late=$(($(count_lines 'localNetworkDenied=true' "$extension_log") - denial_lines_before))
  ((late > 0)) && echo "NOTE E1 late denial lines=$late"
  $listed || fail E1 "the probe folder was not listable through the relay within 60s"
  relay_carried_data || fail E1 "serve-log.txt shows no relayed session with data both ways"
  echo "NOTE E1 sessions=$(relay_sessions)"
  pass E1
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
  if [[ $denied == false ]]; then
    relay_carried_data || fail E1 "serve-log.txt shows no relayed session with data both ways after L2"
    echo "NOTE E1 sessions=$(relay_sessions)"
    pass E1
  fi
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

last_ms=0
direct_sessions=0
round_a=0
round_b=0
uploads=0

# One timed transfer: $1 is A (direct) or B (through the relay), the rest are e2e-drive
# arguments. Sets last_ms. A B run must add relay sessions.
timed_transfer() {
  local mode=$1 out before after
  shift
  before=$(relay_sessions)
  if [[ $mode == B ]]; then
    out=$(drive_via_relay "$@") || return 1
  else
    out=$(drive "$@") || return 1
  fi
  after=$(relay_sessions)
  if [[ $mode == B ]] && ((after <= before)); then
    fail E3 "relay not used"
  fi
  if [[ $mode == A ]]; then
    direct_sessions=$((direct_sessions + after - before))
  fi
  last_ms=$(sed -n 's/^elapsed_ms=//p' <<< "$out")
  [[ $last_ms =~ ^[0-9]+$ ]]
}

# One A B B A round of $1 (upload or download). Sets round_a and round_b, the sums in ms.
e3_round() {
  local direction=$1 mode
  round_a=0
  round_b=0
  for mode in A B B A; do
    if [[ $direction == upload ]]; then
      uploads=$((uploads + 1))
      timed_transfer "$mode" time-upload "$folder" "$bench" "bench-u$uploads.bin" ||
        fail E3 "upload $mode failed"
    else
      timed_transfer "$mode" time-cat "$folder" bench-u1.bin "$work/bench.read" ||
        fail E3 "download $mode failed"
      [[ $(sha256_of "$work/bench.read") == "$bench_sha" ]] || fail E3 "downloaded content differs"
      rm -f "$work/bench.read"
    fi
    if [[ $mode == A ]]; then
      round_a=$((round_a + last_ms))
    else
      round_b=$((round_b + last_ms))
    fi
  done
}

# A / B with two decimals.
ratio() {
  awk -v a="$1" -v b="$2" 'BEGIN { printf "%.2f", (b > 0 ? a / b : 0) }'
}

# Whether A / B >= 0.90, without rounding.
ratio_ok() {
  awk -v a="$1" -v b="$2" 'BEGIN { exit !(b > 0 && a / b >= 0.90) }'
}

bench_sha=""

# One untimed transfer in the direction of $1, so the first timed run does not start cold.
e3_warm_up() {
  if [[ $1 == upload ]]; then
    drive upload "$folder" "$bench" bench-warm.bin > /dev/null || fail E3 "warm-up upload failed"
  else
    drive cat "$folder" bench-u1.bin "$work/bench.read" || fail E3 "warm-up download failed"
    rm -f "$work/bench.read"
  fi
}

# "Relay speed is at least 90 percent": through the relay, 200 MiB moves at least 90% as fast as directly. Each direction starts
# with one untimed warm-up transfer. A run that misses the bar gets one more A B B A round, and
# both rounds count together.
scenario_e3() {
  local direction a b final_upload final_download
  head -c $((200 * mib)) /dev/urandom > "$bench"
  bench_sha=$(sha256_of "$bench")
  for direction in upload download; do
    e3_warm_up "$direction"
    e3_round "$direction"
    a=$round_a
    b=$round_b
    if ! ratio_ok "$a" "$b"; then
      echo "NOTE E3 $direction round=1 ratio=$(ratio "$a" "$b")"
      e3_round "$direction"
      echo "NOTE E3 $direction round=2 ratio=$(ratio "$round_a" "$round_b")"
      a=$((a + round_a))
      b=$((b + round_b))
      ratio_ok "$a" "$b" || fail E3 "$direction ratio=$(ratio "$a" "$b")"
    fi
    if [[ $direction == upload ]]; then
      final_upload=$(ratio "$a" "$b")
    else
      final_download=$(ratio "$a" "$b")
    fi
  done
  rm -f "$bench"
  ((direct_sessions > 0)) && echo "NOTE E3 relay sessions during a direct run=$direct_sessions"
  echo "NOTE E3 upload ratio=$final_upload download ratio=$final_download"
  pass E3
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

# "Serve mode ends cleanly without leaks": the relay stops on SIGTERM, deletes relay.json, and no log holds the NAS host or the token.
scenario_e4() {
  stop_serve || fail E4 "the --serve instance did not end within ${stop_seconds}s"
  [[ ! -e $relay_file ]] || fail E4 "relay.json still exists"
  [[ -f $serve_log ]] || fail E4 "serve-log.txt does not exist"
  ! grep -qF -e "$nas_host" "$serve_log" || fail E4 "serve-log.txt contains the NAS host"
  ! grep -qF -e "$relay_token" "$serve_log" || fail E4 "serve-log.txt contains the relay token"
  ! grep -qF -e "$nas_host" "$extension_log" || fail E4 "extension.log contains the NAS host"
  pass E4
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
  scenario_e0
  install_app
  clean_start
  sign_in
  scenario_l1
  scenario_e1a
  scenario_e1b
  scenario_l2
  scenario_l3
  scenario_l4
  scenario_l5
  scenario_e3
  scenario_l6
  scenario_e4
  pass E2
}

main
