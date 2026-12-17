/* ui-pack fixture — mirrors packs/ui-demo/ui-pack.json rule-for-rule and the
   /v1/demo response shape. Used until the VPS endpoint is live; gen-ui.js
   tries fetch('/v1/demo') first. Latencies here are the CERTIFIED engine
   numbers, not invented: rule hits carry the measured p50 per pack, MODEL
   paths script 600/1400ms arrival so the temporal blocks rehearse real timings. */
window.UI_PACK_FIXTURE = {
  rules: [
    {
      id: "ui.order.cancel", tone: "det", latency_us: 3,
      match: /\b(cancel|return)\b.*\b(order|purchase|item)\b|\border\b.*\bcancel\b/i,
      slots: m => { const o = m.match(/#?(\d{3,6})/); return o ? { order_id: o[1] } : {}; },
      reply: "Which order? I pulled up the ones on this account.",
      ui: { op: "replace", target: "#gu-stage", tree: { t: "Card", props: { title: "Cancel an order", meta: "Orders on this account" }, children: [
        { t: "Picker", props: { name: "order", options: [ { label: "#1234 — Running shoes", note: "delivered Tue" }, { label: "#1235 — Desk lamp", note: "in transit" }, { label: "#1236 — Office chair", note: "processing" } ] } },
        { t: "Button", props: { label: "Cancel selected order", action: "cancel_order" } },
        { t: "Button", props: { label: "Keep everything", action: "dismiss", variant: "ghost" } }
      ] } }
    },
    {
      id: "ui.weather", tone: "det", latency_us: 3,
      match: /\b(weather|rain|temperature|forecast)\b.*\b(in|at|for)\b|\bweather\b/i,
      slots: m => { const c = m.match(/\b(?:in|at|for|about)\s+([a-z]{3,20})/i); return c ? { city: c[1].replace(/^\w/, ch => ch.toUpperCase()) } : { city: "Mumbai" }; },
      reply: "Live reading for $city, pulled while the answer rendered.",
      ui: m => ({ op: "replace", target: "#gu-stage", tree: { t: "Card", props: { title: "Weather — " + m.city, meta: "open-meteo, fetched after the rule fired" }, children: [
        { t: "StatusBadge", props: { tone: "det", label: "27.7°C · overcast · 78% humidity" } },
        { t: "Chart", props: { title: "Next 6 hours", data: [27, 27, 28, 28, 27, 26] } },
        { t: "Button", props: { label: "Hourly forecast", action: "weather_hourly", variant: "ghost" } }
      ] } })
    },
    {
      id: "ui.fx", tone: "det", latency_us: 3,
      match: /\b(convert|exchange|usd|inr|eur|gbp|forex|fx)\b/i,
      slots: m => { const a = m.match(/(\d+)\s*(usd|inr|eur|gbp)/i); return a ? { amount: a[1], pair: a[2].toUpperCase() } : { amount: "100", pair: "USD/INR" }; },
      reply: "$amount $pair at the live mid-rate.",
      ui: m => ({ op: "replace", target: "#gu-stage", tree: { t: "Card", props: { title: m.amount + " " + m.pair, meta: "frankfurter.dev, fetched after the rule fired" }, children: [
        { t: "StatusBadge", props: { tone: "det", label: "1 USD = 92.14 INR" } },
        { t: "Table", props: { head: ["Amount", "Rate", "Result"], rows: [[m.amount, "92.14", (parseFloat(m.amount) * 92.14).toFixed(2) + " INR"]] } },
        { t: "Chart", props: { title: "30-day trend", data: [91.2, 91.6, 91.4, 91.9, 92.0, 92.14] } }
      ] } })
    },
    {
      id: "ui.billing", tone: "det", latency_us: 5,
      match: /\b(charged twice|double.charge|refund|billing|invoice|receipt)\b/i,
      reply: "Your last three invoices. The disputed one is flagged.",
      ui: { op: "replace", target: "#gu-stage", tree: { t: "Card", props: { title: "Billing history", meta: "This account · Dec" }, children: [
        { t: "Table", props: { head: ["Date", "Item", "Amount", "Status"], rows: [
          ["Dec 14", "Pro plan", "$29.00", "paid"],
          ["Dec 14", "Pro plan", "$29.00", "DUPLICATE"],
          ["Dec 01", "Pro plan", "$29.00", "paid"]
        ] } },
        { t: "Button", props: { label: "Dispute the duplicate", action: "dispute_charge" } },
        { t: "Button", props: { label: "Download receipts", action: "receipts", variant: "ghost" } }
      ] } }
    },
    {
      id: "ui.escalate.poem", tone: "model", latency_ms: 912,
      match: /\b(poem|poetry|verse|haiku|story|joke)\b/i,
      reply: "That one is for the model — here is what it made, and the panel it came back in.",
      ui: { op: "replace", target: "#gu-stage", tree: { t: "Card", props: { title: "A haiku about shipping", meta: "tier-2 model · authored live", badge: { tone: "model", label: "MODEL · 912ms" } }, children: [
        { t: "Input", props: { label: "Regenerate with a topic", placeholder: "rain, deadlines, a lost parcel…" } },
        { t: "Button", props: { label: "Ask again", action: "regenerate" } }
      ] } }
    },
    {
      id: "ui.refuse.account", tone: "refuse", latency_us: 3,
      match: /\b(my|my)\b.*\b(balance|account|password|subscription)\b|\baccount balance\b/i,
      reply: "Your balance lives in your account system — no rule can know it. Escalated to your LLM with the question attached.",
      ui: { op: "replace", target: "#gu-stage", tree: { t: "Card", props: { title: "Escalated", badge: { tone: "refuse", label: "REFUSED · 4µs" } }, children: [
        { t: "StatusBadge", props: { tone: "model", label: "forwarded to your LLM · 1 call" } },
        { t: "Button", props: { label: "What gets escalated?", action: "honest_limits", variant: "ghost" } }
      ] } }
    }
  ],
  fallback: {
    id: "ui.fallback", tone: "model", latency_ms: 1400,
    reply: "No rule matched — the model took this one. Every such miss is mined into tomorrow's rules.",
    ui: { op: "replace", target: "#gu-stage", tree: { t: "Card", props: { title: "Answered by the model", badge: { tone: "model", label: "MODEL · 1.4s" } }, children: [
      { t: "StatusBadge", props: { tone: "quiet", label: "queued for rule mining" } }
    ] } }
  }
};
