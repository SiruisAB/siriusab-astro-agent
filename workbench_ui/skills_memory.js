"use strict";

// Extracted from app.js: skill review/selection, memory revisions, research knowledge, and subagent job views.

function drawSkillSelection() {
  $("skills-selected").hidden = !selectedSkills.length;
  $("skills-selected").textContent = selectedSkills.length ? `本轮技能：${selectedSkills.map(skill => skill.name).join("、")}` : "";
}

function skillsFeedback(message, failed=false) {
  $("skills-feedback").textContent = message;
  $("skills-feedback").classList.toggle("error", failed);
}

function skillControls() {
  for (const id of ["skills-refresh", "skills-official", "skills-upload", "skills-zip-name"]) $(id).disabled = skillsBusy;
  $("skills-import-official").disabled = skillsBusy || !$("skills-official-name").value;
  $("skills-official-name").disabled = skillsBusy || !$("skills-official-name").value;
  $("skill-enabled").disabled = skillsBusy || !skillsDraft?.detail;
  $("skill-selected").disabled = skillsBusy || !skillsDraft?.detail?.enabled;
}

function drawSkills() {
  $("skills-list").replaceChildren();
  for (const skill of skillsDraft?.skills || []) {
    const button = text("button", "");
    button.type = "button";
    button.append(text("span", skill.name), text("span", skill.changed ? "内容变更，需重新审阅" : skill.enabled ? "已启用" : "未启用", "model-caption"));
    button.setAttribute("aria-current", String(skill.name === skillsDraft?.detail?.name));
    button.onclick = () => showSkill(skill.name);
    button.disabled = skillsBusy;
    $("skills-list").append(button);
  }
  $("skills-empty").hidden = Boolean(skillsDraft?.detail);
}

async function refreshSkills(preferred) {
  const data = await get("/api/skills");
  const previous = preferred || skillsDraft?.detail?.name;
  skillsDraft = {...data, detail: null};
  $("skills-directory").textContent = data.directory;
  selectedSkills = selectedSkills.filter(entry => data.skills.some(skill => skill.enabled && skill.name === entry.name && skill.checksum === entry.checksum));
  drawSkillSelection();
  drawSkills();
  $("skills-detail").hidden = true;
  if (previous && data.skills.some(skill => skill.name === previous)) await showSkill(previous);
  skillControls();
  if (data.warnings.length) skillsFeedback(data.warnings.join("；"), true);
}

async function showSkill(name) {
  const draft = skillsDraft;
  const request = draft.request = (draft.request || 0) + 1;
  try {
    const detail = await get(`/api/skills/${encodeURIComponent(name)}`);
    if (skillsDraft !== draft || draft.request !== request || !$("skills-dialog").open) return;
    draft.detail = detail;
    $("skills-detail").hidden = false;
    $("skills-empty").hidden = true;
    $("skill-name").textContent = detail.name;
    $("skill-description").textContent = detail.description;
    $("skill-origin").textContent = `许可证：${detail.license} · 来源：${detail.source?.repository || "项目本地 / ZIP"}${detail.source?.archive_sha256 ? " · 下载包 SHA256：" + detail.source.archive_sha256 : ""}`;
    $("skill-compatibility").textContent = detail.compatibility ? `环境要求：${detail.compatibility}` : "依赖请按技能说明核对；导入不保证外部命令或 Python 包已安装。";
    $("skill-checksum").textContent = `包校验值：${detail.checksum}`;
    $("skill-enabled").textContent = detail.enabled ? "禁用后续加载" : "已审阅，启用此版本";
    $("skill-selected").checked = selectedSkills.some(entry => entry.name === name && entry.checksum === detail.checksum);
    $("skill-content").textContent = detail.text;
    $("skill-resources").replaceChildren(...Object.entries(detail.files).map(([path, meta]) => text("li", `${path} · ${meta.bytes} bytes`)));
    drawSkills();
    skillControls();
    if (matchMedia("(max-width: 680px)").matches) $("skills-detail").scrollIntoView({block:"start"});
  } catch (error) {skillsFeedback(error.message, true);}
}

