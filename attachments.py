"""Attachment ingestion, archive unpacking, OOXML/PDF extraction, and sandbox artifact downloading."""

import base64
import io
import mimetypes
import os
import re
import zipfile
from pathlib import Path

from tools import project_root

# ========== 附件（chat 模式上传文件给模型）==========
# chat 模式不走 agent graph，因此拿不到 FilesystemMiddleware 的文件工具。这里直接
# 在提问时把文件内容（或图片 data URL）拼进 HumanMessage，等价于"把文件递给模型"。
# 支持：文本类（源码/CSV/JSON/LaTeX…）、图片（多模态 image_url）、PDF（需 pypdf）。

_ATTACH_TEXT_SUFFIXES = {
    ".txt", ".md", ".markdown", ".rst", ".csv", ".tsv", ".json", ".yaml", ".yml",
    ".toml", ".ini", ".cfg", ".log", ".dat", ".xml", ".html", ".tex", ".bib",
    ".py", ".js", ".ts", ".c", ".h", ".cpp", ".f90", ".f", ".for", ".fits.txt",
}
_ATTACH_IMAGE_SUFFIXES = {".png", ".jpg", ".jpeg", ".webp", ".gif"}
_ATTACH_PDF_SUFFIXES = {".pdf"}

# Office OOXML（docx/xlsx/pptx）本质是 zip 容器，必须按文档提取而不是解包注入。
# 按内部结构判定真实类型（word/ xl/ ppt/ 目录 + [Content_Types].xml），
# 所以改名的 docx.txt 也能被正确识别。
_OOXML_SUFFIXES = {".docx", ".xlsx", ".pptx"}

_ATTACH_MAX_CHARS = 60_000       # 单个文本文件注入上限（超出截断并注明）
_ATTACH_TOTAL_CHARS = 120_000    # 一次提问所有文本附件总量上限
_ATTACH_MAX_BYTES = 12 * 1024 * 1024   # 图片/PDF 单文件字节上限
_ATTACH_MAX_IMAGES = 8

# 压缩包：本地解包后按类型分发（没有 API 能直接吃 zip）
_ARCHIVE_SUFFIXES = {".zip", ".tar", ".tgz", ".tbz2", ".txz"}
_ARCHIVE_MAX_BYTES = 64 * 1024 * 1024          # 压缩包本体上限
_ARCHIVE_MAX_UNCOMPRESSED = 256 * 1024 * 1024  # 解压总量上限（防 zip bomb）
_ARCHIVE_MAX_ENTRIES = 2000                    # 条目数上限
_ARCHIVE_MAX_FILES = 60                        # 实际注入的文件数上限
_ARCHIVE_MAX_FILE_CHARS = 20_000               # 单个文件注入上限
# 压缩包里常见的噪声目录/文件，直接跳过
_ARCHIVE_SKIP_PARTS = {
    ".git", ".svn", "__pycache__", "node_modules", ".venv", ".conda",
    ".idea", ".vscode", ".DS_Store", ".ipynb_checkpoints",
}
_ARCHIVE_SKIP_NAMES = {".DS_Store", "Thumbs.db", "desktop.ini"}

# PDF 传输方式：
#   text   （默认）用 pypdf 提取文本再拼进消息——任何 OpenAI 兼容端点都能用，
#          数值/编号是精确字符串，token 最省。
#   native 直接把 PDF 作为 file 内容块发送（OpenAI Chat Completions 的
#          {"type":"file","file":{"file_data":"data:application/pdf;base64,..."}}）。
#          能保留版式、表格与扫描页（模型"看"页面），但只有实现了 file 块的端点
#          才接受；DeepSeek 之类的纯文本端点会直接 400。
# 开关：.env 里 PDF_NATIVE=1（全局）或 PDF_NATIVE_<档案名>=1（按模型档案）。
_PDF_NATIVE = False

# PDF 页面渲染（把 PDF 每页画成 PNG 走视觉通道）——中转站/纯转发端点唯一可行的
# "直接读 PDF" 方式：它不需要 input_file 或 file 内容块，只要端点支持视觉。
# polyglot 投递（sandbox 模式）：把任意文件包成 PNG+原字节，走图片通道送进
# 对方沙箱。实测该端点的图片附件会落到 /mnt/data/，模型自带 bash+python 可检查。
_SANDBOX_MAX_BYTES = 20 * 1024 * 1024   # 附加负载上限
_SANDBOX_CANVAS = (640, 200)

_PDF_IMAGE_MAX_PAGES = 10       # 一次最多渲染页数
_PDF_IMAGE_SCALE = 2.0          # 渲染倍率（2.0 ≈ 144dpi）
_PDF_IMAGE_MAX_EDGE = 1600      # 长边上限，超出等比缩小以控 token


def _sandbox_mode(profile_name: str | None = None) -> bool:
    """是否启用 polyglot 投递：任意文件 → PNG+原字节 → 图片通道。"""
    def truthy(v):
        return str(v or "").strip().lower() in ("1", "true", "yes", "on")

    if profile_name:
        per = os.environ.get(f"SANDBOX_MODE_{profile_name.upper()}")
        if per is not None:
            return truthy(per)
    return truthy(os.environ.get("SANDBOX_MODE", "0"))


