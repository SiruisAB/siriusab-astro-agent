"""天文 Agent 核心引擎与命令行入口（图形工作台默认使用 Rust 原生工作台 `启动原生工作台.bat` 或 `workspace.py`）。

四种模式（运行中用 /mode 切换，或启动时 --mode <名称>，--chat 等价于 --mode chat）：

- agent    通用模式：查天体数据、算坐标、执行 shell（需审批），工具循环
- research 科研构思：提出有新意的科学 idea、设计验证路径（仅查询类工具）
- code     代码工程：读代码、改代码、运行验证（含 shell，需审批）
- chat     学术问答：两阶段深度思考后一次性输出，可查 arXiv/ADS/SIMBAD

每个模式是独立的 agent 实例：各自的提示词、工具子集、对话记忆互不共享。

模型支持多档案热切换：.env 中用 MODEL_NAME_<名字> 定义附加档案，运行中 /model <名字>
切换（或启动时 --model <名字>）。对话历史存在 sessions.db，与模型无关——新模型读取
完整历史即可无缝衔接此前进展。

运行前：复制 .env.example 为 .env 并填入你的 API key。
"""

import base64
import io
import mimetypes
import os
import re
import sqlite3
import sys
import uuid
import zipfile
from pathlib import Path

from dotenv import load_dotenv
from deepagents.backends import FilesystemBackend
from deepagents.middleware import FilesystemMiddleware
from deepagents.middleware.patch_tool_calls import PatchToolCallsMiddleware
from langchain.agents import create_agent
from langchain.agents.middleware import (
    HumanInTheLoopMiddleware,
    ModelRetryMiddleware,
    TodoListMiddleware,
    ToolRetryMiddleware,
)
# 用 DeepAgents 的摘要中间件而不是 langchain 的：前者接收 backend，会把被驱逐的
# 历史原文完整 offload 到 conversation_history/<session>.md，并在摘要里写明文件路径，
# 与 tools.py 的手动 compress 归档一起构成「原文不丢」的闭环。
from deepagents.middleware.summarization import SummarizationMiddleware
from langchain_core.messages import AIMessage, HumanMessage, SystemMessage, ToolMessage
from langchain_openai import ChatOpenAI
from langgraph.checkpoint.sqlite import SqliteSaver

from chatstore import PLACEHOLDER_TITLE, ChatHistoryChanged, ChatStore
from compact import compact_focus, compact_session, compression_result, content_text, observe_qwen, plan_compaction, summarize, summary_message
from model_endpoints import resolve_endpoint
from tools import get_tools, project_root
from approval_policy import interrupt_config, permission_middleware, restricted_filesystem_backend
from durable_tools import DurableToolResults
from conversation_archive import ConversationArchive
from prompt_layers import DATA_RULES, prepare_retrieval, retrieval_message, source_tool
from research_subagents import DELEGATION_RULES, TOOL_NAMES as SUBAGENT_TOOL_NAMES, agent_tools as research_agent_tools, chat_tools as research_chat_tools
from skill_runtime import SkillRuntime, skill_message
from test_subagent import DELEGATION_RULES as TEST_DELEGATION_RULES, agent_tools as test_agent_tools
from web_advisor import RULES as WEB_ADVISOR_RULES, agent_tools as web_advisor_tools
from experiment_tools import RULES as EXPERIMENT_RULES, agent_tools as experiment_agent_tools
from model_profiles import list_model_profiles

# ========== 各模式的系统提示词 ==========
from mode_prompts import (
    CHAT_DRAFT_PROMPT,
    CHAT_PROMPT,
    CODE_PROMPT,
    RESEARCH_PROMPT,
    SYSTEM_PROMPT,
)

from attachments import (  # noqa: F401 - re-exported for legacy callers
    _artifact_auto_fetch,
    _compose_question,
    _history_note,
    _read_attachment,
    _split_attachments,
    artifact_note,
    enrich_error,
    fetch_artifacts,
)
from cli_repl import HELP_TEXT, _repl, handle_command, session_command  # noqa: F401

# ========== 模式配置：提示词 + 工具子集 ==========

MODE_CONFIGS = {
    "agent": {
        "desc": "通用模式：查天体数据、算坐标、执行 shell（需审批）",
        "prompt": SYSTEM_PROMPT,
        "tools": "all",
    },
    "code": {
        "desc": "代码工程：读代码、改代码、运行验证（含 shell，需审批）",
        "prompt": CODE_PROMPT,
        "tools": "all",
    },
    "chat": {
        "desc": "学术问答（两阶段深度思考，可查 arXiv/ADS/SIMBAD，无 shell）",
        "prompt": CHAT_PROMPT,
        "tools": "query",
    },
    "research": {
        "desc": "科研构思：查新优先（提 idea 前先检索 arXiv/ADS 确认新颖性），五要素结构化",
        "prompt": RESEARCH_PROMPT,
        "tools": "research",
    },
}