async function openSkills() {
  if ($("skills-dialog").open) return;
  $("skills-dialog").showModal();
  skillsFeedback("正在读取项目技能…");
  try {await refreshSkills(); skillsFeedback("查看完整 SKILL.md、来源和许可证后再启用；不会自动执行包内脚本。");}
  catch (error) {skillsFeedback(error.message, true);}
}

async function importSkill(payload, name) {
  if (skillsBusy) return;
  skillsBusy = true; skillControls(); drawSkills();
  skillsFeedback("正在导入技能，只复制说明和资源…");
  try {
    const response = await fetch(`/api/skills/import${name ? "?name=" + encodeURIComponent(name) : ""}`, payload);
    if (!response.ok) throw new Error(await response.text());
    const imported = await response.json();
    await refreshSkills(imported.name);
    skillsFeedback(`已导入 ${imported.name}，默认未启用；请审阅说明、资源和许可证。`);
  } catch (error) {skillsFeedback(error.message, true);}
  finally {skillsBusy = false; skillControls(); drawSkills();}
}

function memoryFeedback(message, failed = false) {
  $("memory-feedback").textContent = message;
  $("memory-feedback").classList.toggle("error", failed);
}

function memoryControls() {
  const locked = state.busy || state.loading || Boolean(state.pending) || memorySaving || knowledgeSaving || !memoryDraft;
  $("memory-save").disabled = locked || !memoryDraft?.detail?.compatible;
  $("memory-restore").disabled = locked || !memoryDraft?.detail?.compatible;
  $("memory-reset").disabled = locked || !memoryDraft?.data?.active_version;
  $("memory-summary").disabled = memorySaving || !memoryDraft?.detail?.compatible;
  $("memory-close").disabled = memorySaving || knowledgeSaving;
  for (const id of ["knowledge-save", "knowledge-new", "knowledge-reindex"]) $(id).disabled = locked;
  for (const button of $("knowledge-list").querySelectorAll("button")) button.disabled = locked;
}

function knowledgeFeedback(message, failed = false) {
  $("knowledge-feedback").textContent = message;
  $("knowledge-feedback").classList.toggle("error", failed);
}

function knowledgePath() {
  return `/api/sessions/${encodeURIComponent(memoryDraft.sid)}/knowledge?${new URLSearchParams({mode: memoryDraft.mode})}`;
}

async function loadSubagents() {
  if (!memoryDraft) return;
  const draft = memoryDraft;
  $("subagent-feedback").textContent = "正在读取子任务…";
  try {
    const path = `/api/sessions/${encodeURIComponent(draft.sid)}/subagents`;
    const rows = await get(path, {mode: draft.mode});
    if (memoryDraft !== draft) return;
    $("subagent-list").replaceChildren();
    for (const job of rows) {
      const button = text("button", "", "knowledge-card");
      button.type = "button";
      const name = {literature:"文献检索", verification:"证据核验", testing:"测试编写"}[job.kind] || job.kind;
      button.append(text("strong", name), text("p", `${job.status} · ${new Date(job.created).toLocaleString()}`, "muted"));
      button.onclick = async () => {
        try {
          const detail = await get(`${path}/${encodeURIComponent(job.job_id)}`, {mode: draft.mode});
          if (memoryDraft !== draft) return;
          $("subagent-report").hidden = false;
          $("subagent-report").textContent = detail.report ? formatSubagentReport(detail.report) : "尚未保存完整报告，不能作为已完成结果。";
        } catch (error) { if (memoryDraft === draft) $("subagent-feedback").textContent = error.message; }
      };
      $("subagent-list").append(button);
    }
    $("subagent-feedback").textContent = rows.length ? `${rows.length} 个子任务；点击查看来源、提案、审查结论和预算。` : "暂无子任务。可请求文献检索、证据核验，或在 Code/Agent 中让测试子 Agent 编写测试提案。";
  } catch (error) { if (memoryDraft === draft) $("subagent-feedback").textContent = error.message; }
}