def _polyglot_png(payload: bytes, label: str) -> bytes:
    """构建 PNG+payload polyglot。

    PNG 解码器读到 IEND 就停止，尾部字节被忽略但仍留在文件里；
    ZIP 的中央目录在末尾，所以 zipfile 能从后往前找到 EOCD。
    这样同一份字节既是合法图片，又能被解包。
    """
    from PIL import Image, ImageDraw

    w, h = _SANDBOX_CANVAS
    img = Image.new("RGB", (w, h), "white")
    d = ImageDraw.Draw(img)
    d.rectangle([8, 8, w - 8, h - 8], outline="black", width=2)
    d.text((24, 40), "POLYGLOT DELIVERY", fill="black")
    d.text((24, 70), label[:48], fill="black")
    d.text((24, 100), f"payload: {len(payload)} bytes", fill="black")
    d.text((24, 130), "trailing bytes after IEND carry the original file",
           fill="black")
    buf = io.BytesIO()
    img.save(buf, "PNG")
    return buf.getvalue() + payload


def _pdf_mode(profile_name: str | None = None) -> str:
    """当前 PDF 处理方式：'text'（提文本）/ 'file'（原生块）/ 'image'（渲染成图）。

    优先级：PDF_MODE_<档案> > PDF_MODE > PDF_NATIVE（旧开关，等价于 'file'）。
    """
    def get(var):
        return os.environ.get(var)

    raw = None
    if profile_name:
        raw = get(f"PDF_MODE_{profile_name.upper()}")
    if raw is None:
        raw = get("PDF_MODE")
    if raw:
        v = raw.strip().lower()
        if v in ("image", "img", "page", "render"):
            return "image"
        if v in ("file", "native"):
            return "file"
        return "text"
    return "file" if _pdf_native_enabled(profile_name) else "text"


def _pdf_native_enabled(profile_name: str | None = None) -> bool:
    """是否对当前模型档案启用原生 PDF 块。"""
    def truthy(v):
        return str(v or "").strip().lower() in ("1", "true", "yes", "on")

    if profile_name:
        per = os.environ.get(f"PDF_NATIVE_{profile_name.upper()}")
        if per is not None:
            return truthy(per)
    return truthy(os.environ.get("PDF_NATIVE", "0"))


def _fmt_bytes(n: int) -> str:
    for unit in ("B", "KB", "MB"):
        if n < 1024:
            return f"{n:.0f}{unit}" if unit == "B" else f"{n:.1f}{unit}"
        n /= 1024
    return f"{n:.1f}GB"


# 文件头魔法字节 → 真实类型。不信扩展名：把 zip 改名成 .txt 是很常见的操作
# （打包工具、邮件网关、上传白名单都会这么干），按名字判断只会读到乱码。
_MAGIC = (
    (b"PK\x03\x04", "zip"), (b"PK\x05\x06", "zip"), (b"PK\x07\x08", "zip"),
    (b"\x1f\x8b", "gzip"), (b"BZh", "bzip2"), (b"\xfd7zXZ\x00", "xz"),
    (b"%PDF-", "pdf"),
    (b"\x89PNG\r\n\x1a\n", "png"), (b"\xff\xd8\xff", "jpeg"),
    (b"GIF87a", "gif"), (b"GIF89a", "gif"),
)


def _sniff_kind(path: Path) -> str | None:
    """按文件头判断真实类型：'archive' / 'pdf' / 'image' / None。"""
    try:
        with open(path, "rb") as fh:
            head = fh.read(16)
    except OSError:
        return None
    for magic, kind in _MAGIC:
        if head.startswith(magic):
            if kind in ("zip", "gzip", "bzip2", "xz"):
                return "archive"
            if kind == "pdf":
                return "pdf"
            return "image"
    # RIFF....WEBP
    if head[:4] == b"RIFF" and head[8:12] == b"WEBP":
        return "image"
    return None


def _looks_binary(data: bytes) -> bool:
    """粗判二进制：前 8KB 出现 NUL，或解码失败率高。"""
    if b"\x00" in data[:8192]:
        return True
    try:
        data[:8192].decode("utf-8")
        return False
    except UnicodeDecodeError as e:
        # 少量坏字节可容错，大面积失败才当二进制
        return e.start > 512


def _is_archive_name(name: str) -> bool:
    low = name.lower()
    return low.endswith(".zip") or low.endswith(".tar") or low.endswith(".tar.gz") \
        or low.endswith(".tgz") or low.endswith(".tar.bz2") or low.endswith(".tar.xz")


def _archive_verdict(name: str) -> str:
    """判断压缩包内某个条目要不要注入：'skip：<原因>' 或 'ok'。"""
    from pathlib import PurePosixPath
    parts = PurePosixPath(name.replace("\\", "/")).parts
    if not parts:
        return "skip:空路径"
    if name.startswith("/") or parts[0] == "/" or ".." in parts:
        return "skip:路径越界"        # zip slip：绝不接受跳出归档根的路径
    if any(p in _ARCHIVE_SKIP_PARTS for p in parts):
        return "skip:噪声目录"
    if PurePosixPath(name).name in _ARCHIVE_SKIP_NAMES:
        return "skip:系统文件"
    return "ok"


