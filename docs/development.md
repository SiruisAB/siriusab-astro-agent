# 开发与发行指南

## 环境准备

- Python 环境位于 `.conda\`（Python 3.12）：
  ```bat
  .\.conda\Scripts\python.exe -m pip install -r requirements.txt
  ```
- Rust 原生客户端（`native/`）使用离线 vendored/缓存配置（`.workbench/native-cargo` + Visual Studio C++ Build Tools）。

## 运行测试与代码检查

```bat
:: 1. 运行 Python 全部单元测试与安全回归测试
.\.conda\Scripts\python.exe -m unittest discover -s tests -p "test_*.py" -v

:: 2. 运行 Rust 原生客户端单元测试（离线模式）
启动原生工作台.bat --test

:: 3. 运行系统环境与存储自检
.\.conda\Scripts\python.exe doctor.py

:: 4. 重新生成共享 API JSON Schema 契约
.\.conda\Scripts\python.exe -c "from contracts import export_contract_json; print(export_contract_json())"
```

## CI 自动化检查

仓库 `.github/workflows/ci.yml` 在每次 Push 与 Pull Request 自动运行：
- Python 语法检查、Ruff 静态检查及 `tests/` 全量测试；
- Rust `cargo test --locked` 与 `clippy` 静态检查。

## 构建 Windows 原生可执行文件与便携包

```bat
:: 编译 Release 版 Astro Agent（产出 native/target/release/astro-agent-workbench.exe 等）
启动原生工作台.bat --build-only

:: 生成 Windows 便携分发 ZIP（严格排除 tests/、plan.md、native/ 源码与 Cargo.lock、.git*、.env*、.workbench/*.db）
.\.conda\Scripts\python.exe .workbench\native-distribution-20261130-003109\make_zip.py
```

发行包会自动包含 `Astro Agent.exe`、核心 Python 引擎、`workbench_ui/` 回退资源、`contracts/`、`skills/`（含合并去重后的 `skills/_shared/`）与根级 `THIRD_PARTY_NOTICES.md`，并拒绝打包测试文件与本机隐私数据库。
