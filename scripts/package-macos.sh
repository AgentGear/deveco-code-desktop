#!/bin/sh
set -eu
LC_ALL=C
LANG=C
export LC_ALL LANG

ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
VERSION=${VERSION:-0.0.1}
ARCH=${ARCH:-$(uname -m)}
DEFAULT_WORKSPACE=${DEFAULT_WORKSPACE:-@bundle/example}
BIN=${BIN:-$ROOT/target/release/deveco-rune}
APP_NAME="DevEco Code Desktop"
DIST=${DIST_DIR:-$ROOT/dist}
APP="$DIST/$APP_NAME.app"
ZIP="$DIST/DevEco-Code-Desktop-$VERSION-macos-$ARCH.zip"
DMG="$DIST/DevEco-Code-Desktop-$VERSION-macos-$ARCH.dmg"

if [ "${SKIP_BUILD:-0}" != "1" ]; then
    echo "building release binary: cargo build --release -p deveco-rune"
    (
        cd "$ROOT"
        env -u LC_ALL -u LC_CTYPE LANG=en_US.UTF-8 \
            cargo build --release -p deveco-rune --locked --offline
    )
fi

if [ ! -x "$BIN" ]; then
    echo "release binary not found: $BIN" >&2
    echo "run: cargo build --release -p deveco-rune (or unset SKIP_BUILD)" >&2
    exit 1
fi
if [ "$DEFAULT_WORKSPACE" != "@bundle/example" ] && [ ! -d "$DEFAULT_WORKSPACE" ]; then
    echo "default workspace is not a directory: $DEFAULT_WORKSPACE" >&2
    exit 1
fi

xml_escape() {
    printf '%s' "$1" | sed \
        -e 's/&/\&amp;/g' \
        -e 's/</\&lt;/g' \
        -e 's/>/\&gt;/g' \
        -e 's/"/\&quot;/g' \
        -e "s/'/\&apos;/g"
}

mkdir -p "$DIST"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN" "$APP/Contents/MacOS/deveco-code-desktop"
chmod 755 "$APP/Contents/MacOS/deveco-code-desktop"
if command -v strip >/dev/null 2>&1; then
    strip -x "$APP/Contents/MacOS/deveco-code-desktop" 2>/dev/null || true
fi

if [ -f "$ROOT/packaging/AppIcon.icns" ]; then
    cp "$ROOT/packaging/AppIcon.icns" "$APP/Contents/Resources/AppIcon.icns"
fi
if [ -f "$ROOT/packaging/first-run.txt" ]; then
    cp "$ROOT/packaging/first-run.txt" "$APP/Contents/Resources/首次打开说明.txt"
fi
BUILD_STAMP=$(date '+%Y-%m-%d %H:%M')
printf '%s\n' "$BUILD_STAMP" > "$APP/Contents/Resources/build-info.txt"
echo "build stamp: $BUILD_STAMP"

case "$ARCH" in
    arm64|aarch64) AGENT_PLATFORM=darwin-arm64 ;;
    x64|x86_64) AGENT_PLATFORM=darwin-x64 ;;
    *) AGENT_PLATFORM="darwin-$ARCH" ;;
esac
AGENT_RUNTIME="$ROOT/integrations/deveco-code/runtime/$AGENT_PLATFORM"
if [ ! -x "$AGENT_RUNTIME/bin/deveco" ]; then
    echo "built-in deveco-code runtime not found: $AGENT_RUNTIME" >&2
    echo "run: scripts/build-deveco-code.sh" >&2
    exit 1
fi
echo "bundling deveco-code runtime: $AGENT_RUNTIME"
mkdir -p "$APP/Contents/Resources/agent"
cp -R "$AGENT_RUNTIME/." "$APP/Contents/Resources/agent/"
chmod 755 "$APP/Contents/Resources/agent/bin/deveco"
find "$APP/Contents/Resources/agent" -name ".DS_Store" -type f -delete

if [ "$DEFAULT_WORKSPACE" = "@bundle/example" ]; then
    mkdir -p "$APP/Contents/Resources/example-workspace"
    cp -R "$ROOT/examples/generic-workspace/." "$APP/Contents/Resources/example-workspace/"
    find "$APP/Contents/Resources/example-workspace" -name ".homegraph" -type d -prune -exec rm -rf {} +
    find "$APP/Contents/Resources/example-workspace" -name ".DS_Store" -type f -delete
    BUNDLED_WORKSPACE="@bundle/example"
else
    BUNDLED_WORKSPACE="$DEFAULT_WORKSPACE"
fi

WORKSPACE_XML=$(xml_escape "$BUNDLED_WORKSPACE")
VERSION_XML=$(xml_escape "$VERSION")
cat > "$APP/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key>
    <string>zh_CN</string>
    <key>CFBundleDisplayName</key>
    <string>$APP_NAME</string>
    <key>CFBundleExecutable</key>
    <string>deveco-code-desktop</string>
    <key>CFBundleIconFile</key>
    <string>AppIcon</string>
    <key>CFBundleIdentifier</key>
    <string>com.deveco.code.desktop</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>CFBundleName</key>
    <string>$APP_NAME</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>$VERSION_XML</string>
    <key>CFBundleVersion</key>
    <string>1</string>
    <key>LSApplicationCategoryType</key>
    <string>public.app-category.developer-tools</string>
    <key>LSEnvironment</key>
    <dict>
        <key>DEVECO_RUNE_WORKSPACE</key>
        <string>$WORKSPACE_XML</string>
    </dict>
    <key>LSMinimumSystemVersion</key>
    <string>13.0</string>
    <key>LSMultipleInstancesProhibited</key>
    <true/>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>NSSupportsAutomaticGraphicsSwitching</key>
    <true/>
    <key>NSCameraUsageDescription</key>
    <string>DevEco Code Desktop 的鸿蒙模拟器使用摄像头模拟设备摄像头。</string>
    <key>NSMicrophoneUsageDescription</key>
    <string>DevEco Code Desktop 使用麦克风将你的语音转换为输入框文字。</string>
    <key>NSSpeechRecognitionUsageDescription</key>
    <string>DevEco Code Desktop 使用语音识别把你的语音转换为输入框文字。</string>
