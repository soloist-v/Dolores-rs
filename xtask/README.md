# 构建任务

`xtask` 统一负责 Sidecar 的依赖安装、前端检查与构建、原生编译和打包。`scripts/` 中的三个 Bash 脚本只定位仓库并转发参数，可从任意工作目录调用。直接使用 Cargo 的入口也支持 Windows PowerShell。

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

默认构建 release：Linux 生成 AppImage，Windows 生成 NSIS 安装包。使用 `--debug` 可构建内嵌页面的 debug 版本；使用 `--no-bundle` 只生成桌面可执行文件。Linux 需要在与目标相同的 Rust host 上原生构建，暂不配置 Linux 跨架构 sysroot。

每次默认执行 `npm ci`，依赖版本由 `apps/sidecar/package-lock.json` 决定。依赖已安装时可传 `--skip-install`。`--skip-frontend` 复用已有 `apps/sidecar/dist`，缺少 `dist/index.html` 会立即报错。正常构建中的前端命令只执行一次，xtask 通过临时配置关闭 Tauri 的重复构建钩子，保留平台专属窗口等配置。

`--offline` 为 npm 和 Cargo 开启离线模式；Android SDK、Windows SDK 和打包工具也需要预先准备或缓存，平台工具自身的下载不由该选项控制。`--container NAME` 将所有构建命令放入已有 Distrobox 容器，并在容器内显式传入 Cargo 输出目录和离线设置；不会创建容器或安装系统软件。

## 工具链

- 通用：Rust stable、Node.js/npm，以及项目目标所需的 Rust target。`cargo xtask` 本身只依赖 Rust，`--dry-run` 不要求安装其他构建工具。
- Linux：GTK 3、WebKitGTK 4.1、编译器及对应的 Tauri 原生开发依赖；AppImage、deb、rpm 还需要各自的打包依赖。默认目标为运行 xtask 的 Linux host。
- Windows 本机：MSVC C++ 工具链及 Windows SDK。默认目标为本机的 MSVC Rust host，支持 NSIS 和 MSI。
- Linux/macOS 构建 Windows：安装 `cargo-xwin`、LLVM/Clang（包括 `clang-cl`、`lld-link`、`llvm-lib`、`llvm-rc`）及 Windows Rust target；生成 NSIS 包还需可用的 NSIS stubs/plugins。xtask 自动选择 `cargo-xwin` runner，默认目标为 `x86_64-pc-windows-msvc`；跨平台不支持 MSI。详见 [Tauri Windows 构建说明](https://v2.tauri.app/distribute/windows-installer/#build-windows-apps-on-linux-and-macos)。

工具链配置使用正常的 PATH、Cargo 配置和 `cargo-xwin` 缓存，不依赖本机用户目录或 `/tmp` 下的临时编译器路径。

部分较新的 Linux 系统中，linuxdeploy 自带的旧版 `strip` 无法处理系统库的 `.relr.dyn` 段，导致 AppImage 打包失败。可在构建环境内执行 `NO_STRIP=1 ./scripts/build-linux.sh`，跳过这一步；已经在 `fedora-dev` 内执行脚本时无需指定 `--container`。

## 产物

应用构建统一设置 `CARGO_TARGET_DIR` 为仓库的 `target/`，并显式指定 Rust target。构建成功会检查并打印可执行文件和选定格式的包目录：

```text
target/<rust-target>/<release|debug>/dolores[.exe]
target/<rust-target>/<release|debug>/bundle/<package-format>/
```

例如 Windows x64 安装包位于 `target/x86_64-pc-windows-msvc/release/bundle/nsis/`。不复制或改名安装包，包名与版本由 Tauri 配置决定。任何步骤失败立即停止，脚本返回非零退出码。

AppImage 启动时保留包内 `usr` 作为工作目录，供 WebKit 查找打包的辅助进程和库。数据、桌面设置及 `${exe_dir}` 则使用实际 `.AppImage` 文件所在目录，避免写入临时的只读挂载目录。

## Android 入口

```bash
./scripts/build-android.sh --dry-run
cargo xtask build android --target aarch64-linux-android --bundles apk,aab --dry-run
```

当前仅完成构建入口，**尚未适配 Android 应用**。默认目标为 ARM64，默认格式为 APK，也支持 AAB；Rust target 会转换为 Tauri 的 ABI 名称。实际构建前会检查 Android 工程；目前运行会明确报错，不安装依赖、不开始前端构建，也不会声称生成了 APK。

后续单独完成移动入口、桌面专属能力的平台隔离，以及 Android SDK/NDK/JDK 配置后，在 `apps/sidecar` 执行 `npm run tauri -- android init` 生成工程，再通过同一脚本构建。移动产物使用 Tauri/Gradle 的标准目录 `apps/sidecar/src-tauri/gen/android/app/build/outputs/{apk,bundle}/`；此阶段尚未验证移动编译与签名发布。