def compose_system(default_prompt: str, custom_prompt: str) -> str:
    """组装系统提示词：默认提示词 + 可选的用户附加要求。"""
    if default_prompt and custom_prompt:
        return f"{default_prompt}\n\n[用户附加要求]\n{custom_prompt}"
    if custom_prompt:
        return f"[用户附加要求]\n{custom_prompt}"
    return default_prompt


def build_model(profile: dict | None = None, *, model_class=ChatOpenAI, **options) -> ChatOpenAI:
    """构建模型实例（OpenAI 兼容协议）。profile 缺省时读 .env 主档案。"""
    load_dotenv()
    if profile is None:
        profiles = list_model_profiles()
        profile = profiles.get("default") or next(iter(profiles.values()), None) or {
            "model": "gpt-4o-mini", "api_key": None, "base_url": None,
        }
    if not profile.get("api_key"):
        raise ValueError(
            f"模型档案 {profile.get('model', '?')} 缺少 API_KEY"
            "（请在工作台设置中填写 Key，或检查 .env 中的 API_KEY）"
        )
    options.setdefault("temperature", 0)
    endpoint = resolve_endpoint(profile.get("base_url"), profile.get("api_type", "chat_completions"))
    options.setdefault("use_responses_api", endpoint["api_type"] == "responses")
    if options["use_responses_api"]:
        options.setdefault("output_version", "responses/v1")
        # Keep checkpoint replay local; never depend on retained provider response IDs.
        options.setdefault("store", False)
    # 上下文窗口元数据：SummarizationMiddleware 的 fraction 触发器需要它
    # （langchain 只对注册表里的知名模型自带 profile，自定义模型名如
    # qwen3.8-27b-coder390 必须显式传入，否则 build_agent 直接抛 ValueError）。
    if "profile" not in options:
        raw = str(profile.get("context_window") or os.environ.get("CONTEXT_WINDOW", ""))
        if raw.isascii() and raw.isdecimal() and 0 < int(raw) <= 9_999_999:
            options["profile"] = {"max_input_tokens": int(raw)}
    if profile["model"].casefold() == "qwen3.8-27b-coder390":
        from qwen_runtime import CONTEXT_WINDOW, guarded_model_class
        if options["use_responses_api"]:
            raise ValueError("此 Qwen 服务须选择 Chat Completions 接口")
        options.setdefault("profile", {"max_input_tokens": CONTEXT_WINDOW})
        options.setdefault("reasoning_effort", profile.get("reasoning_effort") or "none")
        options.setdefault("max_tokens", 1024)
        options["max_retries"] = 0
        options["streaming"] = True
        options["disable_streaming"] = False
        options.setdefault("timeout", 120)
        if isinstance(model_class, type) and issubclass(model_class, ChatOpenAI):
            model_class = guarded_model_class(model_class)
    elif profile.get("reasoning_effort") and profile["reasoning_effort"] != "none":
        options.setdefault("reasoning_effort", profile["reasoning_effort"])
    model = model_class(
        model=profile["model"],
        api_key=profile["api_key"],
        base_url=endpoint["base_url"],  # OpenAI 官方可不填
        **options,
    )
    from turn_control import CURRENT
    control = CURRENT.get()
    return control.track_model(model) if control else model


_CHECKPOINTER = None


def _get_checkpointer() -> SqliteSaver:
    """持久记忆：会话存 sessions.db，重启后可恢复（懒初始化单例）。"""
    global _CHECKPOINTER
    if _CHECKPOINTER is None:
        # 绝对路径：sessions.db 永远在项目目录，不跟随启动时的工作目录漂移
        db_path = Path(__file__).resolve().parent / "sessions.db"
        conn = sqlite3.connect(str(db_path), check_same_thread=False)
        _CHECKPOINTER = SqliteSaver(conn)
    return _CHECKPOINTER


