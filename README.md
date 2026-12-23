# EnvToys

面向开发者的 Windows 桌面端开发环境与基础设施管理器，基于 **Rust** 与 **GPUI Kit** 构建。

EnvToys 将日常散落在命令行、系统服务和多个安装目录中的开发资源——Python 环境与包、JDK、Nacos、MySQL——收敛到统一的桌面工作台中管理：可视化操作、状态可观测、结果可追溯，避免手工维护脚本与配置。

---

## 功能概览

| 模块 | 定位 | 主要能力 |
| --- | --- | --- |
| **Python 环境** | 运行时 | 基于 `uv` 发现系统解释器、导入虚拟环境；已安装包查看、安装 / 卸载 / 升级、包详情；`uv.toml` 索引源可视化管理；uv 缓存查询、清理与修剪 |
| **JDK 管理** | 运行时 | 多版本归档安装（不运行 exe/msi 安装器、不写注册表）；支持本地 zip 与在线目录；SHA-256 校验；`JAVA_HOME` 切换与默认版本管理 |
| **Nacos** | 中间件 | 离线 zip 部署；WinSW 服务生命周期管理（安装 / 启动 / 关闭 / 卸载）；多版本共存；配置与数据目录隔离 |
| **MySQL 服务** | 存储 | 离线 zip 与在线版本目录下载部署；自动生成 `my.ini` 与初始化数据目录；WinSW 服务管理；多版本共存与端口冲突校验 |

### 工程化特性

- **服务操作幂等**：卸载以系统 SCM 实际状态为准，已卸载时重复操作直接成功；xml 缺失或 WinSW 异常时自动回退 `sc delete` 兜底。
- **状态对账**：启动与刷新时并发探测各实例真实服务状态（`WinSW status` + `sc query` 兜底），与 SQLite 快照不一致时自动回写。
- **失败可恢复**：部署任一环节失败均清理残留目录 / 配置文件；落库失败时回滚已注册服务，避免孤儿服务。
- **非阻塞 UI**：所有子进程、网络下载与解压操作在后台执行器运行，界面线程始终可响应。
- **危险操作确认**：在线下载部署、删除实例等不可逆操作均提供确认弹窗，明确展示目标与影响范围。
- **日志与审计**：按天滚动日志落盘，命令参数与环境变量按脱敏规则记录。

---

## 技术栈

| 领域 | 选型 |
| --- | --- |
| 语言 | Rust（edition 2024，最低 1.90） |
| UI | GPUI 0.3 + GPUI Kit 1.0 |
| 持久化 | SQLite（`rusqlite`，bundled） |
| 网络 | `ureq`（TLS + JSON） |
| 文件处理 | `zip`、`sha2`、`hex` |
| 系统集成 | WinSW 服务封装、Windows SCM（`sc`）、`token-privilege` 提权检测 |
| 日志 | `tracing` + `tracing-subscriber` + `tracing-appender` |
| 桌面交互 | `rfd` 原生文件对话框 |

---

## 快速开始

### 环境要求

- Windows 10 / 11（当前仅支持 Windows）
- Rust 工具链 ≥ 1.90（MSVC toolchain）
- 构建时需要 Windows SDK 的 `rc.exe`（`build.rs` 用于把应用图标编入可执行文件）

### 构建与运行

```bash
# 开发运行
cargo run

# 发布构建（thin LTO、单 codegen unit、strip）
cargo build --release

# 静态检查与测试
cargo check
cargo test --lib
```

构建产物位于 `target/debug/EnvToys.exe` 或 `target/release/EnvToys.exe`。

### 权限说明

应用清单保持 `asInvoker`，普通启动为 Medium IL。**涉及 Windows 服务的操作**（MySQL / Nacos 的安装、启动、关闭、卸载）需要管理员权限：请右键「以管理员身份运行」。未提权时应用会在操作入口给出明确提示，而不是让命令挂起。

---

## 使用与配置

### 数据目录

应用配置与数据统一落在 `%APPDATA%\envtoys`（回退 `%USERPROFILE%\AppData\Roaming\envtoys`）：

