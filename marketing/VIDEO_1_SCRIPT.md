# V1 hero video — 60s — full script pack (S1 hand-off)

Viewer: a developer who pays an LLM bill for a support bot and has never heard
of deterministic routing.
What they GET: they can put a free measured tier-0 in front of their bot this
evening with 3 commands — and stop paying the toll on the ~60% of questions
that repeat.

Benefit tags: [measured] = our certified numbers; [shown] = on screen; [third]
= published third-party number.

## Story (one paragraph)
A support bot answers "where is my order" a thousand times a day, and every
answer costs the same toll. Nobody measures how many of those questions are
the same question. We measured: 91.7% of a public corpus is answerable with
eleven rules, zero wrong answers, at 4 millionths of a second. The video puts
that on screen: the same question to a billed bot and to SpiderLily, side by
side, then the honest part — what it refuses — then the three commands.

## Screenplay (narration, owner's voice rules)
All narration lines tagged with the beat and the why-I-care answer. Scene
times are seconds; the storyboard expands 1:1.

- 0–5 HOOK: "Every question your support bot answers, your LLM bill ticks up.
  Even the ones it has answered a thousand times before." — care: this is
  literally their invoice. [third: vendors bill per resolution]
- 5–12 SITUATION: "Nobody counts how many of those questions are the same
  question. We did. On a public corpus of twenty-six thousand real support
  questions." — care: someone finally measured the thing they suspect.
- 12–20 NUMBER: "Ninety-one point seven percent of them are answerable by
  eleven rules. Zero wrong answers. Not small — measured, and you can rerun it
  with one command." [measured] — care: the claim is checkable, not vibes.
- 20–32 SHOCK (the dealt moment): split screen. Left: billed bot answers
  "where is my order" — latency counter 326.98ms, +$0.99. Right: SpiderLily —
  4µs, +$0.00. — care: the same sentence, 80,000x faster, free. [measured][shown]
- 32–40 HONESTY BEAT: "And when it doesn't know, it says so and hands the
  question to your LLM. It refused all forty trap questions we threw at it.
  Zero wrong answers is the whole point." [measured] — care: no AI-hallucination
  embarrassment in front of customers.
- 40–52 HOW (terminal, three commands typed live): "One command puts it in
  front of your current bot. Same API your app already speaks. Hits are free.
  Misses forward. Everything is logged." — care: an evening of work, not a
  migration.
- 52–60 CLOSE: "Your bot keeps the hard questions. The repeats stop costing
  you. SpiderLily. Try it yourself." — care: the exact next step. Final close
  in separated beats: "So try it yourself." [pause] "SpiderLily." "That's it."

## Storyboard (1 row per second — S2 hand-off to ChatGPT)
| s | visual | motion | on-screen text |
|---|---|---|---|
| 0–4 | dark screen, a receipt printing line by line, each line "$0.99" | receipt scroll, red ink | "$0.99 … $0.99 … $0.99" |
| 5–8 | receipt stops; a counter appears counting duplicate lines | collapse of duplicates into one | "the same question?" |
| 9–11 | corpus visualization: 26,872 rows of text raining into a funnel | rain → funnel | "26,872 real support questions" |
| 12–15 | funnel emits 11 rule cards | cards stamp down | "91.7% answered by 11 rules" |
| 16–19 | a green 0.0 badge stamps over a wall of wrong-answer ghosts | stamp, ghosts fade | "false positives: 0.0" |
| 20–23 | split screen builds: left billed bot, right SpiderLily | split wipe | "same question, two engines" |
| 24–27 | left latency counter races to 326.98ms | odometer spin | "326.98 ms — $0.99" |
| 28–31 | right counter snaps to 4µs and stops dead | instant snap, hold | "4 µs — $0.00" |
| 32–35 | a poem prompt slides in, bot raises a hand "pass" | card flip to escalate | "we don't write poems" |
| 36–39 | 40 bait cards fall, all bounce off a shield marked 0.0 | bounce physics | "40/40 escalated · 0 wrong" |
| 40–44 | terminal window opens, three commands type themselves | live typing | "spiderlily-server frontdoor …" |
| 45–48 | the app speaks the same OpenAI shape — a plug adapts | plug-in animation | "same API your app speaks" |
| 49–52 | hit = green tick free; miss = amber arrow forwards, logged | two lanes, pulses | "hits: free · misses: logged" |
| 53–56 | the bill from before, lines burning away to "$0.00" | burn-off | "the repeats stop costing you" |
| 57–60 | wordmark assembles, black, separated beats | letters assemble | "So try it yourself. / SpiderLily. / That's it." |

## Hand-off notes for S2 (ChatGPT, 1–2 fps animatic)
- Palette: near-black ground, receipt white, one red (toll), one green (free).
  No violet. Monospace for numbers, sans for narration captions.
- The 20–32s split is THE moment: nothing else on screen competes with it.
- Keep every number EXACT: 91.7, 0.0, 326.98ms, 4µs, 26,872, 40/40.
- Motion law: nothing random-blinks; the counter snap at 28s must be instant,
  then a 3s hold — the pause is the joke.
