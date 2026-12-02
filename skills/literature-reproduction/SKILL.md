---
name: literature-reproduction
description: 文献精读与实验复现记录规范：联动工作台实验追踪（experiments）与科研知识库（knowledge），固化参数基线、数据指纹与可审计复现结论。
license: MIT
metadata:
  runtime: astro-agent experiment_store + knowledge_store
  domain: research-reproducibility
---

# 文献精读与实验复现记录

将论文方法拆解、超参数提取与本地代码复现闭环关联到工作台的**科研知识（`knowledge`）**与**实验记录（`experiments`）**，确保每步结论可回溯。

## 复现与精读步骤

1. **文献方法解构（写入科研知识前先核验原文）**：
   - 明确提炼论文的：**科学问题 / 数据集与筛选条件 / 模型或管线方程 / 关键超参数与先验分布 / 评估指标 / 已知局限**。
   - 对关键数值或公式摘录保留原文会话引用（`source_mode` + `source_session` + `source_reference`），通过工作台「科研知识」面板沉淀为会话或项目共享条目，不把未复现结论当成已证实事实。
2. **复现前基线冻结（`experiment_store`）**：
   - 开始运行复现实验前，使用实验工具登记：`title`、`hypothesis`、`command`、显式源码文件列表（`code_files`）、输入数据文件（`input_files`）、`parameters`、`seed`、`units` 与 `hardware_notes`。
   - 冻结时工作台会自动记录 Git commit / diff 与代码/输入文件 SHA256 快照；开始与结束时如实登记观察到的指标与失败原因（包括未收敛或与原文偏差）。
3. **偏差诊断与对比清单**：
   - 若复现结果与论文报告不一致，按以下顺序逐项排除：**数据版本与选择截断 → 单位制/宇宙学参数（$H_0, \Omega_m$） → 误差权重/似然定义 → 随机种子与数值收敛阈值 → 软件依赖版本**。
   - 导出复现审计包（`export` ZIP）归档最终对照说明，禁止篡改历史基线记录以掩盖失败尝试。