| 路径 | 说明 |
| --- | --- |
| `envtoys.db` | SQLite 数据库：应用偏好、模块开关、Python 环境、JDK / Nacos / MySQL 实例记录 |
| `logs/envtoys.YYYY-MM-DD.log` | 按天滚动日志，级别可由环境变量 `ENVTOYS_LOG` 覆盖（默认 debug 构建 DEBUG、release 构建 INFO） |
| `<存储目录>/apps/` | 服务与运行时实际部署目录（MySQL、Nacos、JDK 等） |

### 应用内设置

- **外观**：深色 / 浅色主题、强调色
- **模块管理**：控制各模块在工作台中的显示与启用
- **通用配置**：存储目录、WinSW.exe 路径、JAVA_HOME、GitHub 下载代理开关
- **关于**：应用版本（动态读取）、项目地址与许可信息

### 版本源与下载

- MySQL 在线版本来自 Anitya API，按版本族筛选、按版本号数值降序展示；下载按官方 CDN → 归档站 → 国内镜像顺序回退，支持最小体积校验与可选 SHA-256 校验，缓存目录复用。
- JDK 支持在线目录源与本地 zip，GitHub Releases 归档可经加速镜像下载，失败自动回退原址。

---

## 项目结构

```text
src/
├── main.rs              # 二进制入口（Windows GUI 子系统）
├── lib.rs               # 库入口与分层声明
├── core/                # 基础设施层
│   ├── paths.rs         # 配置 / 数据 / 日志路径发现
│   ├── db.rs            # SQLite 打开与偏好存取
│   ├── command.rs       # 子进程统一执行与脱敏审计
│   ├── archive.rs       # zip 解压与 Windows 安全删除（remove_dir_tree）
│   ├── winsw.rs         # WinSW 封装：状态探测、幂等卸载、SCM 兜底
│   ├── service_config.rs# 存储目录 / WinSW / JAVA_HOME / 代理配置
│   ├── elevation.rs     # 管理员权限检测
│   ├── gh_proxy.rs      # GitHub 加速代理候选
│   ├── preferences.rs   # 主题与强调色偏好
│   ├── module_prefs.rs  # 模块启用偏好
│   ├── plugin.rs        # 插件元信息契约
│   └── log.rs           # 日志初始化
├── plugins/             # 业务模块层（每个模块独立目录、统一分层）
│   ├── pip/             # models / env_service / package_service / cache_service / config_service / detail / table / view
│   ├── jdk/             # models / config_service / feed / service / store / view
│   ├── nacos/           # models / config_service / service / store / table / view
│   └── mysql/           # models / config_service / feed / service / store / table / view
├── components/          # 通用 UI 组件（图标、SectionCard 等）
└── app/                 # 应用外壳：主题装配、工作台、设置页面
build.rs                 # Windows 图标资源编译
logo/                    # 品牌 SVG 与图标导出
design/                  # 界面迭代过程产物
```

### 架构约定

- **分层清晰**：`core` 提供无业务耦合的基础能力；`plugins` 各自闭环；`app` 只做外壳与装配，不承载业务逻辑。
- **模块统一分层**：`models`（数据结构）、`config_service`（偏好读写）、`service`（命令 / 文件 / 业务编排）、`store`（SQLite 持久化）、`table`（DataTable 代理）、`view`（界面状态与异步调度）。
- **插件注册**：新模块在 `plugins/mod.rs` 的 `registry()` 中登记元信息；`built = false` 的模块仅展示占位卡片，不提供伪可用操作。
- **阻塞操作后台化**：`service` 层方法均为阻塞实现，由 `view` 层在后台执行器调用，UI 线程不执行 I/O 与子进程等待。
- **失败不编造成功**：命令结果保留退出码与原始输出；清理与回滚逻辑显式处理异常路径。

---

## 测试

```bash
cargo test --lib
```

测试覆盖核心路径（命令封装、WinSW 状态解析与幂等卸载、SCM 输出解析、部署校验与失败清理、配置迁移、存储读写、版本筛选与排序等）。

---

## 许可

[MIT](LICENSE)

项目地址：<https://github.com/byteman/EnvToys>
