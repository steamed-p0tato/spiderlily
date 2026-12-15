"""Zero-dependency client for `spiderlily-server` (stdlib only).

Mirrors the CLI ergonomics: :meth:`Client.respond`, :meth:`Client.chat`,
:meth:`Client.deploy` (``.lily`` sent as ``application/octet-stream``,
``.json`` as ``application/json``), :meth:`Client.stats`, plus the
escalation-routing table helpers.
"""

from __future__ import annotations

import json
import urllib.error
import urllib.request
from pathlib import Path
from typing import Any, Optional, Union


class ClientError(Exception):
    """A hosted API call failed. Carries ``status`` (HTTP code, if any)."""

    def __init__(self, message: str, status: Optional[int] = None) -> None:
        super().__init__(message)
        self.status = status


class Client:
    """Thin hosted client for ``spiderlily-server``.

    :param url: Server base URL, e.g. ``"http://127.0.0.1:3000"``.
    :param api_key: Tenant ``sl_live_...`` key (sent as Bearer auth).
    :param timeout: Per-request socket timeout in seconds.
    """

    def __init__(self, url: str, api_key: str, timeout: float = 30.0) -> None:
        self.base_url = url.rstrip("/")
        self.api_key = api_key
        self.timeout = timeout

    # -- internals ------------------------------------------------------
    def _request(
        self,
        method: str,
        path: str,
        body: Optional[Union[dict, bytes]] = None,
        content_type: str = "application/json",
        extra_headers: Optional[dict[str, str]] = None,
    ) -> Any:
        data: Optional[bytes]
        if body is None:
            data = None
        elif isinstance(body, bytes):
            data = body
        else:
            data = json.dumps(body).encode("utf-8")
            content_type = "application/json"
        headers = {"Authorization": f"Bearer {self.api_key}", "Content-Type": content_type}
        if extra_headers:
            headers.update(extra_headers)
        req = urllib.request.Request(self.base_url + path, data=data, headers=headers, method=method)
        try:
            with urllib.request.urlopen(req, timeout=self.timeout) as resp:
                raw = resp.read().decode("utf-8")
        except urllib.error.HTTPError as e:
            detail = e.read().decode("utf-8", "replace")
            raise ClientError(f"{method} {path} -> HTTP {e.code}: {detail}", status=e.code) from e
        except (urllib.error.URLError, TimeoutError, OSError) as e:
            raise ClientError(f"{method} {path} failed: {e}") from e
        try:
            return json.loads(raw) if raw.strip() else {}
        except json.JSONDecodeError as e:
            raise ClientError(f"{method} {path} returned non-JSON: {e}") from e

    # -- rule-engine API -------------------------------------------------
    def respond(
        self,
        text: str,
        session_id: Optional[str] = None,
        threshold: Optional[float] = None,
    ) -> dict[str, Any]:
        """``POST /v1/respond`` — one rule-engine turn."""
        body: dict[str, Any] = {"input": text}
        if session_id is not None:
            body["session_id"] = session_id
        if threshold is not None:
            body["threshold"] = threshold
        return self._request("POST", "/v1/respond", body)

    def chat(self, messages: list[dict[str, Any]], session_id: Optional[str] = None) -> dict[str, Any]:
        """``POST /v1/chat/completions`` — OpenAI-shaped proxy call."""
        body: dict[str, Any] = {"model": "spiderlily", "messages": messages}
        headers = {"X-Session-Id": session_id} if session_id else None
        return self._request("POST", "/v1/chat/completions", body, extra_headers=headers)

    def deploy(self, pack_path: Union[str, Path]) -> dict[str, Any]:
        """``PUT /v1/packs`` — upload a pack byte-for-byte.

        ``.lily`` files are sent as ``application/octet-stream``, ``.json``
        as ``application/json`` (the server sniffs the ``LILY`` magic either
        way); the file is validated locally by extension only — the server
        is the source of truth for pack validity.
        """
        path = Path(pack_path)
        raw = path.read_bytes()
        content_type = "application/octet-stream" if path.suffix.lower() == ".lily" else "application/json"
        return self._request("PUT", "/v1/packs", raw, content_type=content_type)

    def stats(self) -> dict[str, Any]:
        """``GET /v1/stats`` — hits, escalations, hit rate."""
        return self._request("GET", "/v1/stats")

    # -- escalation routing ----------------------------------------------
    def get_routes(self) -> dict[str, Any]:
        """``GET /v1/routes`` — domain routes, default route, legacy upstream."""
        return self._request("GET", "/v1/routes")

    def set_routes(
        self,
        routes: Optional[dict[str, str]] = None,
        default_route: Optional[Optional[str]] = None,
    ) -> dict[str, Any]:
        """``PUT /v1/routes`` — replace the domain table and/or default.

        Absent fields are kept server-side; pass ``default_route=""`` to
        clear the catch-all.
        """
        body: dict[str, Any] = {}
        if routes is not None:
            body["routes"] = routes
        if default_route is not None:
            body["default_route"] = default_route
        return self._request("PUT", "/v1/routes", body)
