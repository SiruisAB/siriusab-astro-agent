# 远程终端与 SFTP（SSH 工作区）

Rust 主界面与 Web 回退端均内置 WindTerm 风格的远程 SSH / SFTP 工作台（后端实现于 `ssh_store.py` 与 `ssh_manager.py`，路由位于 `workbench_routes/ssh_routes.py`）。

## 核心功能

1. **服务器档案管理与 `~/.ssh/config` 导入**
   - 支持一键导入本机 OpenSSH Config（自动跳过通配符主机 `*`/`?`，解析 `HostName`、`User`、`Port`、`IdentityFile` 与 `ProxyJump`）。
   - 支持手动增删改主机配置、快捷输入 `user@host[:port]` 快速连接，支持跳板机（`jump_host_id`）及循环引用检测。
2. **凭据保管与主机密钥核验（TOFU）**
   - 密码与私钥口令优先写入操作系统凭据管理器（Windows Credential Manager via `keyring`），不写入明文配置 JSON。
   - 首次连接远程服务器时，采用 Trust-On-First-Use（TOFU）提示用户核对并信任公钥指纹后写入 `.workbench/ssh_known_hosts`；若指纹变更则立即拒绝并告警（防范中间人攻击）。
3. **多标签交互式终端与常用片段**
   - 通过 WebSocket `/api/ssh/ws/{tab_id}` 提供 ANSI / 256 色 / 真彩色、CJK 宽字符对齐、全屏工具（`vim`/`htop`/`tmux`）与 OSC7 当前目录追踪。
   - 支持预设常用科研/集群命令片段（如 Slurm `squeue`、GPU 状态、Conda 环境查看），一键发送到终端或把终端选中输出发送回 AI 对话分析。
4. **SFTP 浏览与本地互传**
   - 支持远程目录列举、新建目录、重命名、删除、在线预览/编辑文本小文件，以及受工作区与路径安全检查约束的本地上传/下载。
   - 远程写操作与关键动作同步记入工作台审计日志（Audit Log）。
