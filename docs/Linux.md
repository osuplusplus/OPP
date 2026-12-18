# OPP Linux 使用与构建

OPP 支持 Linux 桌面环境。在线功能、本地资源、Stable/lazer 游戏会话、收藏夹、o!rdr、Danser 本地渲染、tosu/OBS 和常用工具均可直接使用；默认打开端设置和显示器伽马当前仅支持 Windows。

## 安装

Arch Linux 及衍生版可通过 AUR 安装 `opp-bin`（官方 Release deb 的重打包，运行库依赖随包解析）：

```bash
yay -S opp-bin    # 或 paru -S opp-bin
```

ffmpeg、danser、tosu、osu! 客户端等外部程序为可选依赖，按需另行安装。其他发行版从 [Releases](https://github.com/osuplusplus/OPP/releases/latest) 获取 AppImage 或 deb，运行依赖见下节。

## 运行前准备

Linux 桌面需要：

- WebKitGTK 4.1，用于显示 Tauri 界面；
- D-Bus 与 Secret Service 实现，例如 GNOME Keyring 或 KWallet，用于保存 OAuth Token、Client Secret 和 OBS 密码；
- `osu-wine`（Stable）或 `osu-lazer`（lazer）启动命令；
- 托管 tosu 需要系统安装的 tosu、PolicyKit 和 Python 3，详见下文；
- 使用 Danser 本地渲染时，PATH 中需要 `danser` 和 `ffmpeg`；Trainer 变速或截取同样依赖 `ffmpeg`；
- 本地谱库音乐和谱面试听使用 Rust 音频引擎，通过 ALSA 输出并通过 D-Bus MPRIS 接入系统媒体控制；皮肤音效等网页音频仍需要 WebKitGTK 的 GStreamer 音频插件。

在 Debian/Ubuntu 上构建时，可先安装 Tauri 2 和凭据后端所需依赖：

```bash
sudo apt update
sudo apt install \
  libwebkit2gtk-4.1-dev \
  build-essential \
  curl \
  wget \
  file \
  libxdo-dev \
  libssl-dev \
  libayatana-appindicator3-dev \
  librsvg2-dev \
  libdbus-1-dev \
  libasound2-dev \
  gstreamer1.0-plugins-good \
  pkg-config
```

其他发行版请按 [Tauri 2 官方前置依赖说明](https://v2.tauri.app/start/prerequisites/) 安装对应软件包。

## 从源码运行

除系统依赖外，还需要 Node.js 22+、pnpm 11+ 和 Rust stable：

```bash
pnpm install
pnpm tauri dev
```

质量检查与通用发布步骤见[架构与开发](./架构与开发.md#质量门槛)。生成本地主程序：

```bash
pnpm tauri build
```

仓库默认关闭 Tauri bundle，主程序位于 `src-tauri/target/release/opp`。Release 工作流显式选择 AppImage 和 deb；本地生成相同格式可运行：

```bash
pnpm tauri:build -- --bundles appimage,deb
```

`pnpm tauri:build` 是 `tauri build` 的包装脚本：Linux 下构建 AppImage 后会自动打 Wayland 兼容补丁（见下文），Release 工作流也通过同一脚本执行。

AppImage 补丁还会移除包内的 `usr/bin/xdg-open`。Tauri opener 通过 PATH 查找系统打开器，而 AppImage 会把自身的 `usr/bin` 放在 PATH 前面；保留这个副本会遮蔽桌面环境提供的打开器，导致 OAuth 授权链接在部分桌面环境中无法打开浏览器（见 issue #47）。

除 PATH 遮蔽外，AppImage 运行时注入的 `LD_LIBRARY_PATH` 等动态链接器变量也会随子进程继承：`xdg-open` → `kde-open` 等系统程序因此混载 AppImage 内置库与系统库，符号不匹配时崩溃（SteamOS 上 OAuth 打不开浏览器，见 issue #51）。OPP 在启动早期检测 `APPDIR` 环境变量，把其中指向 APPDIR 的加载器注入从自身环境中剥离；OPP 自身的内置库之间由 linuxdeploy 写入的 `$ORIGIN` RUNPATH 兜底，子进程则回到纯净的系统库解析环境。非 AppImage 运行（dev、deb）不受影响，用户自行设置的同名变量条目会原样保留。

打包后仍须在目标发行版验证运行依赖和桌面集成。图池 URI 注册依赖 `xdg-mime` 与 `update-desktop-database`；便携程序移动后需从新位置启动一次。

## tosu 与 OBS

Linux 上的 tosu 读取 Wine 进程内存时需要额外权限。OPP 通过 `/usr/bin/pkexec` 弹出 PolicyKit 图形授权窗口，使用系统 Python 3（`/usr/bin/python3`）和 `/proc/self/fd` 启动并管理子进程。停止托管或退出 OPP 会关闭管道，通知看门狗终止本次启动的实例。

托管启动按顺序查找 `/usr/bin/tosu`、`/usr/local/bin/tosu`、`/opt/tosu/tosu`。首个找到的程序及各级目录必须归 root 所有，禁止符号链接以及组和其他用户写入。请使用可信系统安装，并确保它加载的配置、插件和依赖也由管理员维护。托管进程使用独立的系统环境，不继承用户的 PATH 或个人配置。

使用个人目录安装、其他路径或缺少上述依赖时，请在外部自行启动 tosu。OPP 仍可连接已有实例，外部实例需在启动处停止。

OBS WebSocket 默认地址仍为 `ws://127.0.0.1:4455`。桌面会话必须提供可解锁的 Secret Service，否则 OPP 无法安全保存密码和 OAuth 凭据。

## Danser 本地渲染

Linux 使用 danser-go：在 PATH 中查找 `danser` ，ffmpeg 可来自 Danser 发行包或系统 PATH。danser-go 的 settings 保存在 `~/.config/danser`（而非可执行文件旁边）。

渲染时 OPP 会基于你当前选择的 settings profile 生成专用的 `opp.json`，把录制输出目录指向导出目录，不会改动你自己的配置文件。可用以下命令检查依赖是否就绪：

```bash
command -v danser
command -v ffmpeg
```

## Wayland 渲染问题

AppImage 在构建后会由 `scripts/patch-appimage.mjs` 自动修补（Release 与 `pnpm tauri:build` 均已接入）：删除包内捆绑的 `libwayland-client`（它来自构建机 Ubuntu 22.04，与运行时的系统 Mesa libEGL 不匹配，会让 WebKit 在创建 EGL 显示时直接报 `EGL_BAD_PARAMETER` 退出，窗口只剩灰色背景），改为运行时加载系统同名库；同时保留用户显式设置的 `GDK_BACKEND`。修补在 Wayland 桌面（KDE/GNOME）无需任何环境变量即可正常渲染。

从源码直接运行主程序（非 AppImage）时链接的就是系统库，不存在该问题。若仍出现窗口无法启动、黑屏或渲染异常，通常与 WebKitGTK 的 DMA-BUF 渲染器有关，可在启动前关闭它：

```bash
WEBKIT_DISABLE_DMABUF_RENDERER=1 ./opp
```

## 已知平台限制

- `.osz` / `.osk` 默认打开端依赖 Windows 注册表，Linux 不显示该设置。
- 显示器伽马依赖 Windows GDI，Linux 不显示该工具。
- 实时回放预览使用 X11 原生窗口；Wayland 会话需有可用的 XWayland，须单独验证缩放和输入行为。
- Stable 在 Linux 上通常运行于 Wine；收藏夹写回前仍需关闭游戏，避免覆盖游戏正在写入的数据。