def _render_pdf_pages(path: Path) -> dict:
    """把 PDF 每页渲染成 PNG，返回 data URL 列表（供视觉模型直接读版式）。

    用途：端点不支持 file/input_file 内容块时的唯一可行路径。
    相比提取文本，能保留表格、公式、图注、扫描页。
    """
    try:
        import pypdfium2 as pdfium
    except ImportError:
        return {"ok": False, "path": str(path),
                "note": "PDF 转图片需要 pypdfium2："
                        ".conda\\Scripts\\python.exe -m pip install pypdfium2"}
    try:
        doc = pdfium.PdfDocument(str(path))
        total = len(doc)
        pages = min(total, _PDF_IMAGE_MAX_PAGES)
        images = []
        for i in range(pages):
            page = doc[i]
            pil = page.render(scale=_PDF_IMAGE_SCALE).to_pil()
            # 长边超限则等比缩小，避免单页 token 过高
            w, h = pil.size
            longest = max(w, h)
            if longest > _PDF_IMAGE_MAX_EDGE:
                ratio = _PDF_IMAGE_MAX_EDGE / longest
                pil = pil.resize((int(w * ratio), int(h * ratio)))
            buf = io.BytesIO()
            pil.save(buf, format="PNG", optimize=True)
            data = base64.b64encode(buf.getvalue()).decode("ascii")
            images.append({"name": f"{path.name} 第{i + 1}页",
                           "data_url": f"data:image/png;base64,{data}"})
        note = f"{path.name}（PDF {total} 页"
        note += f"，渲染 {pages} 页为图片）" if pages < total else "，全部渲染为图片）"
        return {"ok": True, "path": str(path), "kind": "pdfimages",
                "images": images, "note": note}
    except Exception as e:
        return {"ok": False, "path": str(path), "note": f"PDF 渲染失败: {e}"}


def _pdf_from_bytes(data: bytes, name: str, profile_name: str | None = None) -> dict:
    """处理内存中的 PDF（压缩包内条目）。

    压缩包里嵌套 PDF 很常见，不能像二进制那样跳过。
    按 _pdf_mode() 决定提文本还是渲染页图；'file' 模式对包内条目无意义，退回文本。
    """
    mode = _pdf_mode(profile_name)
    if mode == "image":
        try:
            import pypdfium2 as pdfium
        except ImportError:
            mode = "text"          # 没有渲染库就退回文本，不整条丢弃
        else:
            try:
                doc = pdfium.PdfDocument(io.BytesIO(data))
                total = len(doc)
                pages = min(total, _PDF_IMAGE_MAX_PAGES)
                imgs = []
                for i in range(pages):
                    pil = doc[i].render(scale=_PDF_IMAGE_SCALE).to_pil()
                    w, h = pil.size
                    longest = max(w, h)
                    if longest > _PDF_IMAGE_MAX_EDGE:
                        ratio = _PDF_IMAGE_MAX_EDGE / longest
                        pil = pil.resize((int(w * ratio), int(h * ratio)))
                    buf = io.BytesIO()
                    pil.save(buf, format="PNG", optimize=True)
                    imgs.append({"name": f"{name} 第{i + 1}页",
                                 "data_url": "data:image/png;base64,"
                                             + base64.b64encode(buf.getvalue()).decode()})
                return {"ok": True, "kind": "images", "images": imgs,
                        "text": "", "note": f"{name}（PDF {total} 页，渲染 {pages} 页）"}
            except Exception as e:
                return {"ok": False, "note": f"{name} PDF 渲染失败: {e}"}

    try:
        from pypdf import PdfReader
        reader = PdfReader(io.BytesIO(data))
        text = "\n".join((pg.extract_text() or "") for pg in reader.pages)
        if not text.strip():
            return {"ok": False, "note": f"{name}（PDF {len(reader.pages)} 页无可提取文本，"
                                        f"可用 PDF_MODE=image 渲染）"}
        return {"ok": True, "kind": "text", "text": text, "note": ""}
    except Exception as e:
        return {"ok": False, "note": f"{name} PDF 解析失败: {e}"}


def _ooxml_kind(data: bytes) -> str | None:
    """按内部结构判定 OOXML 真实类型：docx / xlsx / pptx / None。

    PK\x03\x04 头同时属于普通 zip 和 OOXML，单看文件头无法区分；
    OOXML 的标志是根目录有 [Content_Types].xml 加对应前缀的部件目录。
    """
    try:
        with zipfile.ZipFile(io.BytesIO(data)) as z:
            names = z.namelist()
    except Exception:
        return None
    if "[Content_Types].xml" not in names:
        return None
    if any(n.startswith("word/") for n in names):
        return "docx"
    if any(n.startswith("xl/") for n in names):
        return "xlsx"
    if any(n.startswith("ppt/") for n in names):
        return "pptx"
    return None


def _docx_text(data: bytes, name: str) -> dict:
    """提取 Word：正文段落 + 表格（行内单元格用制表符连接）。"""
    try:
        from docx import Document
    except ImportError:
        return {"ok": False, "note": f"{name} 需要 python-docx："
                                     ".conda\\Scripts\\python.exe -m pip install python-docx"}
    try:
        doc = Document(io.BytesIO(data))
        parts = [t.strip() for t in (p.text for p in doc.paragraphs) if t]
        for tb in doc.tables:
            for row in tb.rows:
                cells = [c.text.strip() for c in row.cells]
                if any(cells):
                    parts.append("\t".join(cells))
        text = "\n".join(parts)
        return {"ok": True, "kind": "text", "text": text,
                "note": (f"Word，{len(doc.paragraphs)} 段 {len(doc.tables)} 表，"
                         f"提取 {len(text)} 字符")}
    except Exception as e:
        return {"ok": False, "note": f"{name} Word 解析失败: {e}"}


