# SpiderLily GTM playbook: WebMCP, agent indexing, and full-page conversion
(2026-12-17 — research-backed; sources at bottom)

## Part 1 — WebMCP: what it is, and why it is our channel

### The facts (verified)
1. WebMCP is a proposed W3C web API (Community Group draft, NOT a standard
   yet). It lets a page register JavaScript functions and annotated HTML forms
   as structured TOOLS that AI agents can call directly, instead of an agent
   clicking through the UI guessing at buttons.
2. Google opened a Chrome origin trial June 9, 2026, from Chrome 149. Local
   dev today: chrome://flags/#enable-webmcp-testing. DevTools can inspect tool
   calls. Two test extensions exist (Example Agentic Extension, Model Context
   Tool Inspector). React/Angular/Vue have experimental hooks.
3. The API surface: `document.modelContext.registerTool({ name, description,
   inputSchema, outputSchema?, annotations?, execute })` — JSON-Schema inputs,
   optional typed outputs, `readOnlyHint` / `untrustedContentHint` annotations.
4. The gap that matters: there is NO pre-visit discovery yet — no
   `.well-known/webmcp`, no directory. An agent only learns a site's tools by
   VISITING. Issue #90 proposes a community list of tool-exposing sites.
   Early registrants of such lists get outsized discovery.

### Why this is SpiderLily's home turf
Every agent that visits a WebMCP-enabled site is doing structured tool
dispatch — which is exactly what SpiderLily IS. We can make our own site the
proof:

1. SITE-SIDE (this week): register three tools on the landing page —
   `run_benchmark` (returns the certified numbers as JSON from
   tools/gtm-bench artifacts), `try_frontdoor` (fires a rule against a hosted
   demo endpoint, returns rule_id + latency_us + reply), `estimate_savings`
   (takes their monthly support volume × $0.99/resolution, returns the
   SpiderLily math). Any agent in Chrome visiting our page can then ANSWER
   "is SpiderLily fast?" by calling the tool instead of summarizing our
   marketing copy — the numbers come from the engine itself. That is
   unfakeable marketing.
2. PRODUCT-SIDE (next release): ship `spiderlily-mcp` — the same tier-0
   wrapped as an MCP server (stdio + HTTP transports). Agent builders then
   drop SpiderLily into Claude/Cursor/anything as their tier-0. This converts
   the product from "chatbot front door" to "the routing layer agents use."
3. LISTING-SIDE: publish to the discovery surfaces agents actually read —
   official MCP Registry, Glama (~37k servers), PulseMCP (21k+), Smithery,
   mcp.so. Listing = being in the catalogue agents query. Glama/PulseMCP
   index from GitHub, so a clean repo README with "mcp-server" metadata
   feeds them automatically.
4. WATCH: `.well-known/webmcp` pre-visit discovery and issue #90's directory.
   The day either lands, we register. First movers on agent discovery lists
   inherit the search-engine effect the user described: agents citing and
   calling us becomes the new top-of-funnel.

### Site-side code sketch (paste into site/assets/, wire after deploy)
```js
await document.modelContext.registerTool({
  name: 'run_benchmark',
  description: 'Run SpiderLily\'s certified support-corpus benchmark and return measured numbers.',
  inputSchema: { type: 'object', properties: {} },
  annotations: { readOnlyHint: true },
  execute: async () => (await fetch('/v1/benchmark')).json(),
});
await document.modelContext.registerTool({
  name: 'estimate_savings',
  description: 'Estimate monthly savings from replacing LLM answers on repeated support questions.',
  inputSchema: { type: 'object', properties: {
    questions_per_month: { type: 'number' },
    cost_per_resolution: { type: 'number' } }, required: ['questions_per_month'] },
  execute: async ({ questions_per_month, cost_per_resolution = 0.99 }) => {
    const repeat_share = 0.917; // measured tier-0 answerable share
    const saved = questions_per_month * repeat_share * cost_per_resolution;
    return { repeat_share, saved_usd: Math.round(saved * 100) / 100 };
  },
});
```
Test today with the flag + Model Context Tool Inspector extension.

## Part 2 — Getting indexed by search agents (GEO/AEO)

The operational question (same for Google SEO and AI search): can an agent
that lands on us extract, cite, and route to the right page without
guessing?

1. **llms.txt at root** — a token-efficient markdown map. Google says it
   ignores it; ChatGPT/Claude/Perplexity crawlers and many agents read it.
   Cost: one static file. Draft:
   ```
   # SpiderLily
   > The free tier-0 in front of your support bot. Compiled rules answer
   > repeats (91.7% of a public corpus, 4µs, 0.0 false positives); misses
   > forward to your LLM. Apache-2.0 Rust core.
   ## Docs
   - [Frontdoor quickstart](https://github.com/steamed-p0tato/spiderlily/blob/main/FRONTDOOR.md): 3 commands to serve
   - [Benchmark](URL/benchmark.html): protocol + rerun command
   - [Honest limits](URL/#honest): what escalates and why
   ```
