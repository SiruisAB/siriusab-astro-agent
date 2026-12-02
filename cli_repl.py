"""Interactive CLI slash-command loop and session helpers for `python main.py`."""

from langchain_core.messages import HumanMessage
from attachments import _artifact_auto_fetch, _read_attachment, artifact_note, enrich_error, fetch_artifacts
from chatstore import PLACEHOLDER_TITLE, ChatStore

HELP_TEXT = """
命令：
  /mode [agent|research|code|chat]  切换模式
  /mode                             查看所有模式与当前选择
  /model [档案名]                   切换底层模型（档案在 .env 用 MODEL_NAME_<名字> 配置）
  /model                            查看已配置的模型档案与当前模型
  /prompt <内容>                    为当前模式设置附加提示词（可有可无，叠加在默认提示词上）
  /param [参数] [数值]              chat 会话级采样参数：temp / top_p / max_tokens
                                    /param 查看 | /param reset 重置
  /compact [保留重点]               手动压缩当前上下文，保留最近两轮与完整原始记录
  /resume                           恢复当前任务中等待审批或回答的中断
  /session                          chat 多会话：查看列表 / new [标题] / <编号> 切换
                                    / rename <标题> / del <编号>
  /file <路径> [更多…]              附加文件给模型（chat 模式：文本/源码/CSV/JSON/PDF/图片）
  /file                             查看已附加文件
  /file clear                       清除全部附件（移除单个: /file -1）
  /prompt off                       清除当前模式的附加提示词
  /prompt                           查看当前模式的附加提示词
  /help                             显示本帮助
  q                                 退出
"""


def session_command(text: str, ctx: dict) -> str:
    """chat 多会话命令（/session）。REPL 直接打印返回值。

    用法：/session（列表）| /session new [标题] | /session <编号> | /session
    rename <标题> | /session del <编号>
    操作 ctx["store"] / ctx["session_id"] / ctx["chat_history"]。
    """
    from main import load_chat_session
    parts = text.split()
    store: ChatStore = ctx["store"]
    sub = parts[1].lower() if len(parts) > 1 else "list"

    if sub == "new":
        rest = text.split(None, 2)
        title = rest[2].strip() if len(rest) > 2 else PLACEHOLDER_TITLE
        load_chat_session(ctx, store.create_session(title))
        return f"已创建并切换到新会话：{store.get_title(ctx['session_id'])}"

    if sub == "rename":
        rest = text.split(None, 2)
        if len(rest) < 3 or not rest[2].strip():
            return "用法: /session rename <新标题>"
        store.rename_session(ctx["session_id"], rest[2].strip())
        return f"当前会话已重命名为：{rest[2].strip()}"

    if sub == "del":
        sessions = store.list_sessions()
        if not parts[2:] or not parts[2].isdigit():
            return "用法: /session del <编号>（/session 查看编号）"
        idx = int(parts[2]) - 1
        if not (0 <= idx < len(sessions)):
            return f"编号超出范围（当前 {len(sessions)} 个会话）"
        victim = sessions[idx]
        store.delete_session(victim["id"])
        if victim["id"] == ctx["session_id"]:  # 删的是当前会话 → 换到最近一个
            rest = store.list_sessions()
            if rest:
                load_chat_session(ctx, rest[0]["id"])
                return (f"已删除会话「{victim['title']}」，切换到最近会话"
                        f"「{rest[0]['title']}」（{len(rest)-1} 个会话剩余）")
            load_chat_session(ctx, store.create_session())
            return "已删除最后一个会话，已创建新会话"
        return f"已删除会话「{victim['title']}」"

    if sub.isdigit():
        sessions = store.list_sessions()
        idx = int(sub) - 1
        if not (0 <= idx < len(sessions)):
            return f"编号超出范围（当前 {len(sessions)} 个会话）"
        target = sessions[idx]
        if target["id"] != ctx["session_id"]:
            load_chat_session(ctx, target["id"])
            return f"已切换到会话 {idx + 1}：「{target['title']}」（{len(ctx['chat_history'])} 条消息）"
        return f"当前就在会话 {idx + 1}：「{target['title']}」"

    if sub == "list":
        sessions = store.list_sessions()
        if not sessions:
            return "还没有会话。新建: /session new [标题]"
        lines = []
        for i, s in enumerate(sessions, 1):
            mark = "→" if s["id"] == ctx["session_id"] else " "
            lines.append(f"{mark} {i}. {s['title']}  ({s['updated'][:16]})")
        return ("会话列表：\n" + "\n".join(lines)
                + "\n切换: /session <编号>   新建: /session new [标题]"
                  "   重命名: /session rename <标题>   删除: /session del <编号>")

    return ("用法: /session                查看会话列表\n"
            "     /session new [标题]      新建并切换\n"
            "     /session <编号>          切换到指定会话\n"
            "     /session rename <标题>   重命名当前会话\n"
            "     /session del <编号>      删除会话")