function formatSubagentReport(report) {
  const statuses = {complete: "已完成", partial: "部分完成 / 证据不足", failed: "失败", budget_exhausted: "达到预算上限", interrupted: "中断", proposal_ready:"测试提案已生成 / 未执行", stale_proposal:"源码已变更 / 提案需重新核对"};
  const verdicts = {supported: "来源支持", contradicted: "来源矛盾", insufficient: "证据不足"};
  const lines = [`任务 ${report.job_id}`, `状态：${statuses[report.status] || report.status}`, "", "辅助综述（未独立核实）", report.summary_unverified || "暂无", "", report.verification_scope || ""];
  if (report.kind === "testing") {
    if (report.proposal) lines.push("", `拟新增测试：${report.proposal.path}`, `SHA-256：${report.proposal.sha256}`, "", report.proposal.content);
    lines.push("", `语法检查：${report.verification?.syntax || "未检查"}`, "实际测试：未执行；RED/GREEN 未验证。", "应用测试和运行命令仍需主 Agent 的原有审批。");
    if (report.model) lines.push(`模型渠道：${report.model.name} · ${report.model.single_concurrency ? "此 Qwen 服务请求单并发" : "不额外限制为单并发"}`);
    for (const [path, checksum] of Object.entries(report.source_revisions || {})) lines.push(`源码快照：${path} · ${checksum}`);
  }
  for (const finding of report.findings || []) {
    lines.push("", `说法：${finding.claim}`, `审查：${verdicts[finding.verdict] || finding.verdict}`);
    for (const evidence of finding.evidence || []) lines.push(`[${evidence.source_id}] ${evidence.quote}`);
  }
  lines.push("", "实际取得的来源");
  for (const source of report.sources || []) {
    lines.push(`[${source.source_id}] ${source.title || source.identifier || source.original_reference || source.source_role}`);
    if (source.identifier) lines.push(`标识：${source.identifier}`);
    if (source.url) lines.push(source.url);
    if (source.archive_reference) lines.push(`原文档案：${source.archive_reference}`);
    lines.push(`SHA-256：${source.checksum}`, "");
  }
  if (report.budget) lines.push(`模型调用：${report.budget.model_calls}/${report.budget.max_model_calls} · 工具尝试：${report.budget.tool_calls}/${report.budget.max_tool_calls}`);
  lines.push(`允许工具：${(report.allowed_tools || []).join(", ")}`);
  if (report.warnings?.length) lines.push("", "提示", ...report.warnings);
  if (report.open_questions?.length) lines.push("", "待核验问题", ...report.open_questions);
  return lines.join("\n");
}

function editKnowledge(entry = null) {
  if (!memoryDraft || knowledgeSaving) return;
  memoryDraft.knowledgeEdit = entry;
  $("knowledge-entry-id").value = entry?.entry_id || "";
  $("knowledge-revision").value = entry?.revision || "";
  $("knowledge-title").value = entry?.title || "";
  $("knowledge-keywords").value = entry?.keywords.join(", ") || "";
  $("knowledge-reference").value = entry?.source_reference || "";
  $("knowledge-quote").value = entry?.quote || "";
  $("knowledge-note").value = entry?.note || "";
  $("knowledge-priority").value = entry?.priority ?? 50;
  $("knowledge-shared").checked = entry?.scope === "project";
  $("knowledge-origin").textContent = `来源会话：${entry?.source_mode || memoryDraft.mode} · ${entry?.source_session || memoryDraft.sid}`;
  $("knowledge-editor").open = true;
}

function drawKnowledge() {
  $("knowledge-list").replaceChildren();
  for (const entry of memoryDraft?.knowledgeRows || []) {
    const card = text("article", "", "knowledge-card");
    card.append(text("strong", entry.title), text("p", `${entry.enabled ? "已启用" : "已停用"} · ${entry.scope === "project" ? "项目共享" : "当前会话"} · 修订 ${entry.revision} · 优先级 ${entry.priority}`, "muted"),
                text("p", `触发词：${entry.keywords.join(" / ")}`), text("p", entry.source_status, "muted"),
                text("p", `${entry.source_mode}:${entry.source_session}:${entry.source_reference}`, "muted"));
    const actions = text("div", "", "approval-actions");
    const edit = text("button", "编辑", "small-button");
    edit.type = "button";
    edit.onclick = () => editKnowledge(entry);
    const toggle = text("button", entry.enabled ? "停用" : "启用", "small-button");
    toggle.type = "button";
    toggle.onclick = () => updateKnowledge({action: "toggle", entry_id: entry.entry_id, revision: entry.revision, enabled: !entry.enabled});
    actions.append(edit, toggle);
    card.append(actions);
    $("knowledge-list").append(card);
  }
  if (!memoryDraft?.knowledgeRows?.length) $("knowledge-list").append(text("p", "尚无知识条目。先检索原文，再选择来源保存。", "muted"));
  memoryControls();
}

