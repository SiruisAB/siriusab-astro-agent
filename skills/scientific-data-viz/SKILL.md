---
name: scientific-data-viz
description: 天文与科学数据核查及可视化规范：FITS/Table 结构检查、物理量单位与误差传播核对、统计模型对比与出版级绘图检查。
license: MIT
metadata:
  runtime: astro-agent Python / Astropy / Matplotlib
  domain: astronomy-data-qa
---

# 科学数据核查与可视化规范

处理天文观测表格、光变曲线、能谱与拟合结果时，确保单位一致、误差未丢弃、统计检验可对比且图表无误导性裁剪。

## 数据质量核查清单

1. **FITS 与表格完整性**：
   - 使用 `astropy.io.fits` / `astropy.table.Table` 读取前检查 HDU 索引、`NAXIS`、`EXTNAME`、`TUNIT*` 与坏值标记（`NaN`/`Inf`/`BLANK` 掩膜）。
   - 检查坐标系与历元：`RADESYS`（ICRS/FK5）、`EQUINOX`、时间参考系（MJD/BJD/TDB vs UTC）。
2. **物理量单位与误差核对**：
   - 显式追踪单位转换（如 `erg s^-1 cm^-2` vs `mJy`、`km/s` vs `z`、`arcsec` vs `deg`），推荐用 `astropy.units` 验证量纲闭环。
   - 禁止在未说明的情况下丢弃不对称误差（`err_low` / `err_high`）、系统误差或探测上限（upper limits，须用向下箭头标注）。
   - 对数坐标轴下核查非正值过滤比例并在图注中注明被屏蔽样本数。
3. **统计模型对比**：
   - 对比多个物理模型时并列给出：`N_obs`、自由度 $\nu$、$\chi^2 / \nu$（或 Cash C-stat）、对数似然、AIC/BIC 或贝叶斯证据差，不以主观形容词替代判据。
4. **出版级可视化规范**：
   - 字号、刻度朝向（inward/minor ticks）、色盲友好色板（如 `cividis`/`viridis`/Okabe-Ito）、清晰单位与误差棒、多面板共享轴对齐。
   - 保存矢量图（PDF/EPS）与高 DPI 位图（300+ DPI PNG）前检查图例不遮挡数据点。
