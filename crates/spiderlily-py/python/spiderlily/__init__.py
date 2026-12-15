"""SpiderLily Python SDK: in-process inference plus a hosted client.

The native core (`spiderlily._spiderlily`, built with PyO3/maturin) runs the
compiled rule engine in-process at microsecond latency. The wrapper layer
here — :class:`CascadeEngine`, :class:`LearningCascade`, and :class:`Client`
— uses only the Python standard library.
"""

from __future__ import annotations

from ._spiderlily import SAFETY_PRIORITY_MIN, Engine, Response, Session, compile, is_lily_bytes, load
from .cascade import CascadeEngine, LearningCascade, UpstreamError
from .client import Client, ClientError

__version__ = "0.1.1"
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
    "__version__",
]
