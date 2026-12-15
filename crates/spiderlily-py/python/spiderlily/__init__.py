"""SpiderLily Python SDK: in-process inference plus a hosted client.

The native core (`spiderlily._spiderlily`, built with PyO3/maturin) runs the
compiled rule engine in-process at microsecond latency. The wrapper layer
here — :class:`CascadeEngine` and :class:`Client` — uses only the Python
standard library.
"""

from __future__ import annotations

from ._spiderlily import Engine, Response, Session, compile, load
from .cascade import CascadeEngine, UpstreamError
from .client import Client, ClientError

__version__ = "0.1.1"
__all__ = [
    "Engine",
    "Session",
    "Response",
    "CascadeEngine",
    "Client",
    "UpstreamError",
    "ClientError",
    "load",
    "compile",
    "__version__",
]
