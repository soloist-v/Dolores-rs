# Node.js 与外部环境

Node.js/npm/npx 随桌面发布包内置，由 xtask 在线构建时选择最新稳定版本并记录清单。
JavaScript/TypeScript 脚本直接使用内置 Node，无需安装、fnm 或默认环境登记。
详见 [内置运行时与 workspace Python](bundled-runtimes.md)。

设置中的外部环境登记仍可为 MCP 主动覆盖命令；不会改变脚本使用的内置 Node。
通用用户导入安装器与外部资源管理见 [安装器与受管理资源](installers.md)。