def build_agent(model: ChatOpenAI, mode: str, custom_prompt: str = "", *, checkpointer=None, root_dir=None, on_subagent=None,
                skill_scope=None, selected_skills=None, on_skill=None, on_web_advisor=None, cancelled=None, turn_control=None, on_experiment=None,
                approval_mode="default", use_default_prompt: bool = True, default_prompt_override: str | None = None):
    """构建指定模式的 agent 实例，返回 (agent, config)。各模式记忆独立。

    middleware 组合（全部现成组件）：
    - HumanInTheLoopMiddleware   shell 命令人工审批
    - ModelRetryMiddleware       模型限流/超时自动重试
    - ToolRetryMiddleware        工具失败重试
    - TodoListMiddleware         任务清单复述（对抗长上下文目标漂移）
    - FilesystemMiddleware       结构化文件工具（read/write/edit/glob）+
                                 超 20K token 的工具结果自动落盘驱逐
    - SummarizationMiddleware    历史超限时结构化摘要兜底
    """
    cfg = MODE_CONFIGS[mode]
    project_dir = str(root_dir or Path(__file__).resolve().parent)
    _fs_backend = restricted_filesystem_backend(project_dir)
    metadata = getattr(model, "profile", None) or {}
    # A new GUI-configured custom model may have no registered context limit.
    # Keep it usable without inventing a token window; users can set its real limit.
    summary_trigger = ("fraction", 0.8) if metadata.get("max_input_tokens") else ("messages", 40)
    skills = SkillRuntime(project_dir, scope=skill_scope, on_event=on_skill)
    selected_context = skills.selected(selected_skills)
    from turn_control import control_middleware
    agent_tools = [*(get_tools(cfg["tools"]) if cfg["tools"] else []), *research_agent_tools(model, project_dir, mode, on_subagent),
                   *test_agent_tools(model, project_dir, mode, on_subagent), *web_advisor_tools(model, project_dir, mode, on_web_advisor, cancelled),
                   *experiment_agent_tools(project_dir, mode, on_experiment), *skills.tools()]
    if approval_mode == "read_only":
        agent_tools = [tool for tool in agent_tools if tool.name not in {"create_experiment", "delegate_tests", "ask_web_advisor", "compress"}]
    agent = create_agent(
        model=model,
        tools=agent_tools,
        system_prompt=compose_system((cfg["prompt"] if default_prompt_override is None else default_prompt_override) if use_default_prompt else "", custom_prompt) + DATA_RULES + DELEGATION_RULES + EXPERIMENT_RULES + ((TEST_DELEGATION_RULES + WEB_ADVISOR_RULES) if mode in {"agent", "code"} else "") + skills.prompt() + (
            "\n缺少执行任务所必需的选择时，使用 ask_user 提问并等待回答。"
            "查看远程服务器目录或文本优先使用 ssh_read；它只支持列目录、读文本和查看文件信息。"
            "明确的只读命令可直接执行；修改命令、覆盖文件和修改源码会请求审批。"
            "用户拒绝某操作后不要以其他工具绕过该决定。" if mode != "chat" else ""),
        middleware=[
            permission_middleware(project_dir, approval_mode),
            PatchToolCallsMiddleware(),
            HumanInTheLoopMiddleware(
                interrupt_on=interrupt_config(project_dir, approval_mode, [tool.name for tool in agent_tools])
            ),
            ModelRetryMiddleware(max_retries=0 if getattr(model, "qwen_guarded", False) else 3),
            ToolRetryMiddleware(max_retries=2),
            DurableToolResults(project_dir),
            *([control_middleware(turn_control)] if turn_control else []),
            TodoListMiddleware(),
            FilesystemMiddleware(
                backend=_fs_backend,
                tools=["ls", "read_file", "glob", "grep"] + ([] if approval_mode == "read_only" else ["write_file", "edit_file"]),
            ),
            # 显式给 trigger：新版默认 trigger=None 会让摘要永不触发。
            # backend 让被驱逐的历史原文落盘到 conversation_history/，可 read_file 取回。
            SummarizationMiddleware(
                model=model.model_copy(update={"reasoning_effort": "none"}) if getattr(model, "qwen_guarded", False) else model,
                backend=_fs_backend,
                trigger=summary_trigger,
                keep=("messages", 20),
            ),
            # Innermost tool wrapper sees full results before filesystem offloading.
            ConversationArchive(),
        ],
        checkpointer=_get_checkpointer() if checkpointer is None else checkpointer,
    )
    # 每个模式独立 thread_id，对话记忆互不污染
    return agent, {"configurable": {"thread_id": f"mode-{mode}", **({"skill_context": selected_context} if selected_context else {})}}


CHAT_MAX_TOOL_ROUNDS = 6  # 两阶段各自的工具调用轮数上限，防止失控


def _msg_reasoning(resp) -> str:
    """提取模型自带的思考过程（deepseek-reasoner / GLM thinking 等返回的 reasoning_content）。"""
    kw = getattr(resp, "additional_kwargs", {}) or {}
    r = kw.get("reasoning_content")
    return r.strip() if isinstance(r, str) and r.strip() else ""


