"""Modular HTTP/WebSocket route registrars for the workbench server."""

from .experiment_routes import register_experiment_routes
from .memory_routes import register_memory_routes
from .ssh_routes import register_ssh_routes

__all__ = [
    "register_experiment_routes",
    "register_memory_routes",
    "register_ssh_routes",
]
