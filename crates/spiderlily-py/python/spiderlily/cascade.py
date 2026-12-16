"""Tiered local -> hosted LLM escalation, with optional live rule learning.

Two objects:

``CascadeEngine`` — a local :class:`~spiderlily.Engine` with an upstream LLM
configured. Hits are answered in-process; escalated turns are forwarded to
the upstream ``/v1/chat/completions`` endpoint. The engine *manages* the
escalation (it's a no-op when the turn is a local hit).

``LearningCascade`` — extends that with "store the escalation as a new
rule." When a turn escalates and the upstream LLM answers it, a deterministic
rule is minted from that exchange and appended to the in-memory pack (via
:class:`_spiderlily.Engine` re-compile), so the *next* time a similar question
arrives the bot answers it locally instead of escalating again. The bot
learns live, not just offline.
"""

from __future__ import annotations

import json
import re
import time
import urllib.error
import urllib.request
from pathlib import Path
from typing import TYPE_CHECKING, Any, Callable, Optional, Union

if TYPE_CHECKING:  # only for type checkers; never imported at runtime
    from ._spiderlily import Engine as Engine, Session as Session

_TOKEN = re.compile(r"[a-z0-9]+")


def _tokens(text: str) -> list[str]:
    """Lowercased alphanumeric tokens (mirrors the core normalizer's spirit)."""
    return _TOKEN.findall(text.lower())


def _keyword_list(tokens: list[str], cap: int = 8) -> list[str]:
    """Most-frequent distinct tokens, kept in first-appearance order."""
    seen: dict[str, int] = {}
    for t in tokens:
        seen[t] = seen.get(t, 0) + 1
    return sorted(seen, key=lambda k: (-seen[k], k))[:cap]


def _slug(text: str) -> str:
    """A short, safe rule-id slug: first few meaningful lowercase words."""
    words = [w for w in _TOKEN.findall(text.lower()) if len(w) > 2]
    return "-".join(words[:3]) or "learned"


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


class UpstreamError(Exception):
    """The upstream escalation request failed (transport or bad payload)."""