</dict>
</plist>
EOF

if [ "$(uname -s)" = "Darwin" ] && command -v swiftc >/dev/null 2>&1 && [ -f "$ROOT/packaging/voice-helper.swift" ]; then
    VOICE_APP="$APP/Contents/Resources/DevEcoVoice.app"
    mkdir -p "$VOICE_APP/Contents/MacOS"
    cat > "$VOICE_APP/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key>
    <string>zh_CN</string>
    <key>CFBundleDisplayName</key>
    <string>DevEco Code Desktop 语音</string>
    <key>CFBundleExecutable</key>
    <string>deveco-voice-helper</string>
    <key>CFBundleIdentifier</key>
    <string>com.deveco.code.desktop.voice</string>
    <key>CFBundleName</key>
    <string>DevEco Code Desktop Voice</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>$VERSION_XML</string>
    <key>CFBundleVersion</key>
    <string>1</string>
    <key>LSBackgroundOnly</key>
    <true/>
    <key>NSMicrophoneUsageDescription</key>
    <string>DevEco Code Desktop 使用麦克风将你的语音转换为输入框文字。</string>
    <key>NSSpeechRecognitionUsageDescription</key>
    <string>DevEco Code Desktop 使用语音识别把你的语音转换为输入框文字。</string>
</dict>
</plist>
EOF
    swiftc -O -swift-version 5 \
        -framework Speech -framework AVFoundation -framework Foundation \
        "$ROOT/packaging/voice-helper.swift" \
        -o "$VOICE_APP/Contents/MacOS/deveco-voice-helper"
    chmod 755 "$VOICE_APP/Contents/MacOS/deveco-voice-helper"
    if command -v codesign >/dev/null 2>&1; then
        codesign --force --sign - "$VOICE_APP"
    fi
fi

cat > "$APP/Contents/Resources/README.txt" <<EOF
DevEco Code Desktop $VERSION

