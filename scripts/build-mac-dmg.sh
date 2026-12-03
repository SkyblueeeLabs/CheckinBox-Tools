#!/bin/sh
# macOS 出包：先出 .app，再用 hdiutil 直接压 dmg。
#
# 为什么不走 tauri 自带的 dmg 步骤：`bundle_dmg.sh` 在当前 macOS 上会因为
# hdiutil 输出格式变化报 `grep: bad regex '/dev/disk4s'`，最后停在
# 「interstitial disk image was not found」，还会把半个镜像挂在 /Volumes 上。
# hdiutil create 本身是好的，所以这里绕过去。
#
# 另外本地出包时把 `createUpdaterArtifacts` 关掉（见 package.json 的
# `tauri:build:mac`）：开着它 tauri 会要求 `TAURI_SIGNING_PRIVATE_KEY`，
# 本地没配私钥就整个构建失败 —— 更新包只在发版流程里需要。
set -e
cd "$(dirname "$0")/.."

npm run tauri:build:mac

APP="src-tauri/target/release/bundle/macos/CheckinBox.app"
[ -d "$APP" ] || { echo "没找到 $APP"; exit 1; }

VER=$(node -p "require('./package.json').version")
ARCH=$(uname -m)
OUT="src-tauri/target/release/bundle/dmg/CheckinBox_${VER}_${ARCH}.dmg"

mkdir -p "$(dirname "$OUT")"
rm -f "$OUT"
hdiutil create -volname "CheckinBox" -srcfolder "$APP" -ov -format UDZO "$OUT" >/dev/null
echo "dmg: $OUT"
echo
echo "注意：未签名。本机可以直接打开；给别人之前需要 Developer ID 签名 + notarize，否则 Gatekeeper 会拦。"
