"""Tiered local -> hosted escalation (stdlib only).

:class:`CascadeEngine` wraps a local :class:`~spiderlily.Engine`: hits are
answered in-process, and escalated turns are forwarded to an upstream
``spiderlily-server`` ``/v1/chat/completions`` endpoint — the same shape the
server itself forwards with.
"""

from __future__ import annotations

import json
import time
import urllib.error
import urllib.request
from pathlib import Path
from typing import TYPE_CHECKING, Any, Optional, Union

if TYPE_CHECKING:  # only for type checkers; never imported at runtime
    from ._spiderlily import Engine as Engine, Session as Session


class UpstreamError(Exception):
    """The upstream escalation request failed (transport or bad payload)."""


def _post_chat_completions(
    base_url: str,
    text: str,
    *,
    upstream_key: Optional[str] = None,
    model: str = "spiderlily",
    timeout: float = 30.0,
) -> tuple[str, int]:
    """POST one user turn; return ``(assistant_text, elapsed_us)``."""
    payload = json.dumps({"model": model, "messages": [{"role": "user", "content": text}]}).encode("utf-8")
    req = urllib.request.Request(
        base_url.rstrip("/") + "/v1/chat/completions",
        data=payload,
        headers={"Content-Type": "application/json"},
        method="POST",
    )
    if upstream_key and upstream_key.strip():
        req.add_header("Authorization", f"Bearer {upstream_key.strip()}")
    started = time.perf_counter()
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            body = json.loads(resp.read().decode("utf-8"))
    except urllib.error.HTTPError as e:
        raise UpstreamError(f"upstream returned HTTP {e.code}") from e
    except (urllib.error.URLError, TimeoutError, OSError) as e:
        raise UpstreamError(f"upstream request failed: {e}") from e
    elapsed_us = int((time.perf_counter() - started) * 1_000_000)
    try:
        content = body["choices"][0]["message"]["content"]
    except (KeyError, IndexError, TypeError) as e:
        raise UpstreamError("upstream response has no choices[0].message.content") from e
    if not isinstance(content, str):
        raise UpstreamError("upstream response content is not a string")
    return content, elapsed_us


class CascadeEngine:
    """A local engine with optional upstream LLM escalation.

    On :meth:`respond`, a local hit is returned as-is; an escalated turn is
    forwarded to ``upstream_url`` when configured (otherwise the local
    escalation stands). Returned dicts always carry ``escalated: bool`` and
    ``upstream: bool`` alongside the native
    :meth:`Response.to_dict() <spiderlily.Response.to_dict>` fields.
    """

    def __init__(
        self,
        engine: Engine,
        upstream_url: Optional[str] = None,
        upstream_key: Optional[str] = None,
        model: str = "spiderlily",
        timeout: float = 30.0,
    ) -> None:
        self.engine = engine
        self.upstream_url = upstream_url.strip() if upstream_url and upstream_url.strip() else None
        self.upstream_key = upstream_key
        self.model = model
        self.timeout = timeout

    def respond(
        self,
        text: str,
        session: Optional[Session] = None,
        threshold: Optional[float] = None,
    ) -> dict[str, Any]:
        """Respond to one turn, escalating upstream when configured."""
        res = self.engine.respond(text, session, threshold)
        if not res.escalate or self.upstream_url is None:
            return {**res.to_dict(), "escalated": res.escalate, "upstream": False}
        reply, upstream_us = _post_chat_completions(
            self.upstream_url,
            text,
            upstream_key=self.upstream_key,
            model=self.model,
            timeout=self.timeout,
        )
        return {
            "reply": reply,
            "confidence": res.confidence,
            "rule_id": None,
            "escalate": True,
            "escalated": True,
            "upstream": True,
            "latency_us": res.latency_us + upstream_us,
            "domain": None,
            "is_safety": False,
        }

    @classmethod
    def from_file(
        cls,
        path: Union[str, Path],
        upstream_url: Optional[str] = None,
        upstream_key: Optional[str] = None,
        model: str = "spiderlily",
        timeout: float = 30.0,
    ) -> CascadeEngine:
        """Load a pack (``.lily`` or ``.json``) and wrap it in one call."""
        from ._spiderlily import Engine as _Engine

        return cls(
            _Engine.from_file(str(path)),
            upstream_url=upstream_url,
            upstream_key=upstream_key,
            model=model,
            timeout=timeout,
        )
