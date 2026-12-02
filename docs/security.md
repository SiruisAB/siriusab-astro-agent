# 安全策略与审计可观测性

## 1. 回环Origin校验与多项目隔离

- 本地服务默认仅监听 `127.0.0.1` 回环地址，并通过 `_local_only` 中间件严格拦截非本机 `Host` 或跨源 `Origin` 请求，阻止恶意网页 CSRF 操控本机文件或终端。
- 每个工作区根目录拥有独立的 `.workbench/` 状态库（任务、技能授权、实验基线、子 Agent 报告），禁止通过符号链接（Symlink/Junction）或 `..` 路径逃逸出受控项目目录。

## 2. 审批模式与敏感路径防护（`approval_policy.py`）

- 支持三种操作权限档位：
  - `default`：遵循工具白名单与高危命令审批（Shell 执行、文件修改需人机确认）；
  - `ask`：除交互询问工具外，工具调用逐次确认；
  - `read_only`：阻止一切写入工具及非白名单只读命令。
- `.env*`、`.workbench/`、`sessions.db`、SSH 私钥与已知密钥文件名被明确列为敏感路径：`restricted_filesystem_backend` 与 `is_read_only_command` 会拦截对它们的读取、列表暴露与参数夹带（如通过命令行 flag 绕过）。

## 3. 技能包审阅（`skill_store.py`）

- 无论本地内置还是 ZIP 导入的技能，均计算内容校验和（SHA256）；未审阅启用前不会向模型加载，文件内容变更后自动失效需重新审阅；公共辅助库位于 `skills/_shared/`（不作为独立可激活技能暴露）。

## 4. 命令审计日志（`audit_log.py`）

- 记录工作台触发的 Shell 审批、SFTP 文件写入/重命名/删除、敏感配置与技能变更等事件至 `.workbench/audit.jsonl`（自动脱敏密钥并限制体积）。
- 针对删除、覆盖、远程写等破坏性操作附带快照/回滚提示（如 Git 检出或预备份建议），可通过 `GET /api/audit` 与前端界面查看最近操作轨。

## 5. 健康检查与自检（`/health`、`--doctor`）

- `GET /health` 与 `GET /api/health` 返回服务状态、主/备前端标识、契约版本与各存储自检结果；
- `python main.py --doctor`（或 `doctor.py`）可在启动前校验端口占用、核心 Python 依赖、PowerShell 7、SSH 私钥/配置目录权限以及所有 `.workbench/*.db` SQLite `quick_check` 完整性。
