"""SpiderLily Python SDK: in-process inference plus a hosted client.

The native core (`spiderlily._spiderlily`, built with PyO3/maturin) runs the
compiled rule engine in-process at microsecond latency. The wrapper layer
here — :class:`CascadeEngine`, :class:`LearningCascade`, and :class:`Client`
— uses only the Python standard library.
"""

from __future__ import annotations

from ._spiderlily import SAFETY_PRIORITY_MIN, Engine, Response, Session, compile, is_lily_bytes, load
from .builder import (
    BuildReport,
    BuilderError,
    LlmError,
    RuleBuilder,
    attach_rules,
    build_and_attach,
    chunk_text,
    extract_text,
)
from .cascade import CascadeEngine, LearningCascade, UpstreamError
from .client import Client, ClientError
from .report import report_for, savings
from .tools import execute, register_all

__version__ = "0.3.0"
__all__ = [
    "SAFETY_PRIORITY_MIN",
    "Engine",
    "Session",
    "Response",
    "CascadeEngine",
    "LearningCascade",
    "Client",
    "UpstreamError",
    "ClientError",
    "load",
    "compile",
    "is_lily_bytes",
    # Layer 2 rule builder
    "RuleBuilder",
    "BuildReport",
    "BuilderError",
    "LlmError",
    "extract_text",
    "chunk_text",
    "attach_rules",
    "build_and_attach",
    # v0.3.0: tool execution + frontdoor reporting
    "execute",
    "register_all",
    "report_for",
    "savings",
    "__version__",
]
