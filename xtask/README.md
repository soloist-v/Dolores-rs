# 构建任务

`xtask` 统一负责 Sidecar 的依赖安装、前端检查与构建、浏览器扩展 CRX、原生编译和打包。`scripts/` 中的三个 Bash 脚本只定位仓库并转发参数，可从任意工作目录调用。直接使用 Cargo 的入口也支持 Windows PowerShell。

## 使用

在仓库根目录执行：

```bash
cargo xtask build linux
cargo xtask build windows

# 与以上命令等价
./scripts/build-linux.sh
./scripts/build-win.sh

# Bazzite 等宿主机缺少构建依赖时，使用已有的开发容器
./scripts/build-linux.sh --container fedora-dev
./scripts/build-win.sh --container fedora-dev

# 只查看计划，不调用 npm、Tauri 或容器，也不修改构建产物
./scripts/build-win.sh --container fedora-dev --dry-run

# 只生成可独立运行的桌面程序，仍然检查、构建并嵌入前端
./scripts/build-linux.sh --container fedora-dev --no-bundle

# 选择包格式、限制编译并发、复用已安装的前端依赖
cargo xtask build linux --bundles deb,rpm --jobs 2 --skip-install
cargo xtask build windows --target aarch64-pc-windows-msvc

cargo xtask build --help
```

默认构建 release：Linux 生成 AppImage，Windows 生成 NSIS 安装包。使用 `--debug` 可构建内嵌页面的 debug 版本；使用 `--no-bundle` 生成桌面可执行文件和浏览器扩展包。Linux 需要在与目标相同的 Rust host 上原生构建，暂不配置 Linux 跨架构 sysroot。

每次默认执行 `npm ci`，依赖版本由 `apps/sidecar/package-lock.json` 决定。依赖已安装时可传 `--skip-install`。`--skip-frontend` 复用已有 `apps/sidecar/dist`，缺少 `dist/index.html` 会立即报错。正常构建中的前端命令只执行一次，xtask 通过临时配置关闭 Tauri 的重复构建钩子，保留平台专属窗口等配置。

桌面构建会先执行浏览器 MCP 构建，为相同 target 和模式生成共享原生桥接程序、Chrome/Edge CRX3 和 Firefox ZIP，并嵌入 Sidecar。CRX 和 Firefox ZIP 同时复制到 Dolores 可执行文件旁，`--no-bundle` 也会输出。`--skip-install`、`--offline`、`--jobs`、`--container` 同时应用于浏览器构建；`--skip-frontend` 只复用 Sidecar 页面。独立执行 `cargo xtask browser`，完整浏览器产物位于 `dist/browser-mcp/<rust-target>/<release|debug>/`。

首次构建自动生成 `.local/build-keys/browser-mcp.pem`（Git 忽略），后续复用以保持扩展 ID。跨机器/CI 使用 `DOLORES_BROWSER_SIGNING_KEY` 指向同一 RSA PEM 私钥；私钥需单独备份，不会进入产物。公钥同时用于 CRX 签名、解压扩展 manifest 和原生桥接注册。Firefox ZIP 是未经过 Mozilla 签名的开发包。

`--offline` 为 npm 和 Cargo 开启离线模式；Android SDK、Windows SDK 和打包工具也需要预先准备或缓存，平台工具自身的下载不由该选项控制。`--container NAME` 将所有构建命令放入已有 Distrobox 容器，并在容器内显式传入 Cargo 输出目录和离线设置；不会创建容器或安装系统软件。

## 内置运行时

桌面构建自动准备完整 Python 3.13、uv 和最新稳定 Node.js 分发，发布到 dist 并打入安装包。
可独立运行 `cargo xtask runtimes --target <target>`；`--refresh` 强制重新准备，
`--offline` 只接受完整且校验通过的缓存。在线构建检查最新 Node 版本。
运行时版本、目标平台、下载来源和校验记录保存在清单；不执行目标平台的解释器，
支持 Linux 上准备 Windows 分发。细节见 [内置运行时](../docs/bundled-runtimes.md)。

## 工具链