async function searchKnowledge(event) {
  event?.preventDefault();
  if (!memoryDraft) return;
  const draft = memoryDraft, request = ++draft.searchRequest;
  knowledgeFeedback("正在检索原文…");
  try {
    const data = await get(memoryPath("/search"), {mode: draft.mode, q: $("knowledge-query").value, history: $("knowledge-history").checked ? "1" : "0"});
    if (memoryDraft !== draft || draft.searchRequest !== request) return;
    $("knowledge-hits").replaceChildren();
    for (const hit of data.hits) {
      const card = text("article", "", "knowledge-card");
      card.append(text("p", `${hit.reference} · ${hit.role}${hit.historical ? " · 历史资料" : ""}`, "muted"), text("p", hit.snippet, "knowledge-excerpt"));
      const actions = text("div", "", "approval-actions");
      for (const [label, use] of [["查看原文", false], ["用作知识来源", true]]) {
        const button = text("button", label, "small-button");
        button.type = "button";
        button.disabled = use && (state.busy || Boolean(state.pending));
        button.onclick = async () => {
          try {
            const source = await get(memoryPath("/source"), {mode: draft.mode, ref: hit.reference});
            if (memoryDraft !== draft) return;
            $("knowledge-source-panel").hidden = false;
            $("knowledge-source-panel").open = true;
            $("knowledge-source").textContent = `${source.reference}\nSHA-256 ${source.checksum}\n\n${source.content}`;
            if (use) {
              editKnowledge();
              $("knowledge-reference").value = hit.reference;
              $("knowledge-quote").value = hit.snippet;
              $("knowledge-title").value = $("knowledge-query").value.slice(0, 120);
              $("knowledge-keywords").value = $("knowledge-query").value;
              knowledgeFeedback("已选择原文来源；可缩短摘录，但不要改写。解释与推断写入备注。" );
            }
          } catch (error) { if (memoryDraft === draft) knowledgeFeedback(error.message, true); }
        };
        actions.append(button);
      }
      card.append(actions);
      $("knowledge-hits").append(card);
    }
    knowledgeFeedback(`${data.engine === "fts5" ? "FTS5" : "字面检索"} · ${data.hits.length} 条来源${data.warnings.length ? " · " + data.warnings.join("；") : ""}`, Boolean(data.warnings.length));
  } catch (error) {
    if (memoryDraft === draft) knowledgeFeedback(error.message, true);
  }
}

async function updateKnowledge(payload) {
  if (!memoryDraft || knowledgeSaving || state.busy || state.pending) return;
  const draft = memoryDraft;
  knowledgeSaving = true;
  memoryControls();
  knowledgeFeedback("正在保存知识条目…");
  try {
    const response = await fetch(knowledgePath(), {method: "POST", headers: {"Content-Type": "application/json"}, body: JSON.stringify(payload)});
    if (!response.ok) throw new Error(await response.text());
    draft.knowledgeRows = await response.json();
    drawKnowledge();
    knowledgeFeedback(payload.action === "toggle" ? "知识启用状态已保存。" : "知识条目已保存；仅在触发词命中时注入。" );
    if (payload.action === "save") {
      $("knowledge-editor").open = false;
      $("knowledge-source-panel").open = false;
    }
  } catch (error) {
    knowledgeFeedback(`${error.message} 编辑内容仍保留。`, true);
  } finally {
    knowledgeSaving = false;
    memoryControls();
  }
}