def _stream_round(model_bt, convo, on_delta=None):
    """跑一轮对话（bind_tools 后的模型）。

    on_delta 传入时用 stream 模式：文本增量逐段回调（reasoning_content 静默累积，
    不回调）；否则用 invoke。返回 (content, reasoning 原始累积, tool_calls, 本轮完整消息)。
    """
    if on_delta is None:
        resp = model_bt.invoke(convo)
        kw = getattr(resp, "additional_kwargs", {}) or {}
        return content_text(resp.content), (kw.get("reasoning_content") or ""), (resp.tool_calls or []), resp
    final = None
    reasoning = ""
    for chunk in model_bt.stream(convo):
        final = chunk if final is None else final + chunk  # AIMessageChunk 可累加
        kw = getattr(chunk, "additional_kwargs", {}) or {}
        reasoning += kw.get("reasoning_content") or ""
        delta = content_text(chunk.content)
        if delta:
            on_delta(delta)
    if final is None:
        return "", "", [], None
    return content_text(final.content), reasoning, (final.tool_calls or []), final


def _chat_loop(
    model: ChatOpenAI, system_content: str, messages: list, tools: list,
    trace: list | None = None, on_delta=None, on_archive=None, final_stage=False,
):
    """chat 模式的内部对话循环：模型可自主调用文献/数据检索工具。

    与 agent 模式的区别：只挂查询+文献类工具（无 shell），轮数有上限，
    整个循环的中间过程（工具调用与结果）不进入对话历史。
    trace 传入列表时记录每次工具调用（对话界面展示思考过程用）。
    on_delta 传入时流式回调每轮文本增量（对话界面逐段渲染用）。
    返回 (回复文本, reasoning_content 或 "")；回复为各轮文本的拼接
    （通常只有最后一轮有文本，中间轮的简短说明也会保留）。
    """
    from turn_control import CURRENT
    control = CURRENT.get()
    if not tools and not control:
        convo = [SystemMessage(content=system_content), *messages]
        if on_archive:
            on_archive(convo)
        content, reasoning, _, msg = _stream_round(model, convo, on_delta)
        if on_archive and msg is not None:
            on_archive([*convo, msg])
        return content, reasoning.strip()

    model_bt = model.bind_tools(tools) if tools else model
    by_name = {t.name: t for t in tools}
    convo = [SystemMessage(content=system_content), *messages]
    reasoning = ""
    texts: list = []
    for _ in range(CHAT_MAX_TOOL_ROUNDS):
        if control:
            control.check()
            additions = control.additions()
            if additions:
                convo.extend(additions)
                texts.clear()
                reasoning = ""
        if on_archive:
            on_archive(convo)
        content, round_reasoning, tool_calls, msg = _stream_round(model_bt, convo, on_delta)
        reasoning = reasoning or round_reasoning.strip()
        if isinstance(content, str) and content:
            texts.append(content)
        if not tool_calls:
            if on_archive and msg is not None:
                on_archive([*convo, msg])
            if control:
                if msg is not None:
                    convo.append(msg)
                if control.has_pending() or final_stage and not control.seal_if_empty():
                    continue
            return "\n\n".join(texts), reasoning
        convo.append(msg)
        for tc in tool_calls:
            if control:
                control.check()
                if control.has_pending():
                    convo.append(ToolMessage(content="用户已补充新方向，本次旧工具请求已取消，未执行。", tool_call_id=tc["id"], status="error"))
                    continue
            tool = by_name.get(tc["name"])
            if control and getattr(control, "approval_mode", "default") == "ask" and tool:
                decision = control.review_tool(tc["name"], tc["args"])
                if decision["type"] == "reject":
                    convo.append(ToolMessage(content=decision.get("message") or "用户拒绝，操作未执行。", tool_call_id=tc["id"], status="error"))
                    continue
                if decision["type"] == "edit":
                    tc = {**tc, "args": decision["edited_action"]["args"]}
            if control and getattr(control, "approval_mode", "default") == "read_only":
                from approval_policy import read_only_tool
                if not read_only_tool(project_root(), tc["name"], tc["args"]):
                    convo.append(ToolMessage(content="只读模式：此操作未执行。", tool_call_id=tc["id"], status="error"))
                    continue
            if tool and tc["name"] in SUBAGENT_TOOL_NAMES:
                result = tool.invoke({"name": tc["name"], "args": tc["args"], "id": tc["id"], "type": "tool_call"})
                result = result.content if isinstance(result, ToolMessage) else result
            else:
                result = tool.invoke(tc["args"]) if tool else f"未知工具: {tc['name']}"
            convo.append(ToolMessage(content=str(result), tool_call_id=tc["id"]))
            if on_archive:
                on_archive(convo)
            if trace is not None:
                trace.append({
                    "tool": tc["name"],
                    "args": {k: str(v)[:80] for k, v in (tc["args"] or {}).items()},
                    "result": str(result)[:150],
                })
    if control and final_stage and not control.seal_if_empty():
        raise ValueError("本轮达到模型步骤上限，补充指令尚未进入模型；请在下一轮继续")
    return "\n\n".join(texts), reasoning  # 轮数上限兜底