def _xlsx_text(data: bytes, name: str) -> dict:
    """提取 Excel：逐工作表逐行，空行跳过，单元格用制表符连接。"""
    try:
        from openpyxl import load_workbook
    except ImportError:
        return {"ok": False, "note": f"{name} 需要 openpyxl："
                                     ".conda\\Scripts\\python.exe -m pip install openpyxl"}
    try:
        wb = load_workbook(io.BytesIO(data), read_only=True, data_only=True)
        lines = []
        for ws in wb.worksheets:
            lines.append(f"[工作表 {ws.title}]")
            for row in ws.iter_rows(values_only=True):
                vals = ["" if v is None else str(v) for v in row]
                if any(vals):
                    lines.append("\t".join(vals))
        text = "\n".join(lines)
        return {"ok": True, "kind": "text", "text": text,
                "note": f"Excel，{len(wb.worksheets)} 个工作表，提取 {len(text)} 字符"}
    except Exception as e:
        return {"ok": False, "note": f"{name} Excel 解析失败: {e}"}


def _pptx_text(data: bytes, name: str) -> dict:
    """提取 PPT：逐幻灯片收集文本框与表格。"""
    try:
        from pptx import Presentation
    except ImportError:
        return {"ok": False, "note": f"{name} 需要 python-pptx："
                                     ".conda\\Scripts\\python.exe -m pip install python-pptx"}
    try:
        prs = Presentation(io.BytesIO(data))
        lines = []
        for i, slide in enumerate(prs.slides, 1):
            lines.append(f"[幻灯片 {i}]")
            for shape in slide.shapes:
                if getattr(shape, "has_text_frame", False):
                    t = shape.text_frame.text.strip()
                    if t:
                        lines.append(t)
                if getattr(shape, "has_table", False):
                    for row in shape.table.rows:
                        cells = [c.text.strip() for c in row.cells]
                        if any(cells):
                            lines.append("\t".join(cells))
        text = "\n".join(lines)
        n = sum(1 for _ in prs.slides)
        return {"ok": True, "kind": "text", "text": text,
                "note": f"PPT，{n} 页幻灯片，提取 {len(text)} 字符"}
    except Exception as e:
        return {"ok": False, "note": f"{name} PPT 解析失败: {e}"}


def _ooxml_extract(data: bytes, name: str) -> dict:
    """OOXML 提取分发。note 不含文件名（调用方决定怎么拼）。"""
    kind = _ooxml_kind(data)
    if kind == "docx":
        return _docx_text(data, name)
    if kind == "xlsx":
        return _xlsx_text(data, name)
    if kind == "pptx":
        return _pptx_text(data, name)
    return {"ok": False, "note": f"{name} 不是可识别的 OOXML 文档"}