双击应用会打开随应用分发的通用 TypeScript 示例工作区。
主窗口包含编辑器与对话两个一级工作区。
可用标题栏的“编辑器 / 对话”或 ⌘1 / ⌘2 直接切换；
对话视图按 ⌘F 在当前会话中查找（新对话时聚焦侧栏会话搜索），Enter / Shift+Enter 或 ⌘G / ⇧⌘G 循环切换命中，
Esc 关闭查找并返回消息输入框；重复 ⌘F 会全选已有查询，
结果覆盖消息、Markdown、思考、工具输出、压缩摘要、错误与任务计划并精确高亮，
当前命中位于折叠内容时自动展开，位于计划时打开检查器计划页并滚动定位；
点击侧栏搜索框可搜索本地与服务端会话，并自动定位命中的标题、消息或任务计划；
编辑器采用平直分栏，底部面板提供问题、输出、集成终端与调试页签；
项目任务与调试配置可在命令面板输入“运行任务”或“调试”选择，
任务会在底部集成终端执行；调试页签包含调试控制台、调用栈、监视、变量、启动配置与断点列表。
所有分栏均可拖拽调整，双击分隔条
恢复默认比例；⌘\\ 可拆分左右编辑组，⌥⌘→/← 在两个编辑组间切换焦点。
标签右键、项目文件右键与命令面板可在另一编辑组打开文件：源组保留当前文件，目标文件在另一组
获得焦点；尚未拆分时自动创建左右双组，两个组共享未保存缓冲区。
两个编辑组各自维护标签集合和顺序：新文件只进入焦点组，关闭只影响当前组，
标签可移动到另一组；同一文件同时出现在两组时共享未保存内容。
拆分状态下编辑组标签条支持拖拽重排与跨组拖拽移动：来源标签半透明，目标组按指针位置
打开插入间隙，松手落到该槽位并聚焦；移走某组最后一个标签会自动折叠空编辑组，
剩余标签顺序与共享缓冲保持不变，在非目标区松手则取消拖拽。
手动关闭拆分编辑器时，保留主组标签顺序并追加副组独有标签；主组为空时提升副组并保留活动标签。
退出、关闭窗口或切换工作区时会话会保存双编辑组的标签顺序、共享成员、各自活动标签与焦点，
重新打开后恢复，已删除的成员会被跳过。
每个打开文件的光标、选区方向与活动选区也会随会话恢复，越界偏移会回退到安全的 UTF-8 字符边界。
用户配置目录维护最多 24 个最近工作区的独立会话，切换项目后再返回会恢复该项目自己的标签、分屏、
活动文件与编辑器选区；旧版单一 session.json 仍会作为回退来源读取。
资源管理器提供“打开的编辑器”和按嵌套深度缩进的大纲，覆盖代码声明、Markdown 标题、
JSON/JSON5 属性与 TOML 节/键；Markdown 面包屑会显示当前标题层级。
Markdown 文件支持实时预览：按 ⇧⌘V、面包屑右侧“预览”或命令面板开启右侧分栏预览，
未保存编辑会立即刷新原生 Markdown 渲染结果；分隔条可拖拽并把比例写入 layout.json，
切换非 Markdown 文件时预览自动隐藏。相对路径按当前 Markdown 文件目录解析，本地图片由
原生图片缓存渲染，解码完成后自动重绘，缺失图片显示 alt 文本；从编辑器点击图片会切到
对话视图并在右侧浏览器预览原图。
预览中的任务清单复选框可直接点击（或聚焦后按 Enter/空格）勾选与取消：
会原地改写源缓冲里的 [ ] / [x] 标记并进入编辑器撤销历史，⌘Z 可回退。
代码块与差异块表头提供语言标签和复制按钮，Mermaid 图表由原生渲染器绘制为图形，
解析未完成时回退源码。
同一用户只允许启动一个 IDE 实例，重复启动会被实例锁阻止；AI 服务由应用内置的 deveco-code 运行时
按需启动，托管进程带有看门狗，IDE 退出、崩溃或被强制结束后会回收服务进程组，
下次启动也会清理旧版遗留的孤儿服务。
资源管理器同时显示 Git 状态：文件带 M / A / U / R / D / ! 徽标和状态色，文件夹显示
后代变更数量与最高优先级状态，暂存、提交或切换分支后会自动刷新。
文件树聚焦时按 ⌘C / ⌘X / ⌘V，或通过右键菜单可复制、剪切、粘贴文件和目录；
复制支持目录递归和多副本自动命名，不会覆盖现有项目；剪切会移动项目并更新已打开标签路径，
重命名或拖拽移动 TypeScript/JavaScript 文件与目录时，还会自动修正工作区内的相对导入和转导出路径，
保留扩展名、index 简写与引号风格，已打开缓冲的修正可整体撤销；
遇到目标冲突、符号链接或把目录复制到自身子树时会拒绝操作。
也可把文件或目录直接拖到目标文件夹或文件树空白区域移动：有效目标蓝色高亮，无效目标
红色提示原因，边缘连续自动滚动，松手后同步更新磁盘、已打开标签、编辑组与导航历史。
工作区搜索的“范围”支持包含/排除 glob（*、**、?、字符类、花括号备选与 ! 排除），
同一范围也会约束批量替换，并覆盖尚未保存的编辑器缓冲。
⌘P 中打开 路径:行[:列]、输入 > 命令、@ 当前文件符号、# 工作区符号；⇧⌘O 直接转到当前文件符号，
⌘T 直接转到工作区符号。命令面板支持多词与子序列模糊匹配，空查询优先显示最近使用的 16 条命令，
并在重启后从 command-history.json 恢复。
对话视图由内置 deveco-code 服务驱动，可附加当前文件、编辑器选区、终端输出、浏览器页面或本地图片作为消息上下文；
输入区底栏提供 +、工作区、权限模式胶囊、上下文用量、非默认模式、模型、麦克风与圆形发送/停止按钮；
默认 Build 模式不显示模式胶囊，/plan、/goal、/build 仍可直接切换；/ 与 @ 直接键入触发，
斜杠命令、@ 引用、命令搜索与提示词历史都是锚定在输入卡片上方 8pt 的非模态浮层，宽度跟随卡片、最高 260–286pt 列表独立滚动，
不会撑高输入卡片；点击浮层空白保持输入焦点，失焦到其他控件自动收起，@ 列表用方向键移动时自动滚入视野。
当前文件、编辑器选区、终端输出、浏览器页面与图片统一下沉到 + 弹层，已附加的上下文以胶囊行显示在输入框上方。
+ 弹层是锚定在按钮上方的 404pt 独立浮层，不在输入卡片内容流里，因此不会把底栏挤高或错位；
列表主体最高 420pt 并独立滚动，可以用 ↑↓、Home / End、Tab / Shift+Tab 移动，Enter 执行，Esc 或点击外部关闭。
终端右键菜单可把选区或全部输出加入 AI 上下文，+ 弹层中的“终端输出”有选区时取选区、否则取全部输出，
上下文检查页也提供对应按钮；超过 24 KB 的终端输出只保留最近行并标记截断。
浏览器页面可通过 + 弹层中的“浏览器页面”、上下文检查页“浏览器页面”按钮或右侧浏览器工具栏的“+”加入上下文：
原生 WKWebView 页面只提供地址与标题，投影为带 content="reference" 的 <browser> 链接引用；
回退阅读模式提供正文快照，取最近 24 KB 并标记 content="snapshot" 与可选的 truncated；
浏览器附件按规范化 URL 去重，同样计入 128 KB 总上限，点击上下文检查页中的浏览器附件会重新打开该地址。
+ 弹层中的“图片”与上下文检查页的“添加图片”调用系统原生多文件选择器，可多选 PNG、JPEG、WebP、GIF、BMP（单张 5 MB、合计 8 MB），
胶囊与检查页显示缩略图、格式与大小，点击图片附件会在右侧浏览器预览；发送时作为独立 file part
（data URL）追加在文本与 agent mention 之后，纯图片消息也可发送，输入区“发送”按钮会自动启用。
AI 输入框按 ⌘V 会先检查系统剪贴板：含文件时按工作区文件或图片附加；含 PNG 图片时写入内容寻址的
clipboard-images 缓存并按图片去重，重复粘贴会提示已在上下文中；纯文本仍按光标位置粘贴并刷新 / 与 @ 选择器。
检查器标签切换带入场过渡，点击文件或选区附件可回到检查器编辑器并恢复原选区，
点击图片附件则切到右侧浏览器预览，点击终端附件则切到检查器终端页签，差异标题栏的编辑按钮也可直接定位审阅文件。
每个会话会保存未发送的提示词与上下文附件元数据，切换会话、新建对话或退出后再次打开可恢复；
图片草稿保存绝对路径、文件名、MIME 与大小；终端附件同时保存截断后的最近输出快照；
会话行不再显示单独的“草稿”标记，避免标题与状态错位；侧栏搜索仍可命中草稿、图片文件名与终端附件标题，
清空消息会同时清除草稿；文件与选区正文仍在发送时从当前编辑器缓冲或磁盘读取。
上下文检查页对未打开的文件直接读取磁盘大小，已关闭文件的选区按需读取磁盘内容解析行列。
输入框为空或草稿光标位于文档开头时按 ↑ 浏览当前会话最近发送的提示词，↑/↓ 切换更早或更新内容，
Esc 返回原草稿；多行提示词中的方向键只在首行/末行触发历史，输入区会显示“历史提示词 n/m”。
每条用户消息可从原提问真实分叉出新会话，原提问会回填输入框；分叉点保留
动效分隔标记，失败会恢复按钮焦点并显示原因。
每条用户消息还可以“回退至此”：内置服务会恢复该点快照并保留回退边界，
当前对话只留下边界前的消息，原提问回填输入框；消息区上方出现恢复面板，
可逐条恢复或“恢复全部”，面板与行都带入场动效，操作中显示脉冲状态，
失败时保持原状态并把焦点还给按钮。下次发送时会用新提问替换回退内容。
最后一条已完成回复旁提供“重新生成”按钮，也可输入 /regenerate（别名 /regen）。
点击后会先回退到最后一条用户提问并等待服务端确认，再使用原提问、上下文与图片重新发送；
等待期间显示“重新生成中…”脉冲状态，旧回复在新回复成功提交后由服务端清理。
每条具有服务端标识的用户提问旁还提供“编辑并重新发送”，内联修改后先回退该提问再重发；
等待期间显示“正在替换提问…”脉冲状态，失败时保留编辑内容。
助手回复旁提供“有帮助 / 需要改进”反馈按钮，需要改进时可选择具体原因，
消息底部显示反馈摘要并支持重新调整；反馈随会话保存在本地，不上传到服务端。
会话支持重命名、归档 / 恢复、清空与删除；归档通过内置服务同步到服务端 time.archived，
收进可折叠的“已归档”分组并保留全部消息，操作中显示脉冲状态，失败会保持原状态并恢复按钮焦点；
搜索会自动展开已归档分组并参与匹配。
AI 侧栏标题栏右侧提供导出（分享图标）、摘要（清单图标）与“更多”（⋯）三个按钮：
对话标题栏左侧提供侧栏开关，⌘B 在 AI 视图复用同一动作：宽屏可折叠或恢复侧栏并让主区占满，
窗口宽度小于 880px 时改为 286px 左侧抽屉，打开时关闭检查器抽屉，点击遮罩、Esc 或切换会话都会收起；
/summary 会自动揭示侧栏或抽屉。
“更多”中可打开本地技能库、定时任务、工作区记忆、MCP 服务、通知中心或返回编辑器；
摘要面板汇总会话概览、输出内容、任务计划、后台进程、上下文来源与压缩摘要，
支持“导出 Markdown / 复制 Markdown”，Esc 或关闭按钮回到会话列表；命令面板也提供导出与复制命令：
导出会把标题、模式、消息、上下文标签、思考过程、工具记录、子 Agent 委派、错误与计划渲染为 Markdown，
写入工作区 .deveco/exports 并自动打开编辑器 Markdown 实时预览；复制则直接写入剪贴板。
标题栏的视图切换器和检查器标签都支持方向键、Home / End 漫游与自动切换；
检查器共八个页签：编辑、文件、上下文、计划、变更、任务、终端、浏览器；
⌥⌘1–8 可直接打开并聚焦对应页签，⌥⌘I 显示或隐藏检查器并保留当前页签，
命令面板也提供相同入口；窄窗口或页签带数量徽标时标签条可横向滚动，
“终端”和“浏览器”等靠后入口不会被裁掉。
AI 模式下的返回 / 前进会留在对话视图并重新展开检查器编辑器。
AI 对话默认跟随流式输出；向上阅读超过 120pt 时出现带淡入上移动效的“回到底部”按钮，
响应期间显示脉冲状态，鼠标点击或 Tab 聚焦后按 Enter 都可平滑回底并恢复自动跟随。
至少两条用户消息时右侧显示消息导航轨道，最多列出最近 18 条用户提问，更早内容以 +N 汇总，
当前项以加宽蓝色刻度高亮，点击刻度滚动到对应消息并播报；导航显示时自动预留右侧间距，
并让“回到底部”浮钮向左避让，避免相互遮挡。
检查器编辑页支持多标签、预览图标、双击固定、右键菜单、关闭和拖拽重排，
标签溢出时滚动并渐隐边缘，切换文档时编辑区以透明度和轻微上移入场；
窄窗口抽屉头部可直接关闭，文件检查页支持筛选工作区文件。
输入区底栏依次提供 +、权限模式胶囊、上下文、非默认模式、模型选择、麦克风与圆形发送/停止按钮；
默认 Build 模式隐藏，直接键入 /、@ 仍会打开对应选择器；
+ 弹层顶部提供命令与引用上下文，下方提供当前文件、编辑器选区、终端输出、浏览器页面、图片、
项目规则、工作区记忆和存在任务时的当前计划入口，点击后关闭弹层并回到对应流程；
键入 @ 会在光标处打开引用选择器，已有普通文本时 / 不会覆盖原文。
附加终端附件后输入区显示“终端快捷”，可一键填入“解释输出 / 分析错误”提示词（不覆盖自定义草稿）。
把图片或当前工作区文件从 Finder 直接拖到输入区即可加入 AI 上下文：悬停时输入区高亮并提示，
松开后图片按文件去重附加，工作区文本文件按相对路径去重附加（优先使用未保存缓冲），并切到“上下文”检查页；
项目外文本文件与目录会被跳过。
无选区时 ⌘C / ⌘X 复制或剪切整行；自动缩进开启时，多行粘贴会按目标行重新对齐缩进。
⇧⌥A 为选区包裹或移除块注释，无选区时在光标处插入成对标记并定位到中间。
将光标放在单词上或选中文本后，编辑器会低对比度高亮文档中的其他精确匹配；
⇧⌘L 可选择最多 512 个全部匹配项，设置中可关闭自动高亮。
⌃] / ⌃[ 可对当前行或选区增加或减少一个缩进级别，⌃J 合并当前行与下一行或选中的多行；
合并行会跳过空行、移除后续行前导缩进并保留单空格分隔与 CRLF。
⇧⌥→ / ⇧⌥← 可从光标按词、字符串、括号、行到文档逐级扩展或缩小选区，支持反向选择与 UTF-8；
括号识别会跳过字符串与注释中的伪标记，修改内容后会重置扩选历史。
⌘L 把当前行或部分选区扩展为包含行尾的整行选区，重复按下继续向下扩展一行，支持 CRLF 与多光标；
⇧⌥I 把多行选区折叠为各行行末光标，完整行落在行内容末尾，部分选区的末行光标落在选区终点。
⌘G 支持跳转到行或 行:列（例如 120:8），列号按 Unicode 字符计算、跳过 CRLF，
并可直接定位到尾随换行后的空行。
⇧⌘\ 在光标旁的圆括号、方括号或花括号及其配对位置之间往返跳转，
与编辑器括号高亮共用同一匹配结果，并保护多光标状态。
⌘D 与 ⌥⌘↑/↓ 支持多光标，⇧⌘T 可恢复
刚关闭的标签及选区。F12 转到定义，⇧F12 查找所有引用，⌘. 显示快速修复与代码操作，⌥⇧F 格式化文档，
鼠标悬停在标识符上会显示语言服务器符号信息，按 Esc 关闭；
编辑区 F2 重命名符号；
这些操作优先使用语言服务器，失败时回退到本地分析或内置格式化器。LSP 重命名会校验
文档版本、文本指纹、工作区路径、字符范围和重叠编辑，失败时回滚已写文件；
格式化同样校验活动文档、完整缓冲、字符范围和重叠编辑。
代码操作只展示能安全应用的 WorkspaceEdit，不会执行命令型操作。
本地引用与重命名支持 barrel 和多级转导出：重命名底层符号时保留
公开别名；文件树 F2 重命名文件。
AI 修改落盘后，对话流与右侧“变更”页会显示
行级差异，可按 Hunk 独立接受、回滚或重新接受，
也可逐文件或批量处理待审阅项；状态徽标切换带动效，支持 Tab 聚焦与 Enter 激活。
差异被截断时回退到文件级审阅。每次操作都会校验磁盘内容，避免覆盖人工修改；
点击变更卡片里的文件会切到“变更”页并滚动高亮对应条目，窄窗口自动展开检查器抽屉。
文件列表获得焦点后可用 ↑/↓ 循环切换审阅文件，并同步更新差异视图和高亮入场动效。
在对话输入框键入 @ 可按相关度搜索并引用子 Agent、历史会话或工作区文件
（技能与 MCP 只在设置页管理，不进入 @），Enter/Tab 插入、Esc 关闭。子 Agent 使用服务原生 agent part，
历史会话会改写为远端 session 引用，文件会附带当前缓冲区快照；也可以直接发送
精确的 @相对路径、@Agent名或会话标题。
在输入框首 token 键入 / 或从 + 菜单选择“命令”会打开统一命令入口；内置本地快捷命令
（/new、/undo、/redo、/retry、/regenerate、/summary、/compact、/fork、/export、/workspace、/open、/model、/permission、
/connect、/settings、/build、/plan、/goal、/ask、/context、/changes、/tasks、/terminal、/preview、
/library、/discover、/experts、/memory、/rules、/automations、/notifications）离线可用，服务端同名命令优先生效（goal 始终按客户端 Goal 模式处理）；
技能与 MCP 管理已迁入设置页，不再占用斜杠命令入口；
本地命令选中即执行，服务端命令插入 /name 后提交到 /session/{id}/command，未知命令仍按普通消息发送。
新会话首屏沿用 WorkBuddy 的大输入卡、场景胶囊与推荐提问层级，并加入 DevEco Code 紫蓝青棱镜光场与品牌徽章光环；
协议确认置于输入卡上方独立提示条，输入卡使用单层描边、底部细分隔线和状态感顶部光轨，不再嵌套双层边框。
推荐提问使用自然句式与内容自适应宽度；紧凑高度下徽章与标题缩小、输入区降为 3 行、推荐项改为换行网格。
提交 /fork（可附带关键词）会打开可搜索的历史提问分叉选择器，最新提问优先，支持方向键、Enter 与 Esc，
确认后复用服务端分叉流程并自动回填原提问。
连接后会读取内置服务可见的 Agent 主模式（Build / Plan / Ask），输入区默认隐藏 Build 模式按钮，
键入 /plan、/ask、/goal（以及手动 /build）可直接切换；模式胶囊只作为不可点击的状态标识，
已移除模式弹层选择器与 Shift+Tab / ⌘. 循环切换。Goal 是客户端一等模式：存在目标时显示绿色
准星 +「Goal」胶囊，右侧 × 清除目标并回到 Build，显式 Plan / Ask 优先于目标态。
Plan 模式禁止编辑，Ask 只读问答与检索，Goal 用于多轮目标交付。
模式随普通消息提交并按会话保存，切换会话、导入服务端会话、恢复历史或分叉时自动恢复，
旧会话默认回退到 Build，侧栏为非默认模式显示彩色徽标。
服务端通过 session.updated 切换模式（如确认计划后进入 Build）时界面会实时同步；
plan_write 工具卡片与右侧“计划”页都提供“打开计划”按钮，可在检查器编辑器打开
.deveco/plans 下的计划文件。Plan 模式生成计划后，输入区上方会出现「计划已就绪」审批卡片，
可预览步骤并“批准并开始执行”（自动切回 Build 并发送执行指令），或“继续修改”回到输入框调整计划。
输入区底栏的“上下文”按钮以紧凑图标显示最近一次回复的上下文用量（百分比
与已附加上下文数量，75% / 90% 起变色提醒），点击打开上下文检查器，悬停或聚焦可查看
输入、输出、推理、缓存读写与模型窗口等明细；模型选择器展示模型上下文窗口。用量随会话保存，
重启或切换会话后恢复，回退与清空会同步更新。
模型选择按钮显示当前模型并打开模型选择器；选择器按 Provider 提供“配置凭证”入口与“已配置”徽标，
弹层内可直接保存掩码 API Key 或完成 OAuth 浏览器授权（重新打开授权页、填写授权码或确认自动回调），
凭证只发送到本地 deveco-code 服务，错误信息会脱敏；成功后自动刷新凭证与模型目录，
浏览器授权等待在后台线程进行，不阻塞其他操作。模型选择器还会为支持推理档位的当前模型显示
“推理档位”一行，可直接选择默认或具体档位；默认档位下底栏不常驻“推理”胶囊，选中非默认档位后
才显示紧凑胶囊。输入区底栏会按真实文本宽度逐级折叠：先隐藏推理档位，再收起箭头与次要文字，
随后隐藏工作区与上下文按钮，让模型名称在剩余空间内截断；语音、排队/停止与发送按钮始终保留在输入卡片内。
输入区底栏提供胶囊式权限模式按钮（请求批准 / 帮我批准 / 完全访问），展开的菜单可切换策略，
并在下方汇总主会话与子 Agent 的待处理请求，逐项选择“拒绝 / 始终允许 / 仅一次”。
请求批准显示所有请求；帮我批准仅对风险命令、外部路径、网络访问或未知权限请求确认，
工作区只读与编辑操作自动以 once 回复；完全访问自动允许全部请求。策略写入 agent-sessions.json，
切换时立即处理当前待处理项，请求解决后徽标与菜单实时更新；按 Esc、选择策略或继续输入会关闭菜单。
输入区底栏的麦克风图标按钮仅 macOS 可用，首次使用需授权麦克风与语音识别权限；
语音由内嵌的 DevEcoVoice 组件调用系统 Speech 与 AVAudioEngine 实时识别，partial / final 文本
写入当前光标位置并保留已有草稿与光标前后内容；识别中显示状态条，可再次点击麦克风或按 Esc
结束并保留识别文本；手动修改输入内容、发送消息或切换会话时会自动取消。
主回复、子 Agent 会话与浏览器正文使用原生 Markdown 渲染，支持标题、列表、表格、
引用、带语言高亮的代码块、差异块、Mermaid 图表与链接，可复制源文本并在窄侧栏中滚动宽内容或任意断行。
围栏代码块与差异块的表头提供语言标签和复制按钮，Mermaid 由原生渲染器绘制，语法未完成时回退源码；
助手完成态回复的代码块把“存为文件”“插入编辑器 / 替换选区”与“复制”直接内联在表头，不再重复渲染代码卡片。
本地 Markdown 图片按工作区相对路径、绝对路径或 file:// 解析并异步解码，缺失目标显示 alt 文本，
解码完成后自动重绘；从编辑器点击已渲染图片会切换到对话视图并在右侧浏览器预览。
浏览器阅读模式同样使用原生 Markdown 渲染正文，本地页面中的相对图片按当前 file:// 页面所在目录解析并
异步解码，解码完成后自动重绘，缺失时显示 alt 文本，点击已渲染图片在右侧浏览器预览。
主会话与子 Agent 的 reasoning 内容会显示为独立“思考过程”卡片：流式生成时自动展开并实时跟随，
完成后默认收起，可点击固定展开；正文复用原生 Markdown，并限制在独立滚动区内。
文本增量早于 part 元数据到达时会先暂存，类型确认后去重合并，不会把思考内容混进正式回复；
恢复、分叉、导出与本地会话持久化都会保留完整思考内容。
尚未导入的服务端会话会单独列在侧栏；点击即可回放消息、工具调用、重试错误与任务计划，
恢复过程使用载入动效，失败后可从原入口重试。
会话侧栏支持多关键词搜索标题、消息、上下文、工具输出、错误与任务计划，
并同步过滤服务端会话标题和 ID；匹配计数、无结果提示与列表入场均带动效。
deveco-code 通过 todowrite 提交的任务计划会实时显示在发送区上方，
并可在右侧“计划”检查页查看进度；计划随会话保存和恢复。
Agent 处理中仍可继续输入并按 Enter 或点击“排队”，提示词会携带当前上下文与图片快照进入
输入区上方的队列面板；当前任务空闲后按 FIFO 自动发送，面板支持查看条数/上下文数量、
移除单条和清空。请求失败时队列暂停并可手动“继续发送”，点击“停止”或切换会话会清空队列。
连续的思考与工具调用会按真实执行顺序合并到同一条紧凑的左侧竖线时间线，不再使用外层卡片框；
悬停或键盘 Tab 聚焦时显示 chevron，展开后保留轻量背景、左上细线与详情区入场动效；
工具行支持展开/收起与独立滚动查看长输出，错误默认展开，
展开时详情区带入场动效；标题、命令或输出首行中的工作区文件路径会显示“打开”按钮，
可切到检查器编辑器并聚焦，窄窗口自动展开抽屉。助手回复中的工作区文件路径也会
显示为最多 4 个“相关文件”按钮，点击后同样在检查器编辑器中打开并聚焦。
可复制净化后的完整输出；bash 调用提供“终端运行”按钮，
会在底部集成终端（对话视图为右侧终端检查器）中重新执行该命令；webfetch 卡片会解析目标
HTTP(S) 地址并提供“打开浏览器”按钮，直接切到右侧浏览器页加载页面。
task / subtask 工具会保留 Agent、描述、委派提示词、后台标记与子会话 ID；
工具卡片可点“查看任务”，在右侧“任务”页汇总运行状态，并按需从 deveco-code
加载真实子 Agent 消息；随后持续接收该子会话的流式 Markdown、思考过程、工具状态和计划，
加载失败可重试，不会覆盖主对话或其它子任务。旧会话会从任务输出回填缺失的
子会话 ID，任务结果去除 XML 包装，长委派提示词限制在独立滚动区并避免重复；
task 卡片不会误显示为可执行的终端命令。子 Agent 的权限与提问会显示在
对应任务详情中，并按原始会话回复；任务汇总会提示待确认数量。
“终端”检查页复用编辑器底部面板的同一套 PTY、标签、分栏、查找和历史，空闲时自动启动并聚焦。
“浏览器”检查页支持 http(s)、裸域名（默认 https）、localhost / IP / 带端口的开发主机
（默认 http）、file:// 与工作区 HTML / Markdown，提供地址栏、后退、前进、刷新、
相对链接、根路径解析与系统浏览器打开。macOS 上由宿主在原生 NativeView 中的系统
WKWebView 完整渲染并执行页面脚本，支持面板内表单、手势导航，target="_blank" 与
window.open() 也在当前面板打开，地址栏随导航/重定向自动同步且不覆盖手动输入；
本地 Markdown、纯文本、源码与配置类文件（如 .md、.txt、.ts、.rs、.json、.yaml）在 macOS 上也优先
进入阅读模式而不是交给 WebKit 当作纯文本页；
其它平台或原生宿主不可用时回退到后台 ureq 抓取的原生 Markdown 阅读模式
（不执行脚本，单页上限 2 MiB，保留表格）。
deveco-code 请求权限或提问时会自动进入对话视图并滚动聚焦对应卡片，
卡片带入场动效；权限卡可用 Tab 在拒绝、始终允许与仅一次间移动，
按 Enter 或点击确认，多题提问可按 Enter 逐题填写，完成后都会返回消息输入区。
子 Agent 的同类请求在任务详情内操作，同时也会汇总到输入区底栏的权限模式菜单，
回复始终发往对应子会话，不会串到主会话。
终端可从标签条、底部面板或运行工具栏的“拆分”按钮，以及右键菜单和命令面板拆成左右两栏；
两栏各自维护标签、活动会话和 PTY 尺寸，新终端只加入当前焦点栏。左/右栏以顶部强调线标识焦点，
查找、清空、停止、重启和切换标签只作用于焦点栏；合并分栏或关闭副栏最后标签会保留会话。
分隔条支持拖拽、键盘微调与双击复位，终端比例随 layout.json 持久化。
PTY 启动后、shell 首轮输出前的快速输入会先排队，待就绪或超时后按顺序写入，
避免登录 shell 初始化期间丢失或污染最初键入的命令。
终端标签支持拖拽重排，也能在主/副终端分栏之间拖拽移动：拖拽时来源标签半透明，目标栏按指针位置
打开插入间隙；移走某栏最后一个标签会自动折叠空分栏，合并后仍保留各会话的 PTY 与输出；
在非目标区松手取消拖拽不会改变标签顺序。窄分栏下标签条横向滚动并在边缘渐隐，
新建或切换时自动把活动标签滚入视野。
双击标签或右键“重命名终端…”可命名（留空恢复默认），标签右键可关闭其他、右侧或当前分栏全部终端；
命令面板提供“重命名当前终端”和“关闭当前终端”。
终端支持 ⌘F 查找、拖拽/双击/三击选区、⌘A/⌘C 复制，
以及按工作区保存的命令历史，可从终端工具栏“历史”重新运行。
设置（⌘,）以整页双栏布局呈现：左侧导航顶部提供搜索框，可查找 6 个分类与全部设置项并高亮命中文字，
支持空格分隔的多关键词与中英文同义词；↑/↓ 在当前结果间循环并自动滚动，Enter 或点击会切换分类、
把目标行滚动到视口中部并播放约 1.6 秒高亮，无匹配时显示空状态；打开设置即聚焦搜索框可直接键入，
也可按 ⌘F 重新聚焦（重复按下全选已有查询），Esc 先清空查询并保持焦点、再次按下才关闭设置。
设置页内置“技能”和“MCP 服务”完整管理分类，沿用双栏/列表布局与右上角操作栏，不压缩在小型设置卡片中。
编辑器设置可开启保存时格式化；TypeScript 与 JavaScript 缓冲会在写入前
使用内置格式化器，格式化结果可单独撤销并尽量保留光标位置。
离线分隔符诊断会按语言跳过字符串与注释，Rust 额外支持生命周期、字符/原始/多行字符串
和嵌套注释，C/C++ 支持原始字符串与数字分隔符，避免把合法字面量误报为语法错误。
编辑器底部“调试”页签提供标准 DAP 调试（F5 启动时自动打开）：在 .deveco/launch.json
（兼容旧版 .rune/launch.json）或 .vscode/launch.json
配置 adapter.command，F5 启动或继续、⇧F5 停止、F6 暂停、F9 断点，
F10/F11/⇧F11 单步；支持调用栈、可持久化监视表达式、多层变量树和调试
控制台表达式。暂停或切换栈帧时会自动重算监视项并显示适配器错误。
断点、所选配置与监视表达式按工作区保存。语言运行时和外部调试适配器需另行安装。
语言服务器默认从 PATH 发现 rust-analyzer、typescript-language-server、
clangd、gopls、Pyright/pylsp 和 JSON 语言服务器，也可用工作区
.deveco/lsp.json（兼容旧版 .rune/lsp.json）配置命令、参数、环境变量、扩展名和 initializationOptions。
服务器在后台启动并同步打开文档；补全、悬停符号信息、F12 转到定义、⇧F12 查找引用、F2
重命名、⌥⇧F 格式化和 ⌘. 快速修复优先使用服务器结果；定义与引用失败时回退到本地分析，
在 TypeScript/JavaScript 的 import 或 export ... from 模块路径上按 ⇧F12 会列出目标模块定义与工作区内所有导入、
转导出该模块的位置，并忽略注释、普通字符串、包名和工作区外路径；
TypeScript/JavaScript 格式化失败时回退到内置格式化器。
问题面板会合并服务器诊断，状态栏显示 LSP 状态；
崩溃后可在下一次编辑或显式补全/定义操作时重启。语言服务器需另行安装，
语言专属能力取决于所配置的服务器。
可从 Finder 把文件或单个项目文件夹拖进窗口；悬停时会显示
打开目标，项目内文件直接加入标签，外部同目录文件或项目文件夹
会在没有未保存缓冲时切换工作区。
⌃PageUp/PageDown、⇧⌘[/] 可循环切换编辑器标签，F8 / ⇧F8
定位下一个或上一个问题并高亮问题面板中的对应条目。
快速打开产生的预览标签可直接被下一次打开替换，双击或右键“固定标签页”
即可固定。⌘K ⌘L 切换折叠，⌘K ⌘0 / ⌘K ⌘J 全部折叠或展开，
⌥⌘[ / ⌥⌘] 折叠或展开光标处代码；命令面板与编辑器右键菜单还提供
选中文本大小写转换、行排序和尾随空白修剪。

默认工作区：Contents/Resources/example-workspace（首次打开时复制到
~/Library/Application Support/DevEco Code Desktop/workspaces/example-workspace，服务和编辑都发生在用户数据目录，
不会改写已签名的 App 包）
打开其他工作区：open -a "$APP_NAME" --args --workspace /path/to/project
也可以设置 DEVECO_RUNE_WORKSPACE。
EOF

if command -v codesign >/dev/null 2>&1; then
    codesign --force --deep --sign - "$APP"
    codesign --verify --deep --strict --verbose=2 "$APP"
fi

rm -f "$ZIP" "$DMG" "$DIST/SHA256SUMS.txt"
ditto -c -k --keepParent "$APP" "$ZIP"

STAGING=$(mktemp -d "${TMPDIR:-/tmp}/deveco-rune-dmg.XXXXXX")
trap 'rm -rf "$STAGING"' EXIT
ditto "$APP" "$STAGING/$APP_NAME.app"
ln -s /Applications "$STAGING/Applications"
cp "$APP/Contents/Resources/README.txt" "$STAGING/README.txt"
if [ -f "$ROOT/packaging/first-run.txt" ]; then
    cp "$ROOT/packaging/first-run.txt" "$STAGING/首次打开说明.txt"
fi
hdiutil create \
    -volname "$APP_NAME" \
    -srcfolder "$STAGING" \
    -ov \
    -format UDZO \
    "$DMG" >/dev/null

(
    cd "$DIST"
    shasum -a 256 "$(basename "$ZIP")" "$(basename "$DMG")" > SHA256SUMS.txt
)
if [ -f "$ROOT/packaging/first-run.txt" ]; then
    cp "$ROOT/packaging/first-run.txt" "$DIST/首次打开说明.txt"
fi

echo "Created:"
echo "  $APP"
echo "  $ZIP"
echo "  $DMG"
