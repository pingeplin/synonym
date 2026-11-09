#!/usr/bin/env bash
# End-to-end acceptance test for spec 2611.0002 (S1–S12).
# It changes the real environment: it installs HostApp into ~/Applications, registers the
# File Provider domain "spike" and the keychain item hm-spike/nonce, and always removes the
# domain and the keychain item with --teardown before it exits. The app stays installed,
# because System Settings keeps the user's enable switch for it.
set -uo pipefail

repo="$(cd "$(dirname "$0")/../.." && pwd)"
team=5Q458ND242
cloud="$HOME/Library/CloudStorage"
group="$HOME/Library/Group Containers/$team.com.eplin.hmsynology"
result_file="$group/hostapp-result.txt"
domain_path_file="$group/domain-path.txt"
crash_reports="$HOME/Library/Logs/DiagnosticReports"
derived="$repo/build/DerivedData"
built_app="$derived/Build/Products/Debug/HostApp.app"
app="$HOME/Applications/HostApp.app"
appex="$app/Contents/PlugIns/FileProviderExtension.appex"
lsregister=/System/Library/Frameworks/CoreServices.framework/Versions/A/Frameworks/LaunchServices.framework/Versions/A/Support/lsregister
extension_id=com.eplin.hmsynology.fileprovider
app_group="$team.com.eplin.hmsynology"
keychain_group="$team.com.eplin.hmsynology.shared"
wait_seconds=30
register_seconds=120
max_recoveries=2
hostapp_seconds=60
read_seconds=30

work="$repo/build/e2e"
domain=""
domain_names=()
other_before=""
other_recorded=false
app_installed=false
finishing=false
failed_while_finishing=false
teardown_result="teardown keychain=absent"
app_folder_prefix="HostApp-"