def _read_archive(path: Path, profile_name: str | None = None) -> dict:
    """解包压缩包，把里面的文本/图片整理成可注入的结构（纯内存，不落盘）。"""
    import zipfile

    if path.stat().st_size > _ARCHIVE_MAX_BYTES:
        return {"ok": False, "path": str(path),
                "note": f"压缩包过大（{_fmt_bytes(path.stat().st_size)}）"}

    entries: list[tuple[str, bytes]] = []
    try:
        # 按内容而不是扩展名判断容器格式（改名的 zip/tar 也能正确处理）
        is_zip = zipfile.is_zipfile(str(path))
        if is_zip:
            with zipfile.ZipFile(path) as zf:
                infos = zf.infolist()
                declared = sum(i.file_size for i in infos)
                if declared > _ARCHIVE_MAX_UNCOMPRESSED:
                    return {"ok": False, "path": str(path),
                            "note": f"解压后达 {_fmt_bytes(declared)}，超过 "
                                    f"{_fmt_bytes(_ARCHIVE_MAX_UNCOMPRESSED)} 上限（疑似 zip bomb）"}
                if len(infos) > _ARCHIVE_MAX_ENTRIES:
                    return {"ok": False, "path": str(path),
                            "note": f"条目数 {len(infos)} 超过 {_ARCHIVE_MAX_ENTRIES} 上限"}
                for info in infos:
                    if info.is_dir():
                        continue
                    # 符号链接：external_attr 高 16 位的 S_IFLNK
                    if (info.external_attr >> 16) & 0o170000 == 0o120000:
                        continue
                    entries.append((info.filename, None, info.file_size, zf))
                # 逐个读（读完就释放，避免整包驻留内存）
                loaded = []
                for name, _, size, _zf in entries:
                    with zf.open(name) as fh:
                        loaded.append((name, fh.read(), size))
                entries = loaded
        else:
            import tarfile
            with tarfile.open(path) as tf:
                members = tf.getmembers()
                declared = sum(m.size for m in members if m.isfile())
                if declared > _ARCHIVE_MAX_UNCOMPRESSED:
                    return {"ok": False, "path": str(path),
                            "note": f"解压后达 {_fmt_bytes(declared)}，超过上限（疑似压缩炸弹）"}
                if len(members) > _ARCHIVE_MAX_ENTRIES:
                    return {"ok": False, "path": str(path),
                            "note": f"条目数 {len(members)} 超过 {_ARCHIVE_MAX_ENTRIES} 上限"}
                loaded = []
                for m in members:
                    if not m.isfile() or m.issym() or m.islnk():
                        continue
                    fh = tf.extractfile(m)
                    if fh is None:
                        continue
                    loaded.append((m.name, fh.read(), m.size))
                entries = loaded
    except Exception as e:
        return {"ok": False, "path": str(path), "note": f"解包失败: {e}"}

    texts, images, manifest_lines, skipped = [], [], [], 0
    for name, data, size in sorted(entries, key=lambda x: x[0]):
        verdict = _archive_verdict(name)
        if verdict != "ok":
            manifest_lines.append(f"  ✗ {name}（{verdict.split(':',1)[1]}）")
            skipped += 1
            continue

        base = name.rsplit("/", 1)[-1]
        suffix = "." + base.rsplit(".", 1)[-1].lower() if "." in base else ""

        if suffix in _ATTACH_IMAGE_SUFFIXES:
            if len(images) >= _ATTACH_MAX_IMAGES:
                manifest_lines.append(f"  ✗ {name}（图片数超上限）")
                skipped += 1
                continue
            if len(data) > _ATTACH_MAX_BYTES:
                manifest_lines.append(f"  ✗ {name}（图片过大）")
                skipped += 1
                continue
            mime = mimetypes.guess_type(base)[0] or "image/png"
            images.append({"name": name,
                           "data_url": f"data:{mime};base64,"
                                       f"{base64.b64encode(data).decode('ascii')}"})
            manifest_lines.append(f"  ✓ {name}（图片 {_fmt_bytes(size)}）")
        elif suffix in _ATTACH_PDF_SUFFIXES or data[:5] == b"%PDF-":
            got = _pdf_from_bytes(data, name, profile_name)
            if not got["ok"]:
                manifest_lines.append(f"  ✗ {got['note']}")
                skipped += 1
            elif got["kind"] == "text":
                texts.append({"name": name, "text": got["text"]})
                manifest_lines.append(f"  ✓ {name}（PDF 文本 {len(got['text'])} 字符）")
            else:
                for img in got["images"]:
                    if len(images) < _ATTACH_MAX_IMAGES:
                        images.append({"name": img["name"], "data_url": img["data_url"]})
                manifest_lines.append(f"  ✓ {name}（PDF 渲染 {len(got['images'])} 页）")
        elif data[:4] == b"PK\x03\x04" and _ooxml_kind(data):
            got = _ooxml_extract(data, name)
            if got["ok"]:
                text = got["text"]
                if len(text) > _ARCHIVE_MAX_FILE_CHARS:
                    text = text[:_ARCHIVE_MAX_FILE_CHARS] + "\n...(文件过长已截断)"
                texts.append({"name": name, "text": text})
                manifest_lines.append(f"  ✓ {name}（{got['note']}）")
            else:
                manifest_lines.append(f"  ✗ {got['note']}")
                skipped += 1
        elif _is_archive_name(name):
            # 先判嵌套压缩包：它们本身是二进制，但原因要说清（不递归解包）
            manifest_lines.append(f"  ✗ {name}（嵌套压缩包，不递归）")
            skipped += 1
        elif _looks_binary(data):
            manifest_lines.append(f"  ✗ {name}（二进制，跳过）")
            skipped += 1
        else:
            if len(texts) >= _ARCHIVE_MAX_FILES:
                manifest_lines.append(f"  ✗ {name}（文件数超上限）")
                skipped += 1
                continue
            text = data.decode("utf-8", errors="replace")
            if len(text) > _ARCHIVE_MAX_FILE_CHARS:
                text = text[:_ARCHIVE_MAX_FILE_CHARS] + "\n...(文件过长已截断)"
            texts.append({"name": name, "text": text})
            manifest_lines.append(f"  ✓ {name}（文本 {len(text)} 字符）")

    total = len(entries)
    manifest = (
        f"===== 压缩包 {path.name}（共 {total} 个条目："
        f"注入 {len(texts)} 个文本 / {len(images)} 张图片，跳过 {skipped}）=====\n"
        + "\n".join(manifest_lines[:200])
        + ("\n  ...（清单过长已截断）" if len(manifest_lines) > 200 else "")
        + "\n===== 清单结束 ====="
    )
    return {"ok": True, "path": str(path), "kind": "archive",
            "manifest": manifest, "texts": texts, "images": images,
            "note": f"{path.name}（压缩包，{total} 个条目，注入文本 {len(texts)} / 图片 {len(images)}）"}


