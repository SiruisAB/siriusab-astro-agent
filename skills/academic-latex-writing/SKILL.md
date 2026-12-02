---
name: academic-latex-writing
description: 天文与学术论文 LaTeX 撰写、表格排版、BibTeX/ADS 参考文献核验及审稿意见（Referee Report）逐条拆解回复。
license: MIT
metadata:
  runtime: astro-agent LaTeX / BibTeX
  domain: academic-writing
---

# 学术写作与 LaTeX 规范

协助撰写和修改 MNRAS / ApJ / A&A / PRD 等期刊 LaTeX 稿件、参数表格与审稿回复信，严守事实与数值原样溯源原则。

## 核心规则

1. **数值与文献零编造**：
   - 正文、表格和公式中的所有测量值、置信区间、样本数、红移和目标源名称必须直接来源于已有分析输出或已核验文献。
   - 不凭记忆补写 BibTeX key、DOI、arXiv ID 或页码；先对照本地 `.bib` 文件或 ADS/arXiv 工具检索确认后再引用。
2. **LaTeX 表格与数学符号**：
   - 参数表使用 `booktabs`（`\toprule`/`\midrule`/`\bottomrule`），统一有效数字与不确定度格式（如 `$1.24^{+0.08}_{-0.07}$` 或 `1.24 \pm 0.08`）。
   - 表头明确写明物理量与单位（可用 `siunitx` 或规范括号），避免表内重复冗长单位。
   - 天体名称、望远镜和仪器名保持期刊习惯写法，区分数学斜体变量与正体下标/单位（`\mathrm{...}`）。
3. **参考文献一致性核查**：
   - 检查正文 `\cite` / `\citep` / `\citet` 与 `.bib` 条目一一对应，识别未引用条目、重复作者年份条目或缺失期刊卷号/arXiv 编号的预印本。
4. **审稿意见拆解与回复（Referee Response）**：
   - 将长篇审稿意见逐条编号拆分为：**原话摘录 → 核心科学/技术关切 → 修改方案（含需要补做的检验或计算） → 稿件对应修改位置（Section/Line/Figure） → 礼貌精准的回复草稿**。
