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

# 给整个 .app 做一次 ad-hoc 签名。
#
# tauri 只让链接器给可执行文件签了个名，包本身没有 `_CodeSignature` —— 结果是
# `spctl` 报 `code has no resources but signature indicates they must be present`，
# 也就是「签名说该有资源、包里却没有」。这个不一致本身无害，但**一旦用户从网络
# 下载、文件带上 com.apple.quarantine**，macOS 会直接判定「已损坏，请移到废纸篓」，
# 右键「打开」也救不回来（只有 xattr 能救）。
# ad-hoc 签完整包之后签名自洽，用户看到的是「无法验证开发者」，右键「打开」即可。
# 真正的修复仍是 Developer ID + notarize。
codesign --force --sign - "$APP"

VER=$(node -p "require('./package.json').version")
ARCH=$(uname -m)
OUT="src-tauri/target/release/bundle/dmg/CheckinBox_${VER}_${ARCH}.dmg"

# 装一个「应用程序」快捷方式再打包：macOS 的「安装」就是把这个 .app 拖进
# /Applications。dmg 里只放一个 .app 的话，用户打开窗口会不知道该往哪拖，
# 常见结果是直接在挂载卷里双击运行 —— 一推出磁盘就没了。
STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT
cp -R "$APP" "$STAGE/"
ln -s /Applications "$STAGE/Applications"

mkdir -p "$(dirname "$OUT")"
rm -f "$OUT"
hdiutil create -volname "CheckinBox" -srcfolder "$STAGE" -ov -format UDZO "$OUT" >/dev/null
echo "dmg: $OUT"
echo
echo "注意：未签名。本机可以直接打开；给别人之前需要 Developer ID 签名 + notarize，否则 Gatekeeper 会拦。"