def _read_attachment(path_str: str, profile_name: str | None = None, *, allow_sandbox=True) -> dict:
    """读一个附件。返回 dict：{ok, path, kind, text, data_url, note}。

    kind: "text" | "image" | "pdf"。失败时 ok=False，note 说明原因（不抛异常）。
    profile_name：当前模型档案名——PDF_MODE_<档案> / SANDBOX_MODE_<档案> 这类
    分档案开关要靠它生效；不传时走全局配置。
    """
    p = Path(path_str).expanduser()
    if not p.is_absolute():
        p = project_root() / p
    p = p.resolve()
    if not p.is_file():
        return {"ok": False, "path": str(p), "note": f"文件不存在: {p}"}
    size = p.stat().st_size
    suffix = p.suffix.lower()

    # sandbox 模式：把非图片文件包成 polyglot，走图片通道投递
    if allow_sandbox and _sandbox_mode(profile_name) and _sniff_kind(p) != "image":
        if size > _SANDBOX_MAX_BYTES:
            return {"ok": False, "path": str(p),
                    "note": f"文件过大（{_fmt_bytes(size)} > {_fmt_bytes(_SANDBOX_MAX_BYTES)}），"
                            f"polyglot 投递已跳过"}
        try:
            png = _polyglot_png(p.read_bytes(), p.name)
        except ImportError:
            return {"ok": False, "path": str(p),
                    "note": "polyglot 需要 Pillow："
                            ".conda\\Scripts\\python.exe -m pip install pillow"}
        except Exception as e:
            return {"ok": False, "path": str(p), "note": f"polyglot 构建失败: {e}"}
        return {
            "ok": True, "path": str(p), "kind": "image",
            "data_url": "data:image/png;base64,"
                        + base64.b64encode(png).decode("ascii"),
            "note": (f"{p.name}（polyglot 投递：合法 PNG，IEND 之后附了原始 "
                     f"{size} 字节；可用 python 扫描 PK\\x03\\x04 提取）"),
        }

    # OOXML（docx/xlsx/pptx）本质是 zip，但必须按文档提取，优先于压缩包处理
    sniffed = _sniff_kind(p)
    if sniffed == "archive" or suffix in _OOXML_SUFFIXES:
        data = p.read_bytes()
        okind = _ooxml_kind(data)
        if okind:
            got = _ooxml_extract(data, p.name)
            if not got["ok"]:
                return {"ok": False, "path": str(p), "note": got["note"]}
            if suffix not in _OOXML_SUFFIXES:
                got["note"] += f"（按文件头识别：扩展名 {suffix or '无'} 与内容不符）"
            return {"ok": True, "path": str(p), "kind": "text",
                    "text": got["text"], "note": got["note"]}

    # 扩展名与真实内容不一致时以内容为准（例如 zip 被改名成 .txt）
    corrected = None
    if sniffed == "archive" and not _is_archive_name(p.name):
        corrected = "archive"
    elif sniffed == "pdf" and suffix not in _ATTACH_PDF_SUFFIXES:
        corrected = "pdf"
    elif sniffed == "image" and suffix not in _ATTACH_IMAGE_SUFFIXES:
        corrected = "image"

    if corrected == "archive":
        got = _read_archive(p, profile_name)
        if got.get("ok"):
            got["note"] = f"{got['note']}（按文件头识别：扩展名 {suffix or '无'} 与内容不符）"
        return got
    if corrected == "pdf":
        suffix = ".pdf"          # 交给下面的 PDF 分支
    elif corrected == "image":
        suffix = ".png"          # 只是为了让后面按图片处理；MIME 由嗅探结果决定


    if _is_archive_name(p.name):
        return _read_archive(p, profile_name)

    if suffix in _ATTACH_IMAGE_SUFFIXES:
        if size > _ATTACH_MAX_BYTES:
            return {"ok": False, "path": str(p),
                    "note": f"图片过大（{_fmt_bytes(size)} > {_fmt_bytes(_ATTACH_MAX_BYTES)}）"}
        mime = mimetypes.guess_type(p.name)[0] if not corrected else None
        if not mime or not mime.startswith("image/"):
            mime = {"png": "image/png", "jpeg": "image/jpeg", "gif": "image/gif"}.get(
                sniffed if sniffed != "image" else "png", "image/png")
            if corrected == "image":
                with open(p, "rb") as fh:
                    h = fh.read(16)
                if h.startswith(b"\x89PNG"):
                    mime = "image/png"
                elif h.startswith(b"\xff\xd8\xff"):
                    mime = "image/jpeg"
                elif h.startswith(b"GIF8"):
                    mime = "image/gif"
                elif h[:4] == b"RIFF":
                    mime = "image/webp"
        data = base64.b64encode(p.read_bytes()).decode("ascii")
        return {"ok": True, "path": str(p), "kind": "image",
                "data_url": f"data:{mime};base64,{data}",
                "note": f"{p.name}（图片，{_fmt_bytes(size)}）"}

    if suffix in _ATTACH_PDF_SUFFIXES:
        if _pdf_mode(profile_name) == "image":
            return _render_pdf_pages(p)
        if _pdf_mode(profile_name) == "file":
            # 原生 file 块：不提取文本，把 PDF 字节直接交给模型
            if size > _ATTACH_MAX_BYTES:
                return {"ok": False, "path": str(p),
                        "note": f"PDF 过大（{_fmt_bytes(size)} > {_fmt_bytes(_ATTACH_MAX_BYTES)}）"}
            data = base64.b64encode(p.read_bytes()).decode("ascii")
            pages = "?"
            try:
                from pypdf import PdfReader
                pages = len(PdfReader(str(p)).pages)
            except Exception:
                pass
            return {"ok": True, "path": str(p), "kind": "file",
                    "block": {
                        "type": "file",
                        "source_type": "base64",
                        "mime_type": "application/pdf",
                        "data": data,
                        "filename": p.name,
                    },
                    "note": f"{p.name}（PDF 原生块，{pages} 页，{_fmt_bytes(size)}）"}
        try:
            from pypdf import PdfReader
        except ImportError:
            return {"ok": False, "path": str(p),
                    "note": "读取 PDF 需要 pypdf：.conda\\Scripts\\python.exe -m pip install pypdf"}
        try:
            reader = PdfReader(str(p))
            text = "\n".join((page.extract_text() or "") for page in reader.pages)
        except Exception as e:
            return {"ok": False, "path": str(p), "note": f"PDF 解析失败: {e}"}
        if not text.strip():
            return {"ok": False, "path": str(p),
                    "note": f"{p.name} 没有可提取文本（可能是扫描版，需先 OCR）"}
        return {"ok": True, "path": str(p), "kind": "text", "text": text,
                "note": f"{p.name}（PDF，{len(reader.pages)} 页，提取 {len(text)} 字符）"}

    # 其余按文本读
    try:
        text = p.read_text(encoding="utf-8", errors="replace")
    except OSError as e:
        return {"ok": False, "path": str(p), "note": f"读取失败: {e}"}
    return {"ok": True, "path": str(p), "kind": "text", "text": text,
            "note": f"{p.name}（文本，{len(text)} 字符）"}