# Exits, except during finish, which must still run its remaining checks.
fail() {
  echo "FAIL $1: $2"
  if $finishing; then
    failed_while_finishing=true
    return 1
  fi
  exit 1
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

cloud_entries() {
  ls -1A "$cloud"
}

is_domain_name() {
  local known
  for known in ${domain_names[@]+"${domain_names[@]}"}; do
    [[ $1 == "$known" ]] && return 0
  done
  return 1
}

# CloudStorage entries that are not a spike domain folder reported by HostApp during this run.
without_domain_folders() {
  local name
  while IFS= read -r name; do
    if ! is_domain_name "$name"; then echo "$name"; fi
  done
}

# Reads the domain folder path that HostApp got from getUserVisibleURL(for: .rootContainer).
learn_domain_path() {
  local scenario=$1 path
  path=$(with_timeout 10 cat "$domain_path_file") || fail "$scenario" "HostApp did not report the domain path"
  [[ $(dirname "$path") == "$cloud" ]] || fail "$scenario" "domain path <$path> is not directly in $cloud"
  domain="$path"
  is_domain_name "$(basename "$path")" || domain_names+=("$(basename "$path")")
}

# The folder exists a moment before the domain can be listed; reads fail with ETIMEDOUT until then.
domain_listable_within() {
  local deadline=$((SECONDS + $1))
  while ((SECONDS < deadline)); do
    [[ -d $domain ]] && with_timeout 5 ls "$domain" > /dev/null 2>&1 && return 0
    sleep 1
  done
  return 1
}

# Runs HostApp with the given arguments and checks that it reports "OK <action>".
hostapp() {
  local action=$1 status result
  shift
  if ! with_timeout 10 rm -f "$result_file" "$domain_path_file"; then
    echo "cannot remove $result_file"
    return 1
  fi
  with_timeout "$hostapp_seconds" open -W -a "$app" --args "$@"
  status=$?
  if ((status == 124)); then
    echo "HostApp did not exit within ${hostapp_seconds}s"
    return 1
  fi
  if ((status != 0)); then
    echo "NOTE open exited with $status" >&2
  fi
  if ! result=$(with_timeout 10 cat "$result_file"); then
    echo "cannot read $result_file"
    return 1
  fi
  if [[ $result != "OK $action" ]]; then
    echo "expected 'OK $action', got '$result'"
    return 1
  fi
}

run_hostapp() {
  local scenario=$1 action=$2 message
  shift 2
  message=$(hostapp "$action" "$@") || fail "$scenario" "$message"
}

setup_domain() {
  local scenario=$1
  shift
  run_hostapp "$scenario" "${1#--}" "$@"
  learn_domain_path "$scenario"
}

domain_is_registered() {
  fileproviderctl dump "$extension_id/spike" 2>/dev/null | grep '^domain:' > /dev/null
}

# Succeeds when the domain has left fileproviderd and its last known folder is gone.
domain_gone_within() {
  local deadline=$((SECONDS + $1))
  while ((SECONDS < deadline)); do
    if ! domain_is_registered && [[ -z $domain || ! -e $domain ]]; then
      return 0
    fi
    sleep 2
  done
  return 1
}

removal_evidence() {
  domain_is_registered && printf 'spike is still in fileproviderctl dump; '
  [[ -n $domain && -e $domain ]] && printf '%s is still present' "$domain"
}

# Removes the domain. macOS can stall the removal for minutes; registering and removing the
# domain again recovers it, so up to max_recoveries such rounds run before giving up.
remove_domain() {
  local scenario=$1 started=$SECONDS recoveries=0 message
  while true; do
    if ! message=$(hostapp "$teardown_result" --teardown); then
      echo "FAIL $scenario: $message"
      return 1
    fi
    [[ -f $domain_path_file ]] && learn_domain_path "$scenario"
    if domain_gone_within "$register_seconds"; then
      echo "NOTE $scenario removal: recoveries=$recoveries waited=$((SECONDS - started))s"
      return 0
    fi
    if ((recoveries == max_recoveries)); then
      ls -la "$cloud"
      echo "FAIL $scenario: domain not removed after $recoveries recoveries and $((SECONDS - started))s: $(removal_evidence)"
      return 1
    fi
    ((recoveries++))
    hostapp setup-no-secret --setup-no-secret > /dev/null
  done
}

teardown_domain() {
  remove_domain "$1" || exit 1
}

# Folders named like the spike's domain folder (observed prefix "HostApp-").
spike_folders() {
  local name
  while IFS= read -r name; do
    if [[ $name == "$app_folder_prefix"* ]]; then echo "$name"; fi
  done < <(cloud_entries)
}

# An earlier run can leave a domain folder behind after its domain is gone; registering and
# removing the domain again lets macOS delete it.
initial_teardown() {
  local leftovers name
  teardown_domain teardown
  leftovers=$(spike_folders)
  [[ -z $leftovers ]] && return
  echo "NOTE teardown leftover folders: $(tr '\n' ' ' <<< "$leftovers")"
  while IFS= read -r name; do
    is_domain_name "$name" || domain_names+=("$name")
  done <<< "$leftovers"
  run_hostapp teardown setup-no-secret --setup-no-secret
  learn_domain_path teardown
  teardown_domain teardown
  leftovers=$(spike_folders)
  if [[ -n $leftovers ]]; then
    ls -la "$cloud"
    fail teardown "spike folders still present after recovery: $(tr '\n' ' ' <<< "$leftovers")"
  fi
}

# macOS reloads the extension several times after the app is installed; meanwhile add fails
# with -2001/-2013 or the domain folder cannot be listed.
is_reload_error() {
  [[ $1 == *"Code=-2001"* || $1 == *"Code=-2013"* ]]
}

# Removes what a failed attempt left behind, within the registration deadline.
remove_leftovers() {
  local scenario=$1 deadline=$2
  hostapp "$teardown_result" --teardown > /dev/null || return
  [[ -f $domain_path_file ]] || return
  learn_domain_path "$scenario"
  while [[ -e $domain ]] && ((SECONDS < deadline)); do
    sleep 1
  done
}

# Registers the domain and waits until it can be listed, retrying during the reload window.
register_domain() {
  local scenario=$1 started=$SECONDS retries=0 deadline message attempt_seconds
  shift
  deadline=$((SECONDS + register_seconds))
  while true; do
    if message=$(hostapp "${1#--}" "$@"); then
      learn_domain_path "$scenario"
      if domain_is_user_disabled; then
        print_enable_instructions
        fail "$scenario" "domain spike is user-disabled"
      fi
      attempt_seconds=$((deadline - SECONDS < wait_seconds ? deadline - SECONDS : wait_seconds))
      if ((attempt_seconds > 0)) && domain_listable_within "$attempt_seconds"; then
        echo "NOTE $scenario registration: retries=$retries waited=$((SECONDS - started))s"
        return
      fi
      message="$domain was not listable"
    elif ! is_reload_error "$message"; then
      fail "$scenario" "$message"
    fi
    if ((SECONDS >= deadline)); then
      ls -la "$cloud"
      fail "$scenario" "no usable domain after ${register_seconds}s and $retries retries; last error: $message"
    fi
    ((retries++))
    remove_leftovers "$scenario" "$deadline"
  done
}

read_domain_file() {
  with_timeout "$read_seconds" cat "$domain/$1" > "$work/content"
}

expect_content() {
  local scenario=$1 path=$2 expected=$3
  read_domain_file "$path" || fail "$scenario" "cannot read $path"
  if ! cmp -s <(printf %s "$expected") "$work/content"; then
    fail "$scenario" "expected <$expected>, got <$(cat "$work/content")> in $path"
  fi
}

is_dataless() {
  # shellcheck disable=SC2010
  ls -lO "$domain/$1" | grep dataless > /dev/null
}

sha256_hex() {
  printf %s "$1" | shasum -a 256 | cut -d' ' -f1
}

new_nonce() {
  openssl rand -hex 16
}

crash_report_names() {
  find "$crash_reports" -maxdepth 1 -name '*FileProviderExtension*' 2>/dev/null | sort
}

entitlement() {
  /usr/libexec/PlistBuddy -c "Print :$2" "$1" 2>/dev/null
}

check_entitlements() {
  local scenario=$1 bundle=$2 needs_network=$3 plist
  plist="$work/$(basename "$bundle").entitlements"
  codesign -d --entitlements - --xml "$bundle" > "$plist" 2>/dev/null || fail "$scenario" "cannot read entitlements of $bundle"
  [[ $(entitlement "$plist" com.apple.security.app-sandbox) == true ]] ||
    fail "$scenario" "$(basename "$bundle") lacks app-sandbox"
  entitlement "$plist" com.apple.security.application-groups | grep -x "[[:space:]]*$app_group" > /dev/null ||
    fail "$scenario" "$(basename "$bundle") lacks app group $app_group"
  entitlement "$plist" keychain-access-groups | grep -x "[[:space:]]*$keychain_group" > /dev/null ||
    fail "$scenario" "$(basename "$bundle") lacks keychain access group $keychain_group"
  if [[ $needs_network == network ]]; then
    [[ $(entitlement "$plist" com.apple.security.network.client) == true ]] ||
      fail "$scenario" "$(basename "$bundle") lacks network.client"
  fi
}

finish() {
  local status=$? other_after
  trap - EXIT
  finishing=true
  if $app_installed; then
    if remove_domain teardown && ! $failed_while_finishing; then
      echo "teardown: OK"
    else
      status=1
    fi
  fi
  if $other_recorded; then
    other_before=$(without_domain_folders <<< "$other_before")
    other_after=$(cloud_entries | without_domain_folders)
    if [[ $other_before != "$other_after" ]]; then
      echo "FAIL other-domains: $(diff <(echo "$other_before") <(echo "$other_after") | grep '^[<>]' | tr '\n' ' ')"
      status=1
    fi
  fi
  exit "$status"
}

print_build_errors() {
  grep -E 'error:' "$1" | sort -u
}

# System Settings lists File Providers only for apps outside hidden folders, so the app runs
# from ~/Applications; the build copy is unregistered so LaunchServices has one record.
install_app() {
  local installed_id
  if [[ -e $app ]]; then
    installed_id=$(/usr/libexec/PlistBuddy -c "Print :CFBundleIdentifier" "$app/Contents/Info.plist" 2>/dev/null)
    [[ $installed_id == com.eplin.hmsynology ]] || fail S1 "refusing to replace $app: its bundle id is <$installed_id>"
    rm -rf "$app"
  fi
  mkdir -p "$(dirname "$app")"
  ditto "$built_app" "$app" || fail S1 "cannot copy HostApp to $app"
  "$lsregister" -u "$built_app"
  "$lsregister" -f "$app" || fail S1 "lsregister -f $app failed"
  app_installed=true
}

scenario_s1_build() {
  local log="$work/xcodebuild.log"
  rm -rf "$repo/build" "$repo/HostApp.xcodeproj" "$repo/Frameworks/HMCore.xcframework" "$repo/Generated"
  mkdir -p "$work"
  "$repo/scripts/build-core.sh" > "$work/build-core.log" 2>&1 || { cat "$work/build-core.log"; fail S1 "build-core.sh failed"; }
  (cd "$repo" && xcodegen generate --quiet) || fail S1 "xcodegen generate failed"
  if ! xcodebuild -project "$repo/HostApp.xcodeproj" -scheme HostApp -configuration Debug \
    -derivedDataPath "$derived" -allowProvisioningUpdates -allowProvisioningDeviceRegistration DEVELOPMENT_TEAM="$team" build > "$log" 2>&1; then
    print_build_errors "$log"
    fail S1 "xcodebuild failed"
  fi
  install_app
  [[ -d $appex ]] || fail S1 "missing $appex"
  codesign --verify --deep --strict "$app" || fail S1 "codesign --verify failed"
  codesign -dv "$app" 2>&1 | grep -x "TeamIdentifier=$team" > /dev/null || fail S1 "TeamIdentifier is not $team"
  pass S1
}

scenario_s2_entitlements() {
  check_entitlements S2 "$appex" network
  check_entitlements S2 "$app" no-network
  pass S2
}

domain_is_user_disabled() {
  fileproviderctl dump "$extension_id/spike" 2>/dev/null | grep user-disabled > /dev/null
}

print_enable_instructions() {
  cat <<EOF
MANUAL STEP: macOS registered the domain "spike" as user-disabled (fileproviderctl dump: user-disabled).
This script removes the domain when it exits. To enable it:
  1. open -W -a "$app" --args --setup-no-secret
  2. Turn on "HM Spike" in System Settings > General > Login Items & Extensions > File Providers.
  3. Check that "fileproviderctl dump $extension_id/spike" shows "enabled: yes".
  4. Run this script again.
EOF
}

scenario_s3_domain_appears() {
  register_domain S3 --setup "$1"
  echo "NOTE S3 domain folder: $domain"
  pluginkit -m -p com.apple.fileprovider-nonui | grep "$extension_id" > /dev/null || fail S3 "pluginkit does not list $extension_id"
  pass S3
}

scenario_s4_placeholder_tree() {
  local expected actual dotfiles
  expected=$(printf '%s\n' README.txt empty.txt 文件 文件/報告.txt nested nested/a nested/a/b \
    nested/a/b/deep.txt diagnostics diagnostics/keychain.txt diagnostics/rust.txt | LC_ALL=C sort)
  (cd "$domain" && with_timeout "$read_seconds" find . -mindepth 1) | sed 's|^\./||' | LC_ALL=C sort > "$work/tree"
  dotfiles=$(grep -E '(^|/)\.' "$work/tree")
  [[ -n $dotfiles ]] && echo "NOTE S4 dotfiles: $(echo "$dotfiles" | tr '\n' ' ')"
  actual=$(grep -vE '(^|/)\.' "$work/tree")
  [[ $actual == "$expected" ]] || fail S4 "tree differs: $(diff <(echo "$expected") <(echo "$actual") | grep '^[<>]' | tr '\n' ' ')"
  is_dataless README.txt || fail S4 "README.txt is not dataless before reading: $(ls -lO "$domain/README.txt")"
  pass S4
}

scenario_s5_download_on_open() {
  expect_content S5 README.txt "hm-synology-client spike"
  ! is_dataless README.txt || fail S5 "README.txt is still dataless after reading"
  pass S5
}

scenario_s6_keychain() {
  expect_content S6 diagnostics/keychain.txt "$1"
  pass S6
}

scenario_s7_rust() {
  expect_content S7 diagnostics/rust.txt "$(sha256_hex "$1")"
  pass S7
}

scenario_s8_empty_file() {
  read_domain_file empty.txt || fail S8 "cannot read empty.txt"
  [[ ! -s "$work/content" ]] || fail S8 "empty.txt has $(wc -c < "$work/content") bytes"
  pass S8
}

scenario_s9_non_ascii() {
  local listing
  listing=$(ls "$domain/文件") || fail S9 "cannot list 文件"
  [[ $listing == "報告.txt" ]] || fail S9 "expected <報告.txt>, got <$listing>"
  expect_content S9 文件/報告.txt "繁體中文內容"
  pass S9
}

scenario_s10_nested() {
  expect_content S10 nested/a/b/deep.txt "deep"
  pass S10
}

scenario_s11_repeat_and_remove() {
  local nonce=$1 first_domain=$domain entries_before second_nonce elapsed=0
  [[ -n $first_domain ]] || fail S11 "no domain path from S3"
  entries_before=$(cloud_entries)
  domain=""
  setup_domain S11 --setup "$nonce"
  [[ $domain == "$first_domain" ]] || fail S11 "repeated setup moved the domain from $first_domain to <$domain>"
  while ((elapsed < 5)); do
    [[ $(cloud_entries) == "$entries_before" ]] || { ls -la "$cloud"; fail S11 "CloudStorage entries changed after repeated setup"; }
    sleep 1
    ((elapsed++))
  done
  domain=""
  teardown_domain S11
  [[ $domain == "$first_domain" ]] || fail S11 "teardown reported <$domain>, expected $first_domain"
  second_nonce=$(new_nonce)
  register_domain S11 --setup "$second_nonce"
  expect_content S11 diagnostics/keychain.txt "$second_nonce"
  pass S11
}

scenario_s12_missing_secret() {
  local reports_before reports_after
  reports_before=$(crash_report_names)
  teardown_domain S12
  register_domain S12 --setup-no-secret
  expect_content S12 diagnostics/keychain.txt "MISSING"
  expect_content S12 diagnostics/rust.txt "$(sha256_hex MISSING)"
  reports_after=$(crash_report_names)
  [[ $reports_before == "$reports_after" ]] ||
    fail S12 "new crash reports: $(comm -13 <(echo "$reports_before") <(echo "$reports_after") | tr '\n' ' ')"
  pass S12
}

main() {
  local nonce
  other_before=$(cloud_entries)
  other_recorded=true
  trap finish EXIT
  scenario_s1_build
  scenario_s2_entitlements
  initial_teardown
  nonce=$(new_nonce)
  scenario_s3_domain_appears "$nonce"
  scenario_s4_placeholder_tree
  scenario_s5_download_on_open
  scenario_s6_keychain "$nonce"
  scenario_s7_rust "$nonce"
  scenario_s8_empty_file
  scenario_s9_non_ascii
  scenario_s10_nested
  scenario_s11_repeat_and_remove "$nonce"
  scenario_s12_missing_secret
}

main