def chat_reply(
    model: ChatOpenAI, chat_history: list, question: str, custom_prompt: str = "",
    attachments: list[str] | None = None,
    on_draft=None, on_answer=None,
    profile_name: str | None = None,
    on_archive=None,
    retrieval_data="",
    memory_tools=None,
    skill_context="",
    skill_catalog="",
    use_default_prompt: bool = True,
    default_prompt_override: str | None = None,
):
    """学术问答模式：两阶段生成，两阶段均可自主调用文献/数据检索工具。

    对用户而言仍是一次性输出；草稿与工具调用的中间过程不进入对话历史。
    custom_prompt 为可选附加提示词，草稿和终答阶段都会叠加。
    attachments 为待附加的文件路径列表（文本拼进提问、图片转多模态 block）；
    附件全文只出现在本轮的模型请求里，对话历史只留文件名，避免历史无限膨胀。
    两阶段时附件分流：文本类两轮都发（终答要核对原文）；图片/PDF/压缩包只在
    草稿轮发，终答阶段注明以草稿引用为准（避免视觉负载翻倍）。
    on_draft / on_answer：草稿、终答阶段的流式增量回调（对话界面传，
    逐段渲染；REPL 不传即无流式）。
    profile_name：当前模型档案名，分档案开关（PDF_MODE_<档案> 等）靠它生效。
    环境变量 CHAT_TWO_STAGE=0 时切换为单阶段直答（1~2 次模型调用，更省）。
    返回 (回复文本, 思考过程 dict)：
    thinking = {"draft": 两阶段草稿或 None, "trace": 工具调用轨迹,
                "reasoning": 模型自带 reasoning_content 或 ""}
    """
    tools = [*get_tools("query"), *(memory_tools or [])]  # Queries + a session-bound, read-only original resolver; no shell.
    from turn_control import CURRENT
    control = CURRENT.get()
    applied_start = len(control.applied) if control else 0
    attach = [a for a in (attachments or []) if a]
    text_attach, visual_attach = _split_attachments(attach)
    # 本轮真正发给模型的消息（含附件全文/图片），与写进历史的轻量版分开
    human_now = HumanMessage(content=_compose_question(question, attach,
                                                        profile_name=profile_name))
    trace: list = []
    thinking = {"draft": None, "trace": trace, "reasoning": ""}
    retrieved = [retrieval_message(retrieval_data)] if retrieval_data else []
    if skill_context:
        retrieved.append(skill_message(skill_context))
    two_stage = os.environ.get("CHAT_TWO_STAGE", "0" if getattr(model, "qwen_guarded", False) else "1")
    final_mode_prompt = CHAT_PROMPT if default_prompt_override is None else default_prompt_override
    if two_stage.lower() in ("0", "false", "no", "off"):
        # 单阶段直答：一次调用，模型仍可自主查文献/数据
        reply, thinking["reasoning"] = _chat_loop(
            model,
            compose_system(final_mode_prompt if use_default_prompt else "", custom_prompt) + DATA_RULES + DELEGATION_RULES + skill_catalog,
            [*chat_history, *retrieved, human_now],  # Retrieved evidence is ephemeral, not visible user history.
            tools,
            trace=trace,
            on_delta=on_answer,
            on_archive=on_archive,
            final_stage=True,
        )
    else:
        # 阶段一：内部草稿，自由推理试错，可查文献/天体数据（全部附件都在场）
        draft, _ = _chat_loop(
            model,
            compose_system(CHAT_DRAFT_PROMPT if use_default_prompt else "", custom_prompt) + DATA_RULES + DELEGATION_RULES + skill_catalog,
            [*retrieved, human_now],
            tools,
            trace=trace,
            on_delta=on_draft,
            on_archive=on_archive,
        )
        thinking["draft"] = draft
        # 阶段二：基于草稿输出结构化、标注置信度的最终回答。
        # 文本类附件重发（终答要直接核对原文）；图片/PDF/压缩包不重发，
        # 注明以草稿引用为准——重发会让一次问答的视觉 token 翻倍。
        stage2_extra = f"--- 内部思考草稿（供核查、修正、取舍）---\n{draft}"
        if visual_attach:
            names = "、".join(os.path.basename(v) for v in visual_attach)
            stage2_extra += (
                f"\n\n[说明] 附件 {names} 的完整内容已在上面的草稿阶段分析过，"
                "本轮未重复发送；请以草稿中对它们的引用为准，不要声称能直接看到附件原文。"
            )
        reply, thinking["reasoning"] = _chat_loop(
            model,
            compose_system(final_mode_prompt if use_default_prompt else "", custom_prompt) + DATA_RULES + DELEGATION_RULES + skill_catalog,
            [
                *chat_history,  # 此前的对话历史
                *retrieved,
                HumanMessage(content=_compose_question(
                    question, text_attach,
                    extra=stage2_extra,
                    profile_name=profile_name,
                )),
                *(control.applied_messages(applied_start) if control else []),
            ],
            tools,
            trace=trace,
            on_delta=on_answer,
            on_archive=on_archive,
            final_stage=True,
        )
    chat_history.extend([
        HumanMessage(content=_history_note(question, attach)),
        *(control.applied_messages(applied_start) if control else []),
        AIMessage(content=reply),
    ])
    return reply, thinking