- 通用：Rust stable、构建主机 uv、Node.js/npm、wasm-pack、`wasm32-unknown-unknown` 和项目目标所需的 Rust target。浏览器扩展使用 `apps/browser-mcp/package-lock.json` 安装构建依赖，运行时不需要 Node.js。离线构建还需在 PATH 中提供与 WASM crate 匹配的 wasm-bindgen。`cargo xtask` 本身只依赖 Rust，`--dry-run` 不要求安装其他构建工具。
- Linux：GTK 3、WebKitGTK 4.1、编译器及对应的 Tauri 原生开发依赖；AppImage、deb、rpm 还需要各自的打包依赖。默认目标为运行 xtask 的 Linux host。
- Windows 本机：MSVC C++ 工具链及 Windows SDK。默认目标为本机的 MSVC Rust host，支持 NSIS 和 MSI。
- Linux/macOS 构建 Windows：安装 `cargo-xwin`、LLVM/Clang（包括 `clang-cl`、`lld-link`、`llvm-lib`、`llvm-rc`）及 Windows Rust target；生成 NSIS 包还需可用的 NSIS stubs/plugins。xtask 自动选择 `cargo-xwin` runner，默认目标为 `x86_64-pc-windows-msvc`；跨平台不支持 MSI。详见 [Tauri Windows 构建说明](https://v2.tauri.app/distribute/windows-installer/#build-windows-apps-on-linux-and-macos)。

工具链配置使用正常的 PATH、Cargo 配置和 `cargo-xwin` 缓存，不依赖本机用户目录或 `/tmp` 下的临时编译器路径。

在 Fedora 开发环境中，NSIS 分成多个软件包。`mingw-nsis-base` 只有编译器和公共资源，默认的 `zlib-x86-unicode` stub 及 x86 插件由 `mingw32-nsis` 提供；即使打包 x64 应用，也需要这些安装器资源。在实际执行构建的环境中安装：

```bash
# 已经位于 fedora-dev 内时
sudo dnf install mingw32-nsis

# 从宿主机安装到开发容器
distrobox enter fedora-dev -- sudo dnf install mingw32-nsis
```

Windows NSIS 交叉打包现在先运行 `makensis -VERSION`，检查编译器能否初始化默认 stub；检查失败会在浏览器扩展、前端和 Rust 编译之前停止，并提示所缺的软件包和 `NSISDIR` 配置。`--container` 会在指定容器内检查，`--no-bundle` 和 Windows 原生构建跳过该检查，`--dry-run` 只打印命令。该检查不会自动安装系统依赖。文件归属可见 [Fedora mingw32-nsis 文件清单](https://packages.fedoraproject.org/pkgs/mingw-nsis/mingw32-nsis/fedora-44.html#files)。

部分较新的 Linux 系统中，linuxdeploy 自带的旧版 `strip` 无法处理系统库的 `.relr.dyn` 段。xtask 在 AppImage 打包阶段自动设置 `NO_STRIP=1`，避免这类失败；该设置也会传入指定的容器，不影响 Rust 编译和其他格式的打包。

AppImage 打包工具还可能从 GitHub 下载启动 runtime。如果仓库中已有 `target/appimage-runtime-<架构>`（例如 `target/appimage-runtime-x86_64`），xtask 会通过 `LDAI_RUNTIME_FILE` 优先复用该文件，避免重复下载；显式设置的 `LDAI_RUNTIME_FILE` 优先。已经在 `fedora-dev` 内执行脚本时无需指定 `--container`。

## 产物

最终产物统一收集到仓库根目录的 `dist/`，按 Rust target 和构建模式分开存放。Cargo 编译缓存与打包中间文件继续保留在 `target/`，方便增量构建。桌面构建分为编译和打包两步：编译成功后立即复制可执行文件并打印路径，然后打包并收集选定格式的安装包：

```text
dist/<rust-target>/<release|debug>/runtimes/manifest.json
dist/<rust-target>/<release|debug>/dolores[.exe]
dist/<rust-target>/<release|debug>/dolores-browser-chrome.crx
dist/<rust-target>/<release|debug>/dolores-browser-edge.crx
dist/<rust-target>/<release|debug>/dolores-browser-firefox.zip
dist/<rust-target>/<release|debug>/bundle/<package-format>/
```

例如 Windows x64 安装包位于 `dist/x86_64-pc-windows-msvc/release/bundle/nsis/`。包名与版本仍由 Tauri 配置决定；只收集安装包及对应签名，不复制 `.AppDir` 等中间文件。同名文件会被替换，其他版本的安装包和程序旁的数据会保留。`--no-bundle` 收集可执行文件和浏览器扩展包，`--dry-run` 仅打印计划，不创建或修改 `dist/`。编译失败时保留旧产物；打包失败时返回非零退出码，但已编译的程序仍可在 `dist/` 中找到，不会把失败或残缺的安装包复制进去。

前端资源的构建目录仍是 `apps/sidecar/dist/`，由 Tauri 嵌入应用；它与根目录的最终产物目录用途不同。

AppImage 启动时保留包内 `usr` 作为工作目录，供 WebKit 查找打包的辅助进程和库。数据、桌面设置及 `${exe_dir}` 则使用实际 `.AppImage` 文件所在目录，避免写入临时的只读挂载目录。

## Android 入口

```bash
./scripts/build-android.sh --dry-run
cargo xtask build android --target aarch64-linux-android --bundles apk,aab --dry-run
```

当前仅完成构建入口，**尚未适配 Android 应用**。默认目标为 ARM64，默认格式为 APK，也支持 AAB；Rust target 会转换为 Tauri 的 ABI 名称。实际构建前会检查 Android 工程；目前运行会明确报错，不安装依赖、不开始前端构建，也不会声称生成了 APK。

后续单独完成移动入口、桌面专属能力的平台隔离，以及 Android SDK/NDK/JDK 配置后，在 `apps/sidecar` 执行 `npm run tauri -- android init` 生成工程，再通过同一脚本构建。xtask 从 Tauri/Gradle 的标准目录 `apps/sidecar/src-tauri/gen/android/app/build/outputs/{apk,bundle}/` 收集当前构建模式的 APK/AAB，放到 `dist/<rust-target>/<release|debug>/bundle/{apk,aab}/`，保留包内的变体目录结构；此阶段尚未验证移动编译与签名发布。
