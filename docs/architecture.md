# 系统架构

## 整体分层

Astro Agent 通过本机回环连接 **Rust 原生工作台**与 **Python 推理和工具引擎**。

1. **主前端（`native/`）**：基于 Rust `eframe` / `egui` 的原生桌面客户端（`Astro Agent.exe`），连接 `127.0.0.1:<port>` 的本地服务。按功能拆分为：
   - `native/src/main.rs`：主窗口与交互调度；
   - `native/src/prefs.rs`：窗口缩放、默认模式、`UiPreferences` 与时间/过滤辅助；
   - `native/src/chat_view.rs`：消息气泡、Markdown 渲染与指标明细；
   - `native/src/network.rs`：HTTP/WebSocket 通信与后端生命周期探针；
   - `native/src/panels/`：对话、设置、文件浏览、记忆/知识、实验记录、SSH 工作区面板；
   - `native/src/terminal.rs`：VT100/ANSI/CJK 终端仿真与选区复制。
2. **后端引擎与路由（根目录 + `workbench_routes/`）**：
   - `main.py`：四模式（`agent`/`research`/`code`/`chat`）LangChain/LangGraph 实例构建与对话流；
   - `attachments.py`：文本/图片/PDF/OOXML/压缩包解析与产物抓取；
   - `workspace.py`：本地回环校验、任务执行锁、对话 WebSocket `/api/run`、服务契约与生命周期管理；
   - `workbench_routes/`：`ssh_routes.py`、`experiment_routes.py`、`memory_routes.py`。
3. **共享接口契约（`contracts/`）**：
   - `contracts/schemas.py` 定义 Pydantic v2 模型，生成 `contracts/api_schema.json`，由 `GET /api/schema` 提供给客户端。

## 统一持久化层（`storage_base.py`）

- **SQLite 存储**（`ChatStore`, `TaskStore`, `KnowledgeStore`, `SkillStore`, `SubagentStore`, `ExperimentStore`）：统一继承 `SqliteStoreMixin` / `connect_sqlite`，强制开启 `PRAGMA journal_mode=WAL`、`PRAGMA synchronous=NORMAL`、`PRAGMA busy_timeout=5000`，降低跨线程并发锁冲突，并提供只读 `PRAGMA quick_check` 健康自检接口。
- **JSON / Config 写入**（`WorkbenchSettings`, `SshStore` 等）：统一通过 `atomic_write_text` / `atomic_write_json` 写入同目录临时文件并执行 `flush` + `os.fsync` + `os.replace` 原子替换，避免掉电或异常退出损坏配置文件。