def handle_command(text: str, mode: str, custom_prompts: dict, ctx: dict | None = None) -> str:
    """处理斜杠命令，返回（可能更新后的）模式。

    custom_prompts: 模式名 -> 附加提示词。/prompt 命令直接修改此字典；
    agent 实例的重建由 main 循环检测字典变化后自动进行。
    ctx: 运行时共享状态（profiles/current/model/agents/chat_history），
    /model 热切换通过它完成；传 None 时 /model 不可用。
    """
    from main import MODE_CONFIGS, build_agent, build_model, compact_command, param_command
    parts = text.split()
    cmd = parts[0].lower()
    if cmd == "/resume":
        if ctx is None or mode == "chat":
            print("/resume 需要任务模式中的待处理中断")
        else:
            from agent_turn import run_agent_turn
            from hitl import terminal_review
            try:
                agents = ctx["agents"]
                custom = custom_prompts.get(mode, "")
                if mode not in agents or agents[mode]["model"] != ctx["current"] or agents[mode]["custom"] != custom:
                    agent, config = build_agent(ctx["model"], mode, custom)
                    agents[mode] = {"agent": agent, "config": config, "model": ctx["current"], "custom": custom}
                record = agents[mode]
                answer, _ = run_agent_turn(record["agent"], record["config"], None,
                                           on_answer=lambda delta: None, on_interrupts=terminal_review)
                print(answer)
            except Exception as exc:
                print(f"[恢复失败] {exc}")
    elif cmd == "/compact":
        if ctx is None:
            print("/compact 需要当前会话上下文")
        else:
            try:
                print(compact_command(text, mode, ctx)["text"])
            except Exception as exc:
                print(f"[压缩失败] {exc}")
    elif cmd == "/mode":
        if len(parts) == 1:
            print(f"当前模式: {mode}")
            for name, cfg in MODE_CONFIGS.items():
                mark = "  ← 当前" if name == mode else ""
                print(f"  {name:<9} {cfg['desc']}{mark}")
            print("切换: /mode <名称>")
        elif parts[1] in MODE_CONFIGS:
            if parts[1] != mode:
                print(f"已切换到 {parts[1]} 模式（各模式记忆独立）")
            return parts[1]
        else:
            print(f"未知模式。可用: {'/'.join(MODE_CONFIGS)}")
    elif cmd == "/model":
        if ctx is None:
            print("/model 仅在交互主循环中可用（需要运行时上下文）")
        elif len(parts) == 1:
            cur = ctx["current"]
            print(f"当前模型: {cur} ({ctx['profiles'].get(cur, {}).get('model', '?')})")
            for name, p in ctx["profiles"].items():
                mark = "  ← 当前" if name == cur else ""
                print(f"  {name:<10} {p['model']}{mark}")
            print("切换: /model <档案名>（在 .env 中配置，如 MODEL_NAME_DEEPSEEK=deepseek-chat）")
        elif parts[1] in ctx["profiles"]:
            name = parts[1]
            if name == ctx["current"]:
                print(f"当前已是 {name} ({ctx['profiles'][name]['model']})")
                return mode
            try:
                new_model = build_model(ctx["profiles"][name])
            except ValueError as e:
                print(f"[切换失败] {e}")
                return mode
            old_name = ctx["current"]
            old_model = ctx["profiles"][old_name]["model"]
            ctx["model"] = new_model
            ctx["current"] = name
            note = (
                f"[系统提示] 底层模型已从 {old_model} 切换为 {ctx['profiles'][name]['model']}。"
                "以上历史由前一个模型生成，请无缝衔接当前任务，保持已有结论一致，"
                "不要重复已完成的工作。"
            )
            # agent 模式：交接说明直接写入持久历史（update_state 只改状态，不触发模型调用）
            for rec in ctx["agents"].values():
                try:
                    state = rec["agent"].get_state(rec["config"])
                    if state.values.get("messages"):
                        rec["agent"].update_state(
                            rec["config"], {"messages": [HumanMessage(content=note)]}
                        )
                except Exception:
                    pass
            ctx["agents"].clear()  # 各模式下次使用时用新模型重建；历史在 checkpointer 中不丢失
            if ctx["chat_history"]:  # chat 模式的内存历史同样注入交接说明
                ctx["chat_history"].append(HumanMessage(content=note))
            print(f"已切换模型: {old_name}({old_model}) → {name}({ctx['profiles'][name]['model']})")
            print("对话历史已保留：新模型会读取此前全部进展（含一条交接说明）。")
        else:
            print(
                f"未知模型档案。可用: {'/'.join(ctx['profiles'])}"
                "；先在 .env 中配置 MODEL_NAME_<名字>"
            )
    elif cmd == "/prompt":
        if len(parts) == 1:
            current = custom_prompts.get(mode, "")
            print(f"[{mode}] 附加提示词: {current if current else '（未设置）'}")
            print("设置: /prompt <内容> | 清除: /prompt off")
        elif parts[1].lower() == "off":
            if custom_prompts.pop(mode, None):
                print(f"已清除 {mode} 模式的附加提示词")
            else:
                print(f"{mode} 模式本就没有附加提示词")
        else:
            content = text.split(None, 1)[1].strip()
            custom_prompts[mode] = content
            print(f"已为 {mode} 模式设置附加提示词（对后续回答生效）:\n  {content}")
    elif cmd == "/file":
        # 附件管理：chat 模式把文件内容递给模型；其他模式本就有 read_file 工具，仅提示
        files = ctx.setdefault("attachments", []) if ctx is not None else []
        rest = text.split(None, 1)
        sub = rest[1].strip() if len(rest) > 1 else ""

        if not sub:
            if files:
                print(f"已附加 {len(files)} 个文件：")
                for i, f in enumerate(files, 1):
                    print(f"  {i}. {f}")
                print("移除: /file -<编号>   全部清除: /file clear")
            else:
                print("当前没有附加文件。")
            print("附加: /file <路径> [更多路径…]   （文本/源码/CSV/JSON/PDF/图片）")
            print("清除: /file clear          移除单个: /file -1")
        elif sub.lower() == "clear":
            files.clear()
            print("已清除全部附加文件")
        elif sub.startswith("-") and sub[1:].isdigit():
            idx = int(sub[1:]) - 1
            if 0 <= idx < len(files):
                print(f"已移除: {files.pop(idx)}")
            else:
                print(f"编号超出范围（当前 {len(files)} 个）")
        else:
            added, failed = [], []
            for raw in sub.split():
                path = raw.strip().strip('"').strip("'")
                got = _read_attachment(path, ctx.get("current") if ctx else None)
                if got["ok"]:
                    files.append(got["path"])
                    added.append(got["note"])
                else:
                    failed.append(got["note"])
            for a in added:
                print(f"[已附加] {a}")
            for f in failed:
                print(f"[跳过] {f}")
            if added:
                print(f"提问时会一并发送（共 {len(files)} 个）。清除: /file clear")
                if mode != "chat":
                    print(f"提示：当前是 {mode} 模式，附件只在 chat 模式生效；"
                          f"{mode} 模式可用 read_file 工具直接读文件。")
    elif cmd == "/session":
        if ctx is None or "store" not in ctx:
            print("/session 需要运行时上下文（chat 多会话）")
        else:
            print(session_command(text, ctx))
    elif cmd == "/param":
        if ctx is None or "store" not in ctx:
            print("/param 需要运行时上下文（chat 会话级参数）")
        else:
            print(param_command(text, ctx))
    elif cmd == "/help":
        print(HELP_TEXT)
    else:
        print("未知命令。可用: /mode [模式名]、/model [档案名]、/compact [保留重点]、/prompt [内容]、/help")
    return mode


