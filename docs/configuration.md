# 配置与模型档案

## 工作台设置与 `.env`

Astro Agent 支持两种配置方式，以图形界面保存的 `.workbench/settings.json` 为更高优先级：

- **`.workbench/settings.json`**：通过界面「设置」保存，包含监听端口、多模型档案列表、各模式自定义提示词覆盖（`mode_prompts`）以及网页顾问设置。以原子替换 + `0o600` 权限写盘；**切勿分享 `.workbench/` 目录**。
- **`.env`**：环境变量兜底配置（可参考 `.env.example`），常用键包括：
  - `MODEL_NAME` / `OPENAI_API_KEY` / `OPENAI_BASE_URL` / `CONTEXT_WINDOW`
  - 多档案：`MODEL_NAME_<档案名>`、`OPENAI_API_KEY_<档案名>`、`OPENAI_BASE_URL_<档案名>`
  - `PDF_MODE`（`text` | `image` | `file`）、`SANDBOX_MODE=0|1`、`ARTIFACT_AUTO_FETCH=0|1`

## 模型协议与本地模型接入

支持三大协议接口并在设置页实时预览最终请求 URL：

- **Chat Completions**（`/chat/completions`）
- **Responses**（`/responses`）
- **Anthropic Messages**（`/messages`）

对本地自部署模型或内网兼容端点（例如免鉴权的 OpenAI 兼容服务端），勾选**无需 Key** 即可跳过密钥校验；如服务端不支持流式 `stream_options.include_usage`，可关闭该档案的流式用量统计开关。

## 四模式系统提示词

- 各模式默认提示词定义在 `mode_prompts.py`。
- 用户可在**设置 → 模式提示词**中编辑任意模式的提示词或一键重置为默认模板。
- 在对话输入框下方栏可查看当前模式的完整提示词原文，并独立勾选是否将当前系统提示词发送给模型（恢复待审批任务时沿用启动该轮时的设定）。

## 附件与 PDF 通道（`chat` 与 `agent`）

- 单轮最多附加 8 个文件，单文件上限 12 MiB（文本总量受分档字符上限约束）；支持常见代码、Markdown、CSV、JSON、LaTeX、PNG/JPEG/WebP、Word/Excel/PPT（OOXML，不含敏感目录软链接）、PDF 及常见压缩包。
- `PDF_MODE=text`（默认）通过 `pypdf` 提取精确文字；`PDF_MODE=image` 通过 `pypdfium2` 渲染成图像走视觉通道；`PDF_MODE=file` 发送原生 `file` 内容块。