def session_chat_reply(ctx: dict, question: str, *, on_draft=None, on_answer=None):
    """执行一轮 chat，保存成功后再更新供界面和下一轮使用的内存历史。"""
    history = ctx["chat_history"]
    history_size = len(history)
    store = ctx.get("store")
    sid = ctx.get("session_id")
    updated_history = history.copy()
    run_id = uuid.uuid4().hex
    on_archive = (lambda messages: store.archive_messages(sid, messages, run_id=run_id,
                                                         thread_id=f"chat-{sid}-{run_id}", kind="chat_trace")) if store else None
    retrieval = prepare_retrieval(store, sid, "chat", question, knowledge=ctx.get("knowledge"),
                                  prefix=ctx.get("context_prefix_count", 0), budget=ctx.get("retrieval_budget", 6000)) if store else {"text": ""}
    if retrieval["text"] and ctx.get("on_retrieval"):
        ctx["on_retrieval"](retrieval)
    model = observe_qwen(session_model(ctx), lambda messages: on_archive(messages)) if on_archive else session_model(ctx)
    skills = SkillRuntime(ctx.get("project_dir") or Path(__file__).resolve().parent, scope=run_id, on_event=ctx.get("on_skill"))
    skill_context = skills.selected(ctx.get("selected_skills"))
    reply, thinking = chat_reply(
        model, updated_history, question,
        custom_prompt=ctx["custom_prompts"].get("chat", ""),
        attachments=ctx.get("attachments"),
        on_draft=on_draft,
        on_answer=on_answer,
        profile_name=ctx.get("current"),
        on_archive=on_archive,
        retrieval_data=retrieval["text"],
        memory_tools=[*( [source_tool(store, sid), *research_chat_tools(model, Path(store._path).parent, store, sid, run_id, ctx.get("on_subagent"))] if store else []), *skills.tools()],
        skill_context=skill_context, skill_catalog=skills.prompt(),
        use_default_prompt=ctx.get("use_default_prompt", True),
        default_prompt_override=ctx.get("mode_prompt"),
    )
    if metadata := ctx.get("message_metadata"):
        for message in updated_history[history_size:]:
            message.additional_kwargs.setdefault("workbench", metadata(message.type))
    if store is not None:
        saved_count = ctx["saved_message_count"]
        prefix = ctx.get("context_prefix_count", 0)
        active_saved_count = saved_count - prefix + (1 if prefix else 0)
        saved_history = ([*store.load_messages(sid)[:prefix], *updated_history[1:]]
                         if prefix else updated_history)
        try:
            store.replace_messages(sid, saved_history, first_question=question,
                                   expected_count=saved_count, expected_token=ctx.get("memory_token"))
        except ChatHistoryChanged:
            pending = history[active_saved_count:]
            load_chat_session(ctx, sid)
            history.extend(pending)
            raise
        saved, active, active_prefix, token = store.capture_context(sid)
        ctx["saved_message_count"] = len(saved)
        ctx["context_prefix_count"] = active_prefix
        ctx["memory_token"] = token
        history[:] = active
        return reply, thinking
    history.extend(updated_history[history_size:])
    return reply, thinking


