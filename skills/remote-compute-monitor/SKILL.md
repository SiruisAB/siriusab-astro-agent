---
name: remote-compute-monitor
description: 远程 Linux 计算节点、Slurm/PBS 作业队列、Conda/Module 环境诊断与后台日志追踪（结合工作台 SSH/SFTP 与安全只读巡检）。
license: MIT
metadata:
  runtime: astro-agent SSH/SFTP + PowerShell
  domain: astronomy-hpc
---

# 远程计算节点与作业监控

用于排查超算登录节点、GPU 服务器与天文数据处理集群的运行状态，优先执行非破坏性诊断，涉及配置改动或终止作业前必须先保留快照并经明确审批。

## 诊断流程

1. **连通与系统基线**：优先通过工作台 SSH 标签页或只读命令核查节点负载与磁盘剩余空间（避免 `/scratch` 写满导致 FITS/checkpoint 损坏）：
   - `hostname && uname -a && uptime`
   - `df -hT /home /scratch /tmp`
   - `free -h` / `nvidia-smi`（若存在 GPU）
2. **环境与路径核验**：确认实际激活的 Conda / Virtualenv / Module 与工作台默认预期一致，避免混用系统 Python：
   - `which python && python --version`
   - `conda info --envs` 或 `module list`
   - 核对关键变量：`CONDA_DEFAULT_ENV`、`LD_LIBRARY_PATH`、`ASTROPY_CACHE_DIR`
3. **作业队列与后台进程追踪**：
   - Slurm：`squeue -u "$USER" -o "%.10i %.12j %.8T %.10M %.6D %R"`、`sacct -j <JOBID> --format=JobID,JobName,State,Elapsed,MaxRSS,ExitCode`
   - 无调度器后台任务：`ps -ef | grep -E "python|julia|mpirun"` 或 `tmux ls`
   - 日志实时尾部：`tail -n 100 -f <logfile>`（排查 OOM、`Killed`、CUDA error、`Permission denied`）
4. **安全与回滚要求**：
   - 严禁未经确认执行 `scancel -u "$USER"`、`kill -9`、清空输出目录或直接覆盖远端 `.bashrc` / 脚本。
   - 修改远端脚本或作业提交文件（`.slurm` / `.sbatch`）前，先通过 SFTP 下载备份或复制 `cp run.sbatch run.sbatch.bak.$(date +%Y%m%d_%H%M%S)`。