class CascadeEngine:
    """A local engine with optional upstream LLM escalation.

    On :meth:`respond`, a local hit is returned as-is; an escalated turn is
    forwarded to ``upstream_url`` when configured (otherwise the local
    escalation stands). Returned dicts always carry ``escalated: bool`` and
    ``upstream: bool`` alongside the native
    :meth:`Response.to_dict() <spiderlily.Response.to_dict>` fields.

    Tool calls: a local rule with ``tool_call`` returns ``tool_call`` in the
    result dict. Register a local Python callable with :meth:`register_tool`
    to execute it in-process; the return value is exposed as ``tool_result``.
    Unregistered tool calls are returned untouched for the caller to handle.
    """

    def __init__(
        self,
        engine: "Engine",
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
        self._tools: dict[str, Callable[..., Any]] = {}

    def register_tool(self, name: str, fn: Callable[..., Any]) -> None:
        """Register a local Python callable for deterministic tool calls.

        When a winning local rule emits ``tool_call`` with this ``name``,
        :meth:`respond` invokes ``fn(**arguments)`` in-process and exposes
        the return value as ``tool_result`` on the returned dict. Unregistered
        tool calls are returned untouched.
        """
        if not isinstance(name, str) or not name:
            raise ValueError("tool name must be a non-empty string")
        if not callable(fn):
            raise TypeError("tool must be callable")
        self._tools[name] = fn

    def _apply_tool(self, res: Any, out: dict[str, Any]) -> dict[str, Any]:
        """Execute a registered tool when a local result carries tool_call."""
        tc = getattr(res, "tool_call", None)
        if tc is not None:
            out.setdefault("tool_call", tc)
            fn = self._tools.get(tc.get("name"))
            if fn is not None:
                args = dict(tc.get("arguments") or {})
                out["tool_result"] = fn(**args)
        return out

    def respond(
        self,
        text: str,
        session: Optional["Session"] = None,
        threshold: Optional[float] = None,
    ) -> dict[str, Any]:
        """Respond to one turn, escalating upstream when configured."""
        res = self.engine.respond(text, session, threshold)
        if not res.escalate or self.upstream_url is None:
            out = {**res.to_dict(), "escalated": res.escalate, "upstream": False}
            return self._apply_tool(res, out)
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


class LearningCascade(CascadeEngine):
    """``CascadeEngine`` that stores each escalated answer as a new rule.

    The engine manages escalation to the LLM; when a turn escalates and the
    upstream answers it, a deterministic rule is derived from the question
    and appended to the in-memory pack, then the pack is re-compiled.
    Subsequent similar questions are therefore answered *locally* and the
    escalation rate drops over time.

    Derived rule shape (all stdlib, no LLM involved in the mint):

    * ``id``       ``learned.<slug>`` — unique, regenerated on collision
    * ``domain``   ``learned``
    * ``triggers`` keywords = the question's tokens; phrases = the whole
      normalized question (exact-match phrase via the aho-corasick path)
    * ``responses`` the upstream LLM answer (verbatim)
    * ``topic``    ``learned``
    * ``priority`` 0

    ``max_learned`` caps the number of rules minted in this process
    (default 200) so a runaway upstream can't bloat the pack.
    """

    def __init__(
        self,
        engine: "Engine",
        upstream_url: Optional[str] = None,
        upstream_key: Optional[str] = None,
        model: str = "spiderlily",
        timeout: float = 30.0,
        *,
        learn: bool = True,
        max_learned: int = 200,
        confidence_weight: float = 0.9,
        shadow: bool = False,
    ) -> None:
        super().__init__(engine, upstream_url, upstream_key, model, timeout)
        self.learn = learn
        self.max_learned = max_learned
        self.confidence_weight = confidence_weight
        self.shadow = shadow
        # Efficacy gate: with shadow=True minted rules park here and are only
        # served after promote(min_agree) proves them on repeated live traffic.
        self._shadow: dict[str, dict] = {}
        self._pack_json: Optional[str] = None
        self._learned_rule_ids: list[str] = []
        self.learned_count = 0

    # -- rule minting -----------------------------------------------------
    def _make_rule(self, question: str, answer: str, rule_id: str) -> dict:
        """A strict, near-exact learned rule.

        Trigger is the whole normalized question as a *phrase* (aho-corasick
        multi-word match) — no bare keywords — so a learned rule does not
        swallow unrelated questions that merely share a word. Exact repeats
        hit locally; genuinely new questions keep escalating.
        """
        qtokens = _tokens(question)
        qphrase = " ".join(qtokens)
        return {
            "id": rule_id,
            "domain": "learned",
            "priority": 0,
            "topic": "learned",
            "triggers": {
                "phrases": [qphrase] if qphrase else [],
            },
            "responses": [answer],
            "confidence_weight": self.confidence_weight,
        }

    def _free_rule_id(self, question: str) -> str:
        from ._spiderlily import Engine as _Engine  # local import keeps module lean

        base = "learned." + _slug(question)
        existing = {r["id"] for r in json.loads(self._pack_json)["rules"]} if self._pack_json else set()
        rule_id = base
        n = 2
        while rule_id in existing:
            rule_id = f"{base}-{n}"
            n += 1
        return rule_id

    def _recompile_with(self, question: str, answer: str) -> None:
        from ._spiderlily import Engine as _Engine

        pack = json.loads(self._pack_json)
        rule_id = self._free_rule_id(question)
        pack["rules"].append(self._make_rule(question, answer, rule_id))
        self._pack_json = json.dumps(pack)
        self._learned_rule_ids.append(rule_id)
        self.learned_count += 1
        # A learned rule is only *served* once it is proven: in shadow mode
        # it stays parked (this method is reached via promote(), which is
        # the only path that moves a rule into the served engine), in eager
        # mode it recompiles into the served engine immediately.
        if not self.shadow:
            self._pack_json_served = self._pack_json
            self.engine = _Engine.from_json(self._pack_json_served)

    # -- shadow mode (the efficacy gate) ----------------------------------
    def _shadow_observe(self, question: str, reply: str) -> None:
        """Park the escalation in the shadow table and score the repeat."""
        qtokens = _tokens(question)
        qphrase = " ".join(qtokens)
        if not qphrase:
            return
        entry = self._shadow.setdefault(
            qphrase, {"question": question, "answer": reply, "hits": 0, "agree": 0})
        entry["hits"] += 1
        if entry["answer"] == reply:
            entry["agree"] += 1

    def shadow_stats(self) -> list[dict]:
        """The shadow table: parked questions with their hit/agreement counts."""
        return [dict(v, phrase=k) for k, v in self._shadow.items()]

    def promote(self, min_agree: int = 2) -> int:
        """Promote proven shadow rules into the served pack.

        A rule is proven when the same question re-escalated ``min_agree``
        times and the upstream gave the same answer every time. Returns the
        number of rules promoted. This is the ONLY path from the shadow
        table into the served pack.
        """
        from ._spiderlily import Engine as _Engine
        promoted = 0
        for k, v in list(self._shadow.items()):
            if v["agree"] < min_agree:
                continue
            if "rule" in v:
                # Parked shadow-tagged tool rule from load_pack: move it
                # into the served pack without a mint round-trip.
                self._shadow.pop(k)
                pack = json.loads(self._pack_json)
                if v["rule"]["id"] not in {r["id"] for r in pack["rules"]}:
                    pack["rules"].append(v["rule"])
                self._pack_json = json.dumps(pack)
                served = json.loads(self._pack_json_served or self._pack_json)
                served["rules"] = [r for r in served.get("rules", [])
                                   if r.get("id") != v["rule"]["id"]]
                served["rules"].append(v["rule"])
                self._pack_json_served = json.dumps(
                    {"version": served.get("version", 1), "rules": served["rules"]})
                self.engine = _Engine.from_json(self._pack_json_served)
                self._learned_rule_ids.append(v["rule"]["id"])
                self.learned_count += 1
                promoted += 1
            elif self.learned_count < self.max_learned:
                # Live-observed rule: mint it, then promote it into the
                # served engine (the shadow gate is passed at this point).
                self._shadow.pop(k)
                self._recompile_with(v["question"], v["answer"])
                # _recompile_with leaves the rule out of the served engine
                # in shadow mode; add it now that it is proven.
                pack = json.loads(self._pack_json)
                served = json.loads(self._pack_json_served or self._pack_json)
                new_rule = pack["rules"][-1]
                if new_rule["id"] not in {r["id"] for r in served.get("rules", [])}:
                    served["rules"].append(new_rule)
                self._pack_json_served = json.dumps(served)
                self.engine = _Engine.from_json(self._pack_json_served)
                promoted += 1
        return promoted

    # -- respond with live learning ---------------------------------------
    def respond(
        self,
        text: str,
        session: Optional["Session"] = None,
        threshold: Optional[float] = None,
    ) -> dict[str, Any]:
        res = self.engine.respond(text, session, threshold)
        # No upstream, or learning disabled -> plain CascadeEngine behavior.
        if not res.escalate or self.upstream_url is None:
            out = {**res.to_dict(), "escalated": res.escalate, "upstream": False, "learned": False}
            return self._apply_tool(res, out)
        if not self.learn:
            # Forward to the LLM but do not store the answer as a rule.
            try:
                reply, upstream_us = _post_chat_completions(
                    self.upstream_url, text, upstream_key=self.upstream_key,
                    model=self.model, timeout=self.timeout,
                )
            except UpstreamError:
                out = {**res.to_dict(), "escalated": True, "upstream": False, "learned": False}
                return out
            return {
                "reply": reply, "confidence": res.confidence, "rule_id": None,
                "escalate": True, "escalated": True, "upstream": True, "learned": False,
                "latency_us": res.latency_us + upstream_us,
                "domain": None, "is_safety": False,
            }

        # Engine manages the escalation: ask the upstream LLM.
        try:
            reply, upstream_us = _post_chat_completions(
                self.upstream_url,
                text,
                upstream_key=self.upstream_key,
                model=self.model,
                timeout=self.timeout,
            )
        except UpstreamError:
            # Upstream down: keep the local escalation, mint nothing.
            out = {**res.to_dict(), "escalated": True, "upstream": False, "learned": False}
            return out

        # Store the escalation as a new rule (if budget remains). With
        # shadow=True the rule parks in the shadow table instead: it is
        # never served until promote() proves it on repeated live traffic.
        learned = False
        if self.shadow:
            self._shadow_observe(text, reply)
        elif self.learned_count < self.max_learned and self._pack_json is not None:
            try:
                self._recompile_with(text, reply)
                learned = True
            except (ValueError, json.JSONDecodeError):
                learned = False

        return {
            "reply": reply,
            "confidence": res.confidence,
            "rule_id": None,
            "escalate": True,
            "escalated": True,
            "upstream": True,
            "learned": learned,
            "latency_us": res.latency_us + upstream_us,
            "domain": "learned" if learned else None,
            "is_safety": False,
        }

    # -- lifecycle --------------------------------------------------------
    def load_pack(self, pack: Union[str, dict, "Engine"]) -> None:
        """Seed the learnable pack. Accepts a JSON string, a dict, or Engine.

        When shadow=True, rules carrying ``tool_call.shadow: true`` are parked
        in the shadow table (never served by the live engine) until
        ``promote(min_agree)`` proves them; the served engine is rebuilt
        without those rules so a shadow tool rule cannot fire locally.
        """
        from ._spiderlily import Engine as _Engine

        if isinstance(pack, dict):
            pack_text = json.dumps(pack)
        elif isinstance(pack, str):
            pack_text = pack
        else:
            # Reconstruct a JSON pack from a compiled engine.
            rules = [
                {"id": r["id"], "domain": r["domain"]} for r in pack.rules_summary()
            ]
            pack_text = json.dumps({"version": 1, "rules": rules})

        if self.shadow:
            self._pack_json = pack_text
            data = json.loads(pack_text)
            full_rules = data.get("rules", [])
            # Split: shadow-tagged tool rules park; everything else serves.
            served_rules = [
                r for r in full_rules
                if not (isinstance(r.get("tool_call"), dict) and r["tool_call"].get("shadow"))
            ]
            shadow_rules = [
                r for r in full_rules
                if isinstance(r.get("tool_call"), dict) and r["tool_call"].get("shadow")
            ]
            for r in shadow_rules:
                tc = r["tool_call"]
                phrase = " ".join(_tokens(tc.get("required_slots") and " ".join(tc["required_slots"]) or r.get("id", "")))
                # Key the shadow entry by the rule's trigger phrase if present,
                # else by id — matches how _shadow_observe keys new questions.
                key = (tc.get("phrase") or r.get("id", ""))
                self._shadow.setdefault(key, {
                    "question": key,
                    "answer": tc.get("missing_slot_reply") or "",
                    "hits": 0,
                    "agree": 0,
                    "rule": r,
                })
            served_pack = {"version": data.get("version", 1), "rules": served_rules}
            self._pack_json_served = json.dumps(served_pack)
            self.engine = _Engine.from_json(self._pack_json_served)
            self._shadow_parked_rules = shadow_rules
        else:
            self._pack_json = pack_text
            self.engine = _Engine.from_json(self._pack_json)
            self._pack_json_served = pack_text
            self._shadow_parked_rules = []
        self.learned_count = 0
        self._learned_rule_ids = []

    @classmethod
    def from_file(
        cls,
        path: Union[str, Path],
        upstream_url: Optional[str] = None,
        upstream_key: Optional[str] = None,
        model: str = "spiderlily",
        timeout: float = 30.0,
        *,
        learn: bool = True,
        max_learned: int = 200,
    ) -> LearningCascade:
        """Load a JSON pack (or `.lily`) and wrap it for live learning."""
        from ._spiderlily import Engine as _Engine
        from spiderlily import is_lily_bytes

        if is_lily_bytes(Path(path).read_bytes()):
            raise ValueError(
                "LearningCascade needs a JSON pack (rules must be editable); use .json"
            )
        engine = _Engine.from_file(str(path))
        self = cls(
            engine,
            upstream_url=upstream_url,
            upstream_key=upstream_key,
            model=model,
            timeout=timeout,
            learn=learn,
            max_learned=max_learned,
        )
        self.load_pack(Path(path).read_text())
        return self

    def to_pack(self) -> dict:
        """The current (learned) pack as a plain dict.

        ``_pack_json`` is always the full pack (served + learned + promoted
        shadow rules), so this is the source of truth for export / redeploy.
        ``_pack_json_served`` is only the *live engine's* view.
        """
        return json.loads(self._pack_json or json.dumps({"version": 1, "rules": []}))

    def learned_rules(self) -> list[dict]:
        """The rules minted by this cascade, in mint order."""
        pack = self.to_pack()
        return [r for r in pack["rules"] if r["id"] in self._learned_rule_ids]

    def export_lily(self, path: Union[str, Path]) -> None:
        """Compile the learned pack to a ``.lily`` file for redeploy."""
        from ._spiderlily import Engine as _Engine

        tmp = Path(path).with_suffix(".json") if str(path).endswith(".lily") else Path(path)
        tmp.write_text(self._pack_json or "")
        _Engine = _Engine
        _Engine.from_file(str(tmp)).save_lily(str(path))