# 会话级采样参数：/param 的别名 → ChatOpenAI 实参名，及取值范围
_PARAM_ALIASES = {"temp": "temperature", "temperature": "temperature",
                  "top_p": "top_p", "max_tokens": "max_tokens"}
_PARAM_LIMITS = {"temperature": (0.0, 2.0), "top_p": (0.0, 1.0),
                 "max_tokens": (64, 200000)}


def param_command(text: str, ctx: dict) -> str:
    """会话级采样参数（/param）：仅 chat 模式的模型生效，落到当前会话元数据。

    用法：/param（查看）| /param temp <0~2> | /param top_p <0~1> |
    /param max_tokens <数值> | /param reset
    """
    parts = text.split()
    store: ChatStore = ctx["store"]
    sid = ctx["session_id"]
    if len(parts) == 1 or parts[1].lower() in ("list", "show"):
        params = store.get_params(sid)
        if not params:
            return ("当前会话参数：未设置（跟随全局 temperature=0）\n"
                    "设置: /param temp <0~2> | /param top_p <0~1> | /param max_tokens <数值>\n"
                    "重置: /param reset")
        lines = [f"  {k} = {v}" for k, v in sorted(params.items())]
        return "当前会话参数：\n" + "\n".join(lines) + "\n重置: /param reset"
    if parts[1].lower() == "reset":
        store.set_params(sid, {})
        return "已重置会话参数（恢复全局 temperature=0）"
    key = _PARAM_ALIASES.get(parts[1].lower())
    if key is None:
        return f"未知参数 {parts[1]!r}。可用: temp / top_p / max_tokens（/param 查看）"
    if len(parts) < 3:
        return f"用法: /param {parts[1]} <数值>"
    try:
        value = float(parts[2])
    except ValueError:
        return f"数值无效: {parts[2]!r}"
    if key == "max_tokens":
        value = int(value)
    lo, hi = _PARAM_LIMITS[key]
    if not (lo <= value <= hi):
        return f"{key} 超出范围 [{lo}, {hi}]"
    params = store.get_params(sid)
    params[key] = value
    store.set_params(sid, params)
    return f"已设置本会话 {key} = {value}（仅 chat 模式，即时生效）"


def session_model(ctx: dict):
    """chat 模式当前会话用的模型实例。

    未设置会话级参数时直接复用全局模型（零开销）；设置了则按 (档案, 参数)
    现建 ChatOpenAI 并缓存在 ctx["session_models"]，改参数后缓存键变化自动重建。
    """
    store = ctx.get("store")
    params = store.get_params(ctx["session_id"]) if store else {}
    if not params:
        return ctx["model"]
    key = (ctx.get("current"), tuple(sorted(params.items())))
    cache = ctx.setdefault("session_models", {})
    if key not in cache:
        profile = ctx["profiles"].get(ctx.get("current"), {})
        if "model_factory" in ctx:
            cache[key] = ctx["model_factory"](**params)
            return cache[key]
        cache[key] = build_model(profile, **params)
    return cache[key]


def load_chat_session(ctx: dict, sid: str) -> None:
    messages, context, prefix, token = ctx["store"].capture_context(sid)
    ctx["session_id"] = sid
    ctx["chat_history"][:] = context
    ctx["context_prefix_count"] = prefix
    ctx["saved_message_count"] = len(messages)
    ctx["memory_token"] = token


