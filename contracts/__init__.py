"""Shared Pydantic API contracts for Python backend, Rust primary client, and Web fallback."""

from .schemas import (
    CONTRACT_PATH,
    AuditEventRecord,
    HealthResponse,
    ModelProfilePublic,
    PendingInteraction,
    SessionSummary,
    SettingsPublic,
    SshProfilePublic,
    SshTabSummary,
    WorkbenchApiContract,
    build_api_schema,
    export_contract_json,
)

__all__ = [
    "CONTRACT_PATH",
    "AuditEventRecord",
    "HealthResponse",
    "ModelProfilePublic",
    "PendingInteraction",
    "SessionSummary",
    "SettingsPublic",
    "SshProfilePublic",
    "SshTabSummary",
    "WorkbenchApiContract",
    "build_api_schema",
    "export_contract_json",
]