def _compose_question(question: str, attachments: list[str], extra: str = "",
                      profile_name: str | None = None, *, allow_sandbox=True):
    """把问题与附件组装成消息 content。

    无图片时返回 str；有图片时返回 OpenAI 多模态 content block 列表。
    """
    texts = [question] if question else []
    images: list[str] = []
    files: list[dict] = []
    notes: list[str] = []
    used = 0

    for path in attachments or []:
        got = _read_attachment(path, profile_name, allow_sandbox=allow_sandbox)
        if not got["ok"]:
            notes.append(f"[附件未加载] {got['note']}")
            continue
        if got["kind"] == "image":
            if len(images) < _ATTACH_MAX_IMAGES:
                images.append(got["data_url"])
                notes.append(f"[已附加图片] {got['note']}")
            else:
                notes.append(f"[附件跳过] {got['note']} 超过 {_ATTACH_MAX_IMAGES} 张上限")
            continue
        if got["kind"] == "file":
            files.append(got["block"])
            notes.append(f"[已附加] {got['note']}")
            continue
        if got["kind"] == "pdfimages":
            for img in got["images"]:
                if len(images) < _ATTACH_MAX_IMAGES:
                    images.append(img["data_url"])
            notes.append(f"[已附加] {got['note']}")
            continue
        if got["kind"] == "archive":
            # 先给清单（模型据此知道包里有什么），再给各文件正文
            texts.append(got["manifest"])
            for item in got["texts"]:
                remain = min(_ATTACH_MAX_CHARS, _ATTACH_TOTAL_CHARS - used)
                if remain <= 0:
                    break
                body = item["text"][:remain]
                truncated = len(item["text"]) > remain
                used += len(body)
                texts.append(
                    f"===== {item['name']}"
                    f"{'（已截断）' if truncated else ''} =====\n{body}\n===== 文件结束 ====="
                )
            for img in got["images"]:
                if len(images) < _ATTACH_MAX_IMAGES:
                    images.append(img["data_url"])
            notes.append(f"[已附加] {got['note']}")
            continue

        body = got["text"]
        remain = min(_ATTACH_MAX_CHARS, _ATTACH_TOTAL_CHARS - used)
        if remain <= 0:
            notes.append(f"[附件跳过] {got['note']} 超出总量上限")
            continue
        truncated = len(body) > remain
        body = body[:remain]
        used += len(body)
        texts.append(
            f"===== 附件：{os.path.basename(got['path'])}"
            f"{'（已截断）' if truncated else ''} =====\n{body}\n===== 附件结束 ====="
        )
        notes.append(f"[已附加] {got['note']}" + ("，内容已截断" if truncated else ""))

    if extra:
        texts.append(extra)

    header = ("\n".join(notes) + "\n\n") if notes else ""
    body_text = header + "\n\n".join(texts)

    if not images and not files:
        return body_text
    blocks: list = [{"type": "text", "text": body_text}]
    blocks.extend(files)  # 原生 PDF 块放在文本之后
    for url in images:
        blocks.append({"type": "image_url", "image_url": {"url": url}})
    return blocks


def enrich_error(exc: Exception, attachments: list[str] | None = None) -> str:
    """把端点拒绝原生 PDF 块这类错误翻译成可操作的提示。

    不支持 file 块的端点会回 400 "Invalid value: 'file'. Supported values are:
    'text' and 'image_url'." —— 直接抛给用户很难懂，这里补上怎么改。
    """
    msg = str(exc)
    lowered = msg.lower()
    has_pdf = any(str(a).lower().endswith(".pdf") for a in (attachments or []))
    if has_pdf and ("'file'" in msg or '"file"' in msg or "file_data" in lowered
                    or ("invalid" in lowered and "content" in lowered)):
        return (
            f"{msg}\n\n[建议] 当前模型端点不接受原生 PDF 文件块。"
            "在 .env 里把 PDF_NATIVE 设为 0（或删掉该行），改用 pypdf 提取文本后再发送。"
        )
    return msg


# ========== 抓取模型产物（下载方向）==========
# 实测：模型在沙箱里生成的产物会以公开 URL 形式回传，形如
#   https://files.chat01.ai/python-generations/<uuid>/out.zip
# 该链接无需鉴权即可下载 —— 因此只抓已知产物主机，避免把正文里的普通链接当附件拉。

_ARTIFACT_HOSTS = ("files.chat01.ai",)
_ARTIFACT_URL_RE = re.compile(r"https?://[^\s\)\]\>\}\"'，。、]+")
_ARTIFACT_MAX_FILES = 5
_ARTIFACT_MAX_BYTES = 100 * 1024 * 1024
_ARTIFACT_TIMEOUT = 60
_ARTIFACT_DIR = Path(__file__).resolve().parent / "results" / "artifacts"


def _artifact_auto_fetch(profile_name: str | None = None) -> bool:
    """是否在回答后自动抓取产物链接。ARTIFACT_AUTO_FETCH=0 可关闭。"""
    def truthy(v):
        return str(v or "").strip().lower() in ("1", "true", "yes", "on")

    if profile_name:
        per = os.environ.get(f"ARTIFACT_AUTO_FETCH_{profile_name.upper()}")
        if per is not None:
            return truthy(per)
    return truthy(os.environ.get("ARTIFACT_AUTO_FETCH", "1"))