function memoryPath(suffix = "") {
  return `/api/sessions/${encodeURIComponent(memoryDraft.sid)}/memory${suffix}`;
}

function drawMemory() {
  $("memory-versions").replaceChildren();
  $("memory-blocks").replaceChildren();
  const {data} = memoryDraft;
  data.versions.forEach((version, index) => {
    const button = text("button", "");
    button.type = "button";
    button.setAttribute("aria-current", String(version.version_id === memoryDraft.selected));
    const active = version.version_id === data.active_version ? " · 使用中" : "";
    const kind = {edit: "手动修订", compact: "压缩", migration: "旧版迁移"}[version.kind] || version.kind;
    button.append(text("span", `v${data.versions.length - index} · ${kind}${active}`),
                  text("span", `${version.prefix_count} 条原文 · ${new Date(version.created).toLocaleString()}`, "model-caption"));
    if (!version.compatible) button.append(text("span", version.integrity ? "原文已修订，仅供查看" : "完整性校验失败", "model-caption"));
    button.onclick = () => selectMemory(version.version_id);
    $("memory-versions").append(button);
  });
  if (!data.versions.length) $("memory-versions").append(text("p", "尚无摘要，可先用 /compact。", "muted"));
  const originals = text("button", "查看当前完整原文");
  originals.type = "button";
  originals.onclick = () => selectMemory(null);
  $("memory-blocks").append(originals);
  for (const block of data.blocks) {
    const button = text("button", `${block.kind} · ${block.block_id.slice(0, 10)}`);
    button.type = "button";
    button.title = `${block.thread_id}\n${block.created}`;
    button.onclick = () => selectMemoryBlock(block);
    $("memory-blocks").append(button);
  }
}

function drawMemorySources(data) {
  $("memory-sources").textContent = data.sources.map(source =>
    `[${source.idx + 1}] ${source.role} · ${source.message_id} · 修订 ${source.revision}\n${source.content}`
  ).join("\n\n") || "没有原文消息。";
  const start = memoryDraft.offset;
  $("memory-page").textContent = `${data.source_count ? start + 1 : 0}–${Math.min(start + data.sources.length, data.source_count)} / ${data.source_count}`;
  $("memory-prev").disabled = start === 0;
  $("memory-next").disabled = start + data.sources.length >= data.source_count;
  $("memory-page").parentElement.hidden = false;
}

async function selectMemory(vid, offset = 0) {
  if (!memoryDraft || memorySaving) return;
  const draft = memoryDraft;
  if (draft.selected && draft.detail) draft.edits[draft.selected] = $("memory-summary").value;
  const request = ++draft.request;
  try {
    const data = await get(memoryPath(vid ? `/versions/${encodeURIComponent(vid)}` : "/originals"), {mode: draft.mode, offset});
    if (memoryDraft !== draft || draft.request !== request) return;
    draft.selected = vid;
    draft.detail = vid ? data : null;
    draft.offset = offset;
    $("memory-summary").value = vid ? draft.edits[vid] ?? data.summary : "";
    $("memory-summary").hidden = !vid;
    $("memory-summary").previousElementSibling.hidden = !vid;
    $("memory-diff-section").hidden = !vid;
    $("memory-diff").textContent = data.diff || "与父版本相同（或首个版本）。";
    $("memory-meta").textContent = vid
      ? `${data.version_id} · 来源 SHA-256 ${data.source_hash} · 模型 ${data.model || "未记录"}`
      : `当前完整原文 · ${data.source_count} 条消息；历史摘要不会替代这些记录。`;
    $("memory-sources-section").open = !vid;
    drawMemorySources(data);
    drawMemory();
    memoryControls();
  } catch (error) {
    if (memoryDraft === draft && draft.request === request) memoryFeedback(error.message, true);
  }
}

