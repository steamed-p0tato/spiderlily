/* gen-ui.js — the SpiderLily console: renderer + state machine.
   Timings mirror site/design/machine.json (duplicated here because file://
   pages cannot fetch JSON; when served over HTTP the machine file wins).
   Data: fetch('/v1/demo') when live, else window.UI_PACK_FIXTURE.
   Every transition fires the console_state beacon (silently no-op on file://). */
(function () {
  "use strict";
  const T = { EXIT: 120, STAGGER: 40, SLIDE: 160, SCAN: 120, HOLD: 2500 };
  const TONE = { det: "RULE", model: "MODEL", refuse: "REFUSED" };
  /* layout.js recomposes the DOM after load — never cache elements, resolve at use */
  const $ = id => document.getElementById(id);
  const stage = () => $("gu-stage");
  const input = () => $("gu-input");
  const form = () => $("gu-dock");
  const railBody = () => $("gu-artifact-body");
  const railToggle = () => $("gu-artifact-toggle");
  let ledgerRows = [];
  let meterMs = 0, meterCalls = 0;
  /* anonymous session id: sticks in localStorage, rides every beacon */
  const SID = (() => { try {
    let s = localStorage.getItem("sl_sid");
    if (!s) { s = Math.random().toString(36).slice(2, 10) + Date.now().toString(36); localStorage.setItem("sl_sid", s); }
    return s;
  } catch (_) { return "anon"; } })();

  function beacon(e, meta) {
    try { navigator.sendBeacon("/v1/event", JSON.stringify({ e, t: Date.now(), s: SID, p: location.pathname, meta: meta || {} })); } catch (_) {}
  }
  function setState(word, tone) {
    const w = $("gu-word"); if (!w) return;
    const t = $("gu-word__t"); if (t) t.textContent = word; else w.textContent = word;
    w.className = "gu-strip__word gu-word--" + tone;
    const st = stage(); if (st) st.dataset.state = word;
    beacon("console_state", { to: word });
  }
  function fmtLatency(r) {
    return r.latency_us != null ? (r.latency_us + "µs") : (r.latency_ms + "ms");
  }
  function ledgerPush(r) {
    try {
      const tone = r.tone === "model" ? "model" : r.tone === "refuse" ? "refuse" : "det";
      ledgerRows.push({ text: fmtLatency(r) + " · " + r.id.replace(/^ui\./, ""), tone });
      if (ledgerRows.length > 3) ledgerRows.shift();
      const led = $("gu-ledger") || $("gu-led");
      if (led) led.innerHTML = ledgerRows.map(row =>
        '<span class="gu-led__row gu-led__row--' + row.tone + '">' + row.text + "</span>").join("");
      /* the meter: rule answers bill nothing; model and refusal bill one call */
      if (r.tone === "model" || r.tone === "refuse") { meterMs += (r.latency_ms || 0); meterCalls += 1; }
      const m = $("gu-meter");
      if (m) {
        m.textContent = "billed " + meterMs + "ms · " + meterCalls + " LLM call" + (meterCalls === 1 ? "" : "s");
        m.classList.toggle("gu-meter--hot", meterCalls > 0);
      }
    } catch (e) { window.__gu_err = String(e && e.stack || e); }
  }
  /* ---- component renderer: tree -> DOM (classes from design/components.css) ---- */
  function render(node, slots, index) {
    const el = document.createElement("div");
    el.className = "gu-" + node.t.toLowerCase();
    el.style.setProperty("--i", index || 0);
    const p = node.props || {};
    if (p.title) { const h = document.createElement("div"); h.className = "gu-card__title"; h.textContent = p.title; el.appendChild(h); }
    if (p.meta) { const m = document.createElement("div"); m.className = "gu-card__meta"; m.textContent = p.meta; el.appendChild(m); }
    if (p.badge) el.appendChild(badge(p.badge));
    if (node.t === "StatusBadge") { el.classList.add("gu-badge", "gu-badge--" + (p.tone || "quiet")); el.textContent = p.label; return el; }
    if (node.t === "Input") { el.classList.add("gu-field");
      const l = document.createElement("label"); l.className = "gu-field__label"; l.textContent = p.label; l.htmlFor = "gu-fi";
      const i = document.createElement("input"); i.className = "gu-input"; i.id = "gu-fi"; i.placeholder = p.placeholder || "";
      el.appendChild(l); el.appendChild(i); return el; }
    if (node.t === "Button") { const b = document.createElement("button");
      b.className = "gu-btn" + (p.variant === "ghost" ? " gu-btn--ghost" : "");
      b.textContent = p.label; b.addEventListener("click", () => { b.classList.add("gu-btn--busy"); setTimeout(() => submit(p.action), 600); });
      return b; }
    if (node.t === "Table") { el.classList.remove("gu-card"); const tb = document.createElement("table"); tb.className = "gu-table";
      tb.innerHTML = "<thead><tr>" + p.head.map(h => "<th>" + h + "</th>").join("") + "</tr></thead><tbody>" +
        p.rows.map(r => "<tr>" + r.map((c, i2) => "<td" + (i2 > 0 ? ' class="n"' : "") + ">" + c + "</td>").join("") + "</tr>").join("") + "</tbody>";
      el.appendChild(tb); return el; }
    if (node.t === "Chart") { el.classList.remove("gu-card"); el.classList.add("gu-chart");
      const max = Math.max.apply(null, p.data);
      const svg = '<svg class="gu-chart__svg" viewBox="0 0 300 120" preserveAspectRatio="none">' +
        p.data.map((v, i2) => { const h = (v / max) * 100, x = i2 * 50 + 5;
          return '<rect class="gu-chart__bar" x="' + x + '" y="' + (120 - h) + '" width="36" height="' + h + '" rx="1"></rect>'; }).join("") + "</svg>";
      el.insertAdjacentHTML("beforeend", svg); return el; }
    if (node.t === "Picker") { el.classList.remove("gu-card"); el.classList.add("gu-picker");
      (p.options || []).forEach((o, i2) => { const row = document.createElement("div");
        row.className = "gu-picker__row"; row.setAttribute("role", "radio"); row.setAttribute("aria-checked", i2 === 0 ? "true" : "false");
        row.tabIndex = 0;
        row.innerHTML = '<span class="gu-badge gu-badge--quiet">' + (slots.order_id && i2 === 0 && slots.order_id !== "1234" ? slots.order_id : o.label.split(" ")[0]) + "</span><span>" + o.label.replace(/^\S+\s/, "") + (o.note ? ' <small class="gu-card__meta">— ' + o.note + "</small>" : "") + "</span>";
        row.addEventListener("click", () => { el.querySelectorAll(".gu-picker__row").forEach(r2 => r2.setAttribute("aria-checked", "false")); row.setAttribute("aria-checked", "true"); });
        el.appendChild(row); });
      return el; }
    (node.children || []).forEach((c, i2) => el.appendChild(render(c, slots, i2 + 1)));
    return el;
  }
  function badge(p) { const b = document.createElement("span"); b.className = "gu-badge gu-badge--" + (p.tone || "quiet"); b.textContent = p.label; return b; }
  function showArtifact(tree) { railBody.textContent = JSON.stringify(tree, null, 2); }

  /* ---- the state machine (site/design/machine.json) ---- */
  function resolveFixture(query) {
    const pack = window.UI_PACK_FIXTURE;
    for (const r of pack.rules) if (r.match.test(query)) return r;
    return pack.fallback;
  }
  /* live first: the real engine answers through lily-site; the fixture is the
     offline understudy (file://, or the server not deployed yet) */
  async function resolveLive(query) {
    try {
      const res = await fetch("/v1/demo?q=" + encodeURIComponent(query));
      if (!res.ok) throw new Error(String(res.status));
      const j = await res.json();
      if (j && j.id && j.tone && j.ui) return j;
    } catch (_) {}
    return null;
  }
  function enter(r, query) {
    const slots = typeof r.slots === "function" ? r.slots(query) : (r.slots || {});
    const ui = typeof r.ui === "function" ? r.ui(Object.assign({ query }, slots)) : r.ui;
    const arrive = () => {
      setState(TONE[r.tone], r.tone === "model" ? "model" : r.tone === "refuse" ? "refuse" : "det");
      const st = stage(); if (!st) return;
      const old = st.querySelector(".gu-tree, .gu-empty");
      if (old) { old.style.transition = "opacity " + T.EXIT + "ms ease-out, transform " + T.EXIT + "ms ease-out";
        old.style.opacity = "0"; old.style.transform = "translateY(8px)"; }
      setTimeout(() => {
        const tree = document.createElement("div"); tree.className = "gu-tree";
        tree.appendChild(render(ui.tree, slots, 0));
        if (old) old.replaceWith(tree); else st.appendChild(tree);
        showArtifact(ui.tree);
        ledgerPush(r);
      }, T.EXIT);
    };
    if (r.tone === "model") { setState("MODEL", "model"); setTimeout(arrive, r.latency_ms || 900); }
    else arrive();
  }
  function submit(q) {
    q = (q || "").trim();
    if (!q) return;
    input().value = q; form().dispatchEvent(new Event("submit", { cancelable: true, bubbles: true }));
  }
  /* delegation everywhere: layout.js recomposes the DOM and replaces nodes,
     so listeners live on document, never on the nodes themselves */
  document.addEventListener("submit", e => {
    if (!e.target || e.target.id !== "gu-dock") return;
    e.preventDefault();
    if (e.isTrusted) stopAuto();
    const i = input();
    const q = i.value.trim();
    if (!q || stage().dataset.state === "ROUTING") return;
    if (e.isTrusted) beacon("demo_run", { q });
    setState("ROUTING", "det");
    i.setAttribute("readonly", "readonly");
    setTimeout(() => {
      i.removeAttribute("readonly");
      resolveLive(q).then(r => enter(r || resolveFixture(q), q));
    }, T.SCAN);
  });
  document.addEventListener("click", async e => {
    const cp = e.target.closest("[data-copy]");
    if (cp) {
      const text = cp.dataset.copy;
      try { await navigator.clipboard.writeText(text); }
      catch (_) { const t = document.createElement("textarea"); t.value = text; document.body.appendChild(t); t.select(); document.execCommand("copy"); t.remove(); }
      const prev = cp.textContent; cp.textContent = "copied"; cp.classList.add("is-copied");
      setTimeout(() => { cp.textContent = prev; cp.classList.remove("is-copied"); }, 1400);
      beacon("copy_command", { which: cp.dataset.which || "" });
      return;
    }
    const jump = e.target.closest(".gu-jump");
    if (jump) {
      const c = $("console");
      if (c) c.scrollIntoView({ behavior: "smooth", block: "center" });
      setTimeout(() => submit(jump.dataset.q), 420);
      beacon("demo_jump", { which: jump.dataset.q });
      return;
    }
    const chip = e.target.closest(".gu-chip");
    if (chip) { submit(chip.dataset.q); return; }
    if (e.target.closest("#gu-artifact summary") || e.target.closest("#gu-artifact-toggle")) {
      const d = $("gu-artifact");
      requestAnimationFrame(() => { railToggle().textContent =
        d.hasAttribute("open") ? "hide the artifact" : "show the artifact"; });
    }
  });
  setState("IDLE", "quiet");

  /* ---- attract loop: the console performs for visitors who never click ----
     After 4s idle it ghost-types a scenario, runs it, shows the ledger, resets,
     rotates to the next. Any genuine interaction (trusted submit, pointer or key
     inside the console) stops it for good. Auto-runs fire demo_auto, never demo_run. */
  const AUTO = ["cancel my order 1234", "weather in mumbai", "write me a poem"];
  const sleep = ms => new Promise(r => setTimeout(r, ms));
  let autoI = 0, autoOn = true, autoT = null;
  function stopAuto() { autoOn = false; clearTimeout(autoT); }
  ["pointerdown", "focusin", "keydown"].forEach(ev =>
    document.addEventListener(ev, e => { if (e.target.closest && e.target.closest("#console")) stopAuto(); }, true));
  function scheduleAuto(delay) {
    if (!autoOn) return;
    clearTimeout(autoT);
    autoT = setTimeout(runAuto, delay);
  }
  async function runAuto() {
    if (!autoOn) return;
    const q = AUTO[autoI++ % AUTO.length];
    const i = input(); if (!i) return scheduleAuto(4000);
    if (document.activeElement === i) return scheduleAuto(6000);
    i.setAttribute("readonly", "readonly");
    for (let k = 1; k <= q.length; k++) {
      if (!autoOn) { i.removeAttribute("readonly"); return; }
      i.value = q.slice(0, k);
      await sleep(36);
    }
    i.removeAttribute("readonly");
    beacon("demo_auto", { q });
    form().dispatchEvent(new Event("submit", { cancelable: true, bubbles: true }));
    autoT = setTimeout(() => {
      if (!autoOn) return;
      const st = stage(); if (!st) return;
      st.querySelectorAll(".gu-tree, .gu-empty").forEach(n => n.remove());
      const empty = document.createElement("div");
      empty.className = "gu-empty";
      empty.innerHTML = '<p class="gu-empty__line">Type anything. The panel will rebuild itself.</p>';
      st.appendChild(empty);
      setState("IDLE", "quiet");
      i.value = "";
      scheduleAuto(2400);
    }, 4600);
  }
  scheduleAuto(4000);

  setState("IDLE", "quiet");
  beacon("view", { v: "instrument-1" });

  /* lead capture: the close section's form posts to /v1/leads (lily-site) */
  document.addEventListener("submit", async e => {
    if (!e.target || e.target.id !== "lead-form") return;
    e.preventDefault();
    const fd = new FormData(e.target);
    const btn = e.target.querySelector("button");
    try {
      const res = await fetch("/v1/leads", {
        method: "POST", headers: { "content-type": "application/json" },
        body: JSON.stringify({ email: String(fd.get("email") || ""), source: "close-report" }),
      });
      if (!res.ok) throw new Error(String(res.status));
      beacon("lead", { source: "close-report" });
      if (btn) { btn.textContent = "sent. watch your inbox."; btn.disabled = true; }
    } catch (_) {
      if (btn) btn.textContent = "not deployed yet. run the quickstart.";
    }
  });

  /* ---- the bloom: the lily draws itself when the moment enters the view ---- */
  const bloom = document.querySelector(".mo-lily");
  if (bloom && "IntersectionObserver" in window) {
    new IntersectionObserver(es => es.forEach(en => {
      if (en.isIntersecting) { bloom.classList.add("bloom-on"); beacon("moment_view", { which: "bloom" }); }
    }), { threshold: 0.35 }).observe(bloom);
  }
})();