def _repl(mode: str, ctx: dict) -> None:
    """命令行逐行交互入口（图形界面请运行 workspace.py 或 Rust 原生工作台）。"""
    from main import MODE_CONFIGS, build_agent, handle_command, session_chat_reply
    custom_prompts = ctx["custom_prompts"]
    agents = ctx["agents"]

    print("=== 天文 Agent（REPL 模式）===")
    cur_prof = ctx["profiles"].get(ctx["current"], {})
    print(f"当前模型: {ctx['current']} ({cur_prof.get('model', '?')})")
    print(f"当前模式: {mode} — {MODE_CONFIGS[mode]['desc']}")
    if mode in custom_prompts:
        print(f"附加提示词: {custom_prompts[mode]}")
    print("所有模式:")
    for name, cfg in MODE_CONFIGS.items():
        print(f"  {name:<9} {cfg['desc']}")
    print("输入 /help 查看命令（含 /prompt 自定义提示词），q 退出\n")

    while True:
        question = input(f"[{mode}] 你: ").strip()
        if not question:
            continue
        if question.lower() in {"q", "quit", "exit"}:
            break
        if question.startswith("/"):
            mode = handle_command(question, mode, custom_prompts, ctx)
            continue
        try:
            if mode == "chat":
                reply, _ = session_chat_reply(ctx, question)
                print(f"\n天文Agent: {reply}\n")
                if _artifact_auto_fetch(ctx.get("current")):
                    try:
                        note = artifact_note(fetch_artifacts(reply))
                        if note:
                            print(f"{note}\n")
                    except Exception as e:
                        print(f"[抓取产物出错] {type(e).__name__}: {e}\n")
            else:
                # agent 实例懒创建；附加提示词或模型变化后自动重建（历史保留在同 thread_id）
                current_custom = custom_prompts.get(mode, "")
                if (
                    mode not in agents
                    or agents[mode]["custom"] != current_custom
                    or agents[mode]["model"] != ctx["current"]
                ):
                    agent, config = build_agent(ctx["model"], mode, current_custom)
                    agents[mode] = {
                        "agent": agent,
                        "config": config,
                        "custom": current_custom,
                        "model": ctx["current"],
                    }
                agent = agents[mode]["agent"]
                config = agents[mode]["config"]
                from agent_turn import run_agent_turn
                from hitl import terminal_review
                _ans, _ = run_agent_turn(agent, config, [{"role": "user", "content": question}],
                                         on_answer=lambda delta: None, on_interrupts=terminal_review)
                print(f"\n天文Agent: {_ans}\n")
                if _artifact_auto_fetch(ctx.get("current")):
                    try:
                        _note = artifact_note(fetch_artifacts(str(_ans)))
                        if _note:
                            print(f"{_note}\n")
                    except Exception as e:
                        print(f"[抓取产物出错] {type(e).__name__}: {e}\n")
        except Exception as e:
            print(f"\n[出错] {enrich_error(e, ctx.get('attachments') or [])}\n")

