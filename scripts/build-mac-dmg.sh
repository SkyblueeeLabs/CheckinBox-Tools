#!/bin/sh
# macOS 出包：先出 .app，再手工做一个「拖到应用程序」的 dmg。
#
# 为什么不走 tauri 自带的 dmg 步骤：`bundle_dmg.sh` 在当前 macOS 上会因为
# hdiutil 输出格式变化报 `grep: bad regex '/dev/disk4s'`，最后停在
# 「interstitial disk image was not found」，还会把半个镜像挂在 /Volumes 上。
#
# 本地出包时把 `createUpdaterArtifacts` 关掉（见 package.json 的 `tauri:build:mac`）：
# 开着它 tauri 会要求 `TAURI_SIGNING_PRIVATE_KEY`，本地没配私钥就整个构建失败 ——
# 更新包只在发版流程里需要。
set -e
cd "$(dirname "$0")/.."

# 在 GitHub Actions 里额外打一条 ::warning:: —— 普通 echo 埋在几千行日志里看不见，
# 而「Finder 摆位失败」会导致 dmg 静默退化成两个裸图标，必须在 run 摘要上可见。
warn() {
  echo "$1" >&2
  if [ "${GITHUB_ACTIONS:-}" = "true" ]; then
    echo "::warning::$1"
  fi
}

# `--dmg-only`：跳过编译，直接拿现有的 .app 重做 dmg。
# 调 dmg 布局（背景图 / 图标位置）时不用每次都等两分钟编译。
if [ "${1:-}" = "--dmg-only" ]; then
  echo "跳过编译，用现有的 .app 重做 dmg"
else
  npm run tauri:build:mac
fi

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
VOLNAME="CheckinBox ${VER}"

# 应用内更新包：必须在 ad-hoc 签名之后再打 tar.gz，保证包里是签名自洽的 .app。
# 解压后首层目录是 CheckinBox.app（Tauri updater 会跳过首层再写进新包根目录）。
# 有签名私钥（CI）就顺手出 .sig；本地没配私钥时跳过，不阻塞 dmg 出包。
UPDATER_OUT="src-tauri/target/release/bundle/dmg/CheckinBox_${VER}_${ARCH}.app.tar.gz"
mkdir -p "$(dirname "$UPDATER_OUT")"
rm -f "$UPDATER_OUT" "$UPDATER_OUT.sig"
COPYFILE_DISABLE=1 tar -czf "$UPDATER_OUT" -C "$(dirname "$APP")" "$(basename "$APP")"
if [ -n "${TAURI_SIGNING_PRIVATE_KEY:-}" ] || [ -n "${TAURI_SIGNING_PRIVATE_KEY_PATH:-}" ]; then
  npx tauri signer sign "$UPDATER_OUT" --app-version "$VER"
else
  warn "未配置 TAURI_SIGNING_PRIVATE_KEY，已生成 updater 包但未签名（应用内更新不可用）"
fi

# 暂存目录：app + 「应用程序」快捷方式 + 背景图。
# macOS 的「安装」就是把这个 .app 拖进 /Applications —— dmg 里只放一个裸 .app，
# 用户会直接在挂载卷里双击运行，一推出磁盘就没了。
STAGE="$(mktemp -d)"
WORK="$(mktemp -d)"
RW="$WORK/CheckinBox-rw.dmg"
MOUNT=""
cleanup() {
  if [ -n "$MOUNT" ]; then
    hdiutil detach "$MOUNT" -force >/dev/null 2>&1 || true
  fi
  rm -rf "$STAGE" "$WORK"
}
trap cleanup EXIT

cp -R "$APP" "$STAGE/"
ln -s /Applications "$STAGE/Applications"
mkdir -p "$STAGE/.background"
# background.png 必须是 660×420（窗口的点尺寸）—— Finder 不看 PNG 的 DPI，
# 给它 1320×840 会当成 2 倍大小铺上去，文字和箭头全部错位。
# background@2x.png 只是给认识 Retina 命名的环境备用，不影响 1x 的效果。
cp scripts/dmg/background.png "$STAGE/.background/background.png"
if [ -f scripts/dmg/background@2x.png ]; then
  cp scripts/dmg/background@2x.png "$STAGE/.background/"
fi

mkdir -p "$(dirname "$OUT")"
rm -f "$OUT"

# 先清掉同名残留卷：如果上一次的 dmg 还挂着（比如用户 open 了没推出），新镜像会挂成
# 「CheckinBox 0.2.9 1」，AppleScript 就会操作到旧的那个只读卷上 —— 表现是背景和
# 图标位置全丢，dmg 里也没有 .DS_Store。
for stale in /Volumes/"${VOLNAME}"*; do
  if [ -d "$stale" ]; then
    hdiutil detach "$stale" -force >/dev/null 2>&1 || true
  fi
done

# 先做可写镜像，挂载后用 Finder 设定窗口外观，再压成只读 UDZO。
hdiutil create -volname "$VOLNAME" -srcfolder "$STAGE" -ov -format UDRW "$RW" >/dev/null
MOUNT="$(hdiutil attach -nobrowse -readwrite "$RW" | tail -1 | sed 's|.*	||')"
[ -d "$MOUNT" ] || { echo "挂载失败：$RW"; exit 1; }
# 用实际卷名（可能带「 1」后缀），别用我们期望的名字，否则会误操作到残留卷上
REAL_VOLNAME="$(basename "$MOUNT")"

# 背景图、窗口大小、图标尺寸与位置都靠 Finder 写进 .DS_Store。
# bounds 是含标题栏的外框（660×420），内容区只有 660×392 —— 背景图必须按
# 内容区尺寸出，否则底部会被标题栏吃掉一截，末行文字看不全。
# 这段不是必需的：失败就退回「两个图标自然排列」，不能因此中断发版。
if ! osascript <<OSA 2>/dev/null
tell application "Finder"
  tell disk "$REAL_VOLNAME"
    open
    set current view of container window to icon view
    set toolbar visible of container window to false
    set statusbar visible of container window to false
    set the bounds of container window to {200, 120, 860, 540}
    set viewOptions to the icon view options of container window
    set arrangement of viewOptions to not arranged
    set icon size of viewOptions to 128
    set background picture of viewOptions to file ".background:background.png"
    set position of item "CheckinBox.app" of container window to {165, 177}
    set position of item "Applications" of container window to {495, 177}
    close
    open
    update without registering applications
    delay 1
    close
  end tell
end tell
OSA
then
  warn "Finder 摆位失败（可能缺自动化权限或处于无图形会话）：dmg 仍会生成，但没有背景和图标位置"
fi

sync
hdiutil detach "$MOUNT" -force >/dev/null 2>&1 || true
hdiutil convert "$RW" -format UDZO -imagekey zlib-level=9 -ov -o "$OUT" >/dev/null

echo "dmg: $OUT"
echo "updater: $UPDATER_OUT"
echo
echo "注意：ad-hoc 签名，未做 Developer ID + 公证。用户首次打开会被 Gatekeeper 拦，点「仍要打开」或 xattr 放行；之后的应用内更新不再触发。"