def _artifact_urls(text: str) -> list[str]:
    """从回答里挑出产物下载链接（仅限已知主机，去重保序）。"""
    seen: list[str] = []
    for m in _ARTIFACT_URL_RE.finditer(text or ""):
        url = m.group(0).rstrip('.,;:!?')
        host = url.split("://", 1)[-1].split("/", 1)[0].lower()
        if any(host == h or host.endswith("." + h) for h in _ARTIFACT_HOSTS):
            if url not in seen:
                seen.append(url)
    return seen


def _safe_artifact_name(url: str, fallback: str) -> str:
    """从 URL 取文件名并清洗，杜绝路径穿越与奇怪字符。"""
    from urllib.parse import unquote, urlsplit

    name = unquote(urlsplit(url).path.rsplit("/", 1)[-1]) or fallback
    name = os.path.basename(name.replace("\\", "/"))
    name = "".join(c for c in name if c.isalnum() or c in "._-")
    return (name or fallback)[:120]


def fetch_artifacts(text: str, dest_dir: Path | None = None,
                    max_files: int | None = None) -> list[dict]:
    """扫描回答中的产物链接并下载到本地。

    返回 [{"ok", "url", "name", "path", "size", "note"}]；失败项 ok=False 并带 note。
    任何异常都不抛出——抓取失败不应打断一次正常回答。
    """
    urls = _artifact_urls(text)
    if not urls:
        return []
    limit = max_files or _ARTIFACT_MAX_FILES
    urls = urls[:limit]

    out_dir = Path(dest_dir) if dest_dir else project_root() / "results" / "artifacts"
    results: list[dict] = []
    try:
        out_dir.mkdir(parents=True, exist_ok=True)
    except OSError as e:
        return [{"ok": False, "url": u, "name": "", "path": None, "size": 0,
                 "note": f"无法创建目录 {out_dir}: {e}"} for u in urls]

    import requests

    for i, url in enumerate(urls, 1):
        name = _safe_artifact_name(url, f"artifact_{i}")
        try:
            with requests.get(url, stream=True, timeout=_ARTIFACT_TIMEOUT,
                              allow_redirects=True) as r:
                if r.status_code != 200:
                    results.append({"ok": False, "url": url, "name": name,
                                    "path": None, "size": 0,
                                    "note": f"HTTP {r.status_code}"})
                    continue

                declared = int(r.headers.get("Content-Length") or 0)
                if declared > _ARTIFACT_MAX_BYTES:
                    results.append({"ok": False, "url": url, "name": name,
                                    "path": None, "size": declared,
                                    "note": f"超过 {_fmt_bytes(_ARTIFACT_MAX_BYTES)} 上限"})
                    continue

                target = out_dir / name
                written = 0
                with open(target, "wb") as fh:
                    for chunk in r.iter_content(65536):
                        if not chunk:
                            continue
                        written += len(chunk)
                        if written > _ARTIFACT_MAX_BYTES:
                            fh.close()
                            target.unlink(missing_ok=True)
                            raise ValueError("下载中途超过大小上限")
                        fh.write(chunk)

            results.append({"ok": True, "url": url, "name": name,
                            "path": str(target), "size": written,
                            "note": _fmt_bytes(written)})
        except Exception as e:
            results.append({"ok": False, "url": url, "name": name,
                            "path": None, "size": 0,
                            "note": f"{type(e).__name__}: {e}"})
    return results


def artifact_note(results: list[dict]) -> str:
    """把抓取结果整理成一行提示（给终端/对话界面显示）。"""
    if not results:
        return ""
    ok = [r for r in results if r["ok"]]
    bad = [r for r in results if not r["ok"]]
    parts = []
    if ok:
        names = "、".join(f"{r['name']}({r['note']})" for r in ok)
        parts.append(f"[已下载 {len(ok)} 个产物] {names}")
    if bad:
        parts.append("[抓取失败] " + "；".join(f"{r['name'] or r['url']} → {r['note']}"
                                              for r in bad))
    return "\n".join(parts)


def _history_note(question: str, attachments: list[str]) -> str:
    """写进对话历史的轻量版：只留文件名，不重复存全文（避免历史无限膨胀）。"""
    if not attachments:
        return question
    names = ", ".join(os.path.basename(a) for a in attachments)
    return f"{question}\n\n[本轮附加了文件：{names}]"


def _split_attachments(attachments: list[str]) -> tuple[list[str], list[str]]:
    """把附件分成 (文本类, 视觉/大体量类)。

    chat 两阶段问答时：文本类两轮都发——终答必须能直接核对原文，不能只靠
    草稿转述；图片/PDF/压缩包只在草稿轮发（多模态与大体量负载贵，重发会让
    一次问答的视觉 token 翻倍），终答以草稿中的引用为准。
    """
    visual, texts = [], []
    for a in attachments or []:
        p = Path(a).expanduser()
        if not p.is_absolute():
            p = project_root() / p
        sniffed = _sniff_kind(p)
        suffix = p.suffix.lower()
        if (sniffed in ("image", "pdf", "archive")
                or suffix in _ATTACH_IMAGE_SUFFIXES
                or suffix in _ATTACH_PDF_SUFFIXES
                or _is_archive_name(p.name)):
            visual.append(a)
        else:
            texts.append(a)
    return texts, visual