async function selectMemoryBlock(block) {
  if (!memoryDraft || memorySaving) return;
  const draft = memoryDraft, request = ++draft.request;
  if (draft.selected && draft.detail) draft.edits[draft.selected] = $("memory-summary").value;
  try {
    const data = await get(memoryPath(`/blocks/${encodeURIComponent(block.block_id)}`), {mode: draft.mode});
    if (memoryDraft !== draft || draft.request !== request) return;
    draft.selected = null;
    draft.detail = null;
    $("memory-summary").hidden = true;
    $("memory-summary").previousElementSibling.hidden = true;
    $("memory-diff-section").hidden = true;
    $("memory-meta").textContent = `${block.block_id} · 任务 ${block.run_id} · ${block.thread_id}`;
    $("memory-sources").textContent = JSON.stringify(data, null, 2);
    $("memory-sources-section").open = true;
    $("memory-page").parentElement.hidden = true;
    drawMemory();
    memoryControls();
  } catch (error) {
    if (memoryDraft === draft && draft.request === request) memoryFeedback(error.message, true);
  }
}

async function openMemory() {
  if (!state.session || state.busy || state.loading) return;
  memoryDraft = {sid: state.session, mode: state.mode, data: null, detail: null, selected: null, offset: 0, request: 0, edits: {}, knowledgeRows: [], knowledgeEdit: null, searchRequest: 0};
  const draft = memoryDraft;
  $("memory-dialog").showModal();
  $("memory-versions").replaceChildren();
  $("memory-blocks").replaceChildren();
  $("memory-summary").value = "";
  $("memory-meta").textContent = "";
  $("memory-sources").textContent = "";
  $("knowledge-hits").replaceChildren();
  $("knowledge-list").replaceChildren();
  $("knowledge-source-panel").hidden = true;
  $("knowledge-query").value = "";
  $("knowledge-history").checked = false;
  $("research-memory").open = false;
  $("subagent-records").open = false;
  $("subagent-list").replaceChildren();
  $("subagent-report").hidden = true;
  editKnowledge();
  $("knowledge-editor").open = false;
  memoryFeedback("正在读取记忆…");
  memoryControls();
  try {
    const data = await get(memoryPath(), {mode: draft.mode});
    if (memoryDraft !== draft) return;
    draft.data = data;
    drawMemory();
    await selectMemory(data.active_version || data.versions[0]?.version_id || null);
    const entries = await get(`/api/sessions/${encodeURIComponent(draft.sid)}/knowledge`, {mode: draft.mode});
    if (memoryDraft !== draft) return;
    draft.knowledgeRows = entries;
    drawKnowledge();
    knowledgeFeedback("关键词触发，默认当前会话；项目共享需要明确勾选。" );
    await loadSubagents();
    memoryFeedback(state.pending ? "有待处理任务：可查看原文，完成或放弃任务后才能更改摘要。" : "保存修订会创建新版本；关闭面板不会影响输入草稿或附件。" );
  } catch (error) {
    if (memoryDraft === draft) memoryFeedback(error.message, true);
  }
}

async function changeMemory(action, reset = false) {
  if (!memoryDraft?.data || memorySaving || state.busy || state.pending) return;
  if (action === "restore" && !confirm(reset ? "切换为完整原文上下文？长对话可能超出模型上限，原文和摘要版本均会保留。" : "恢复此摘要用于下一轮？此版本之后的消息仍会完整保留。")) return;
  const draft = memoryDraft;
  memorySaving = true;
  memoryControls();
  memoryFeedback("正在保存…");
  try {
    const response = await fetch(`${memoryPath()}?${new URLSearchParams({mode: draft.mode})}`, {
      method: "POST", headers: {"Content-Type": "application/json"},
      body: JSON.stringify({action, version_id: reset ? null : draft.selected,
                            summary: $("memory-summary").value,
                            token: {revision: draft.data.revision, active_version: draft.data.active_version}}),
    });
    if (!response.ok) throw new Error(await response.text());
    draft.data = await response.json();
    draft.edits = {};
    draft.selected = null;
    draft.detail = null;
    memorySaving = false;
    drawMemory();
    await selectMemory(draft.data.active_version || null);
    memoryFeedback(action === "edit" ? "修订已保存为新版本并启用，原文未改动。" : "上下文已切换，原文和后续消息均未删除。" );
  } catch (error) {
    memoryFeedback(`${error.message} 当前编辑内容仍保留。`, true);
  } finally {
    memorySaving = false;
    memoryControls();
  }
}

