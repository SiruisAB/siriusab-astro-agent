"""Canonical API payload schemas shared across backend, Rust desktop UI, and Web fallback."""

from __future__ import annotations

from pathlib import Path
from typing import Any, Literal

from pydantic import BaseModel, Field

from storage_base import atomic_write_json

ROOT = Path(__file__).resolve().parents[1]
CONTRACT_PATH = ROOT / "contracts" / "api_schema.json"


class EngineStatus(BaseModel):
    ready: bool = False
    warming: bool = False
    error: str | None = None


class HealthResponse(BaseModel):
    service: Literal["astro-agent-workbench"] = "astro-agent-workbench"
    protocol: int = 2
    primary_frontend: Literal["rust-native"] = "rust-native"
    fallback_frontend: Literal["web-ui"] = "web-ui"
    workspace: str
    engine: EngineStatus | dict[str, Any] = Field(default_factory=dict)
    capabilities: list[str] = Field(default_factory=list)
    projects: list[dict[str, Any]] = Field(default_factory=list)
    revision: str
    source_revision: str


class SessionSummary(BaseModel):
    id: str
    title: str
    created: str
    updated: str
    archived: bool = False


class PendingInteraction(BaseModel):
    kind: Literal["approval", "clarification"] | str
    tool: str | None = None
    action: str | None = None
    summary: str | None = None
    allowed_decisions: list[str] = Field(default_factory=lambda: ["approve", "edit", "reject"])


class ModelProfilePublic(BaseModel):
    id: str
    label: str
    provider: str
    model: str
    base_url: str | None = None
    api_type: Literal["chat_completions", "responses", "anthropic_messages"] | str = "chat_completions"
    no_key: bool = False
    has_api_key: bool = False
    context_window: int | None = None
    stream_usage: bool | None = None
    reasoning_efforts: list[str] = Field(default_factory=list)


class SettingsPublic(BaseModel):
    version: int = 1
    revision: str
    port: int
    models: list[ModelProfilePublic] = Field(default_factory=list)
    mode_prompts: dict[str, str] = Field(default_factory=dict)
    default_mode_prompts: dict[str, str] = Field(default_factory=dict)
    web_advisor: dict[str, Any] = Field(default_factory=dict)


class SshProfilePublic(BaseModel):
    id: str
    name: str
    host: str
    port: int = 22
    user: str
    auth_type: Literal["agent", "key", "password"] | str = "agent"
    key_path: str = ""
    jump_host_id: str = ""
    has_secret: bool = False


class SshTabSummary(BaseModel):
    tab_id: str
    profile_id: str | None = None
    title: str
    host: str
    port: int
    user: str
    status: str
    error: str | None = None
    pending_host_key: dict[str, Any] | None = None


class AuditEventRecord(BaseModel):
    id: str
    ts: str
    category: Literal["shell", "ssh_terminal", "sftp", "fs", "settings", "skill"] | str
    action: str
    target: str
    outcome: Literal["executed", "approved", "edited", "rejected", "blocked", "error"] | str
    mode: str = ""
    session_id: str = ""
    summary: str = ""
    rollback_hint: str = ""
    metadata: dict[str, Any] = Field(default_factory=dict)


class WorkbenchApiContract(BaseModel):
    """Top-level bundle containing all shared endpoint models."""

    health: HealthResponse
    session: SessionSummary
    pending: PendingInteraction
    settings: SettingsPublic
    ssh_profile: SshProfilePublic
    ssh_tab: SshTabSummary
    audit_event: AuditEventRecord


def build_api_schema() -> dict[str, Any]:
    """Generate a JSON Schema document from the Pydantic API models."""
    schema = WorkbenchApiContract.model_json_schema()
    schema["$id"] = "https://astro-agent.local/contracts/api_schema.json"
    schema["title"] = "Astro Agent Workbench API Contract"
    return schema


def export_contract_json(path: str | Path = CONTRACT_PATH) -> Path:
    """Persist the generated OpenAPI/JSON Schema contract atomically."""
    target = Path(path)
    atomic_write_json(target, build_api_schema())
    return target
