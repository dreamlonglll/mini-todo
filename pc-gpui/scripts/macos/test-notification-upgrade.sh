#!/usr/bin/env bash
# 每次使用新的测试身份；A、B 使用相同的安装路径、bundle id、数据库和 ad-hoc 签名方式。
# allow / deny 需要手动选择权限并确认提醒。undecided 全自动，只读权限，不触发弹框。
set -euo pipefail
case "${1:-}" in
    allow) expected=authorized; marker=system-accepted; choice="允许"; delivery="macOS 系统通知" ;;
    deny) expected=denied; marker=app-window-opened; choice="不允许"; delivery="软件通知" ;;
    undecided) expected=notDetermined ;;
    *) echo "Usage: bash $0 allow|deny|undecided" >&2; exit 2 ;;
esac
cd "$(dirname "$0")/../.."
mkdir -p target
root=$(mktemp -d "$PWD/target/notification-upgrade.XXXXXXXX")
id="com.tauri-app.mini-todo.upgrade.$(uuidgen)"
name="Mini Todo Upgrade Test"
app="$root/$name.app"
data="$root/data"
log="$data/logs/mini-todo.log"
mkdir -p "$data/logs"
touch "$log"
echo "Test directory: $root"
echo "Bundle ID: $id"

# 同一份源码用两种编译设置产生不同的可执行文件。只使用 debug 构建以保证数据隔离。
build_stage() {
    local stage=$1 version=$2 optimization=$3 plist
    cargo rustc --locked -p mini-todo --bin mini-todo --target-dir target -- -C "opt-level=$optimization"
    bash scripts/macos/bundle.sh target/debug/mini-todo - "$root/$stage" >/dev/null
    plist="$root/$stage/mini-todo.app/Contents/Info.plist"
    plutil -replace CFBundleIdentifier -string "$id" "$plist"
    plutil -replace CFBundleName -string "$name" "$plist"
    plutil -replace CFBundleDisplayName -string "$name" "$plist"
    plutil -replace CFBundleVersion -string "$version" "$plist"
    plutil -replace CFBundleShortVersionString -string "$version" "$plist"
    plutil -insert LSEnvironment -xml '<dict/>' "$plist"
    plutil -insert LSEnvironment.MINI_TODO_DATA_DIR -string "$data" "$plist"
    codesign --force -s - --timestamp=none "$root/$stage/mini-todo.app"
    codesign --verify --deep --strict "$root/$stage/mini-todo.app"
}
build_stage A 1.0 0
build_stage B 1.1 1
if cmp -s "$root/A/mini-todo.app/Contents/MacOS/mini-todo" "$root/B/mini-todo.app/Contents/MacOS/mini-todo"; then
    echo "Expected two distinct builds" >&2
    exit 1
fi

# 只看本次运行新增的日志，防止把旧结果当成升级后的状态。
run_app() {
    local report=$1 offset
    shift
    offset=$(wc -c < "$log")
    open -n -W --env "MINI_TODO_DATA_DIR=$data" "$app" "$@"
    tail -c "+$((offset + 1))" "$log" > "$root/$report.log"
    grep -F '[notify]' "$root/$report.log" || true
}
inspect() {
    local report=$1 wanted=$2
    run_app "$report" --args --notification-status-only
    if ! grep -Fq "authorizationStatus=$wanted (" "$root/$report.log" ||
       grep -Fq 'requestAuthorization' "$root/$report.log"; then
        echo "FAIL $report: expected $wanted without a new request. See $root/$report.log" >&2
        exit 1
    fi
}
verify_delivery() {
    local stage=$1 answer
    echo "$stage: 创建两分钟后到期的提醒，确认收到${delivery}，然后按 ⌘Q 退出测试应用。"
    run_app "$stage-delivery"
    if [[ $stage == B ]] && grep -Fq 'requestAuthorization' "$root/$stage-delivery.log"; then
        echo "FAIL: B requested permission again" >&2
        exit 1
    fi
    if ! grep -Fq "[notify] delivery=$marker" "$root/$stage-delivery.log"; then
        echo "FAIL: $stage 未检测到${delivery}，请等待提醒实际出现后再退出。" >&2
        exit 1
    fi
    read -r -p "$stage: 是否收到${delivery}？输入 y 确认，否则测试失败。 " answer
    [[ $answer == y ]] || { echo "FAIL: $stage delivery not confirmed" >&2; exit 1; }
}

mv "$root/A/mini-todo.app" "$app"
inspect initial notDetermined
if [[ $expected != notDetermined ]]; then
    echo "A: 请在 macOS 权限弹框中选择「${choice}」。保持默认通知方式。"
    verify_delivery A
    inspect before-upgrade "$expected"
fi

# 旧版移出 .app 路径，保留原文件便于排查。
mv "$app" "$root/A/previous-bundle"
mv "$root/B/mini-todo.app" "$app"
inspect after-upgrade "$expected"
if [[ $expected != notDetermined ]]; then
    verify_delivery B
    inspect after-relaunch "$expected"
fi
echo "PASS: $expected preserved across upgrade. Reports: $root"