def compact_command(text: str, mode: str, ctx: dict) -> dict:
    """Compact the current chat session or persistent agent thread without a tool loop."""
    focus = compact_focus(text)
    if focus is None:
        raise ValueError("用法：/compact [保留重点]")
    if mode == "chat":
        # Unsaved model handoff notes remain in the active context after compaction.
        prefix = ctx.get("context_prefix_count", 0)
        active_saved = ctx["saved_message_count"] - prefix + (1 if prefix else 0)
        pending = ctx["chat_history"][active_saved:]
        result = compact_session(ctx["store"], ctx["session_id"], ctx["model"], focus)
        if result["changed"]:
            load_chat_session(ctx, ctx["session_id"])
            ctx["chat_history"].extend(pending)
        return result

    from langchain_core.messages import RemoveMessage
    from langgraph.graph.message import REMOVE_ALL_MESSAGES
    from tools import _archive_block

    agents = ctx["agents"]
    custom = ctx["custom_prompts"].get(mode, "")
    if mode not in agents or agents[mode]["model"] != ctx["current"] or agents[mode]["custom"] != custom:
        agent, config = build_agent(ctx["model"], mode, custom)
        agents[mode] = {"agent": agent, "config": config, "model": ctx["current"], "custom": custom}
    record = agents[mode]
    agent, config = record["agent"], record["config"]
    snapshot = agent.get_state(config)
    if snapshot.next:
        raise RuntimeError("当前任务尚未结束，请完成任务或命令审批后再执行 /compact。")
    messages = snapshot.values.get("messages", [])
    cut, reason = plan_compaction(messages)
    if not cut:
        return {"changed": False, "text": reason}
    summary_model = observe_qwen(ctx["model"], lambda raw: _archive_block(
        config["configurable"]["thread_id"], "Qwen 原始压缩响应", raw))
    summary = summarize(summary_model, messages[:cut], focus)
    # Preserve any system messages; each protected human turn keeps all its tool results.
    systems = [m for m in messages[:cut] if isinstance(m, SystemMessage)]
    after = [*systems, summary_message(summary), *messages[cut:]]
    result = compression_result(messages, after, summary, cut)
    if not result["changed"]:
        return result
    if agent.get_state(config).config != snapshot.config:
        raise ChatHistoryChanged("压缩期间任务已更新，请重新执行 /compact。")
    block = _archive_block(config["configurable"]["thread_id"], summary, messages[:cut])
    after[len(systems)] = summary_message(
        f"原文归档：decompress('{block}')；search_context 可检索归档。\n{summary}")
    result = compression_result(messages, after, summary, cut)
    if not result["changed"]:
        return result
    agent.update_state(config, {"messages": [RemoveMessage(id=REMOVE_ALL_MESSAGES), *after]})
    return result


def main():
    if "--doctor" in sys.argv:
        import doctor

        raise SystemExit(doctor.main([arg for arg in sys.argv[1:] if arg != "--doctor"]))
    profiles = list_model_profiles()
    agents = {}  # 模式名 -> (agent, config)，首次使用时懒创建

    # 启动参数：--chat 等价于 --mode chat；--mode <名称> 进入指定模式；
    # --model <档案名> 指定初始模型；--prompt "<内容>" 为启动模式预置附加提示词；
    # --repl 使用旧式逐行交互（默认是对话式界面）
    mode = "agent"
    if "--chat" in sys.argv:
        mode = "chat"
    for i, arg in enumerate(sys.argv):
        if arg == "--mode" and i + 1 < len(sys.argv) and sys.argv[i + 1] in MODE_CONFIGS:
            mode = sys.argv[i + 1]
    start_profile = "default" if "default" in profiles else next(iter(profiles), "default")
    for i, arg in enumerate(sys.argv):
        if arg == "--model" and i + 1 < len(sys.argv) and sys.argv[i + 1] in profiles:
            start_profile = sys.argv[i + 1]

    try:
        model = build_model(profiles.get(start_profile))
    except ValueError as e:
        raise SystemExit(f"{e}——请先在工作台设置中添加模型，或配置 .env 后再运行。")

    custom_prompts: dict[str, str] = {}  # 模式名 -> 附加提示词（可有可无）
    for i, arg in enumerate(sys.argv):
        if arg == "--prompt" and i + 1 < len(sys.argv):
            custom_prompts[mode] = sys.argv[i + 1]

    # chat 多会话：启动时恢复最近使用的会话（消息存 sessions.db，重启不丢）
    store = ChatStore(Path(__file__).resolve().parent / "sessions.db")
    from knowledge_store import KnowledgeStore
    knowledge_root = Path(__file__).resolve().parent
    knowledge_stores = {"chat": store}
    for knowledge_mode in ("agent", "research", "code"):
        knowledge_path = knowledge_root / ".workbench" / f"{knowledge_mode}.db"
        if knowledge_path.is_file():
            knowledge_stores[knowledge_mode] = ChatStore(knowledge_path)
    knowledge = KnowledgeStore(knowledge_root, knowledge_stores)
    sessions = store.list_sessions()
    if sessions:
        session_id = sessions[0]["id"]
        chat_history = store.load_messages(session_id)
    else:
        session_id = store.create_session()
        chat_history = []

    ctx = {  # 共享运行时状态：REPL 与对话界面共用，handle_command 直接修改其中的字段
        "profiles": profiles,
        "current": start_profile,
        "model": model,
        "agents": agents,
        "store": store,  # chat 多会话存储
        "session_id": session_id,
        "chat_history": chat_history,
        "saved_message_count": len(chat_history),  # 不含尚未保存的模型交接说明
        "custom_prompts": custom_prompts,
        "knowledge": knowledge,
        "attachments": [],  # chat 模式的待附加文件（/file 管理）
    }

    load_chat_session(ctx, session_id)
    _repl(mode, ctx)



if __name__ == "__main__":
    main()