2. **robots.txt: ALLOW the AI crawlers** by name — GPTBot, OAI-SearchBot,
   ChatGPT-User, ClaudeBot, Claude-SearchBot, PerplexityBot, Google-Extended,
   Applebot-Extended, Bytespider (decide), CCBot. A default-blocks-all stance
   makes us invisible to exactly the agents the user wants.
3. **JSON-LD structured data** on the landing page: SoftwareApplication +
   FAQPage (the honest-limits questions) + Dataset (the benchmark corpus).
   Agents cite pages whose claims are machine-parsable.
4. **Numbers as content**: each benchmark claim gets its own anchorable
   section with the rerun command inline — agents quote what they can
   verify. Our "we publish FP 0.0 instead of a promise" line is the most
   quotable sentence on the page; keep it verbatim across repo README, site,
   and posts so citation is consistent.
5. **GitHub is the second search engine for this audience**: repo topics
   (mcp-server, llm, rust, chatbot, rule-engine), README first screen = the
   same hero claim + quickstart, GitHub Discussions open. Glama/PulseMCP
   crawl this.

## Part 3 — 100% page conversion: user story, attention map, CTAs as actions

### The user story (one buyer, one session)
Dev with a support bot bill lands from HN/agent citation → hero terminal
already running (no click needed) → scrolls: stat trio answers "is it real?"
→ quickstart code block: the CTA is the copy button ON the command, not a
button that says "get started" → they paste 3 commands while the page is
still open → the page never needed them to "sign up".

### Attention map (fix list for current page)
1. Hero: terminal auto-types on load (done) — add a live µs counter that
   visibly ticks during the type; motion draws the eye to the proof, not the
   headline.
2. The ONE primary action per screen: hero = "copy quickstart" button that
   literally copies line 1 and shows "pasted ✓"; toll = scroll cue into
   stats; how = copy buttons per command; benchmark = "rerun it" code copy;
   close = GitHub star. Buttons that DO the thing beat buttons that describe
   it ("CTA through actions, not words" — owner's law).
3. Scroll-depth milestones trigger nothing visually (no popups ever) but log
   events (below) — we instrument, we don't interrupt.
4. Exit surface: the honest-limits section is where skeptical devs decide —
   put the repo link + star button INSIDE it, not only in the footer.
5. Mobile: keep terminal first (it IS the demo), buttons thumb-height, no
   nav menu interaction needed to reach the quickstart.

### Conversion instrumentation (build with the deploy, not after)
First-party, cookieless, no third-party script (fits the honest-brand):
1. A 20-line beacon: `navigator.sendBeacon('/v1/event', {e, t, meta})` —
   events: `view`, `scroll_25/50/75/100`, `copy_command` (which one),
   `github_click`, `webmcp_tool_call` (name), `demo_run` (rule_id,
   latency_us), `outbound_docs`.
2. Funnel = view → scroll_50 → copy_command → (later) first API key created.
   The event endpoint writes to the same escalation-log storage the server
   already has; /v1/report grows a funnel view. No PII: no IPs stored, no
   fingerprints — the copy is literally "we track 8 event types and zero
   identities," which is on-brand and quotable.
3. WebMCP tool calls are logged as conversions too: an agent running
   `estimate_savings` on our page is a qualified lead touching the product.

### Copy law for every surface (site, repo, post, agent-tool description)
Digits for numbers; no em-dash-heavy marketing voice (lint stays ≤2); every
claim traceable to a command; the same three numbers everywhere (91.7 / 0.0
/ 4µs) until the next certified run replaces them.

## Sequence
1. Now: beacon events + copy buttons + llms.txt + robots + JSON-LD (all
   static, ships with the Vercel deploy).
2. With deploy: demo endpoint live → `try_frontdoor` tool + origin trial
   token in the page head.
3. Next release: spiderlily-mcp server + registry listings (official
   Registry, Glama, PulseMCP, Smithery, mcp.so).
4. Watch: .well-known/webmcp, issue #90 directory — register day one.

## Sources
- developer.chrome.com/docs/ai/webmcp (+ imperative-api): API surface,
  origin trial Chrome 149, flags, DevTools, extensions (May–Nov 2026)
- github.com/webmachinelearning/webmcp: spec status, no pre-visit discovery,
  issue #90 directory proposal, awesome-webmcp
- apideck.com / blastra.io / openhelm.ai: MCP directory landscape 2026
  (Glama ~37k, PulseMCP 21k+, Smithery, mcp.so, official Registry)
- contentful.com / c-sharpcorner: llms.txt adoption reality (Google ignores,
  AI crawlers vary)
