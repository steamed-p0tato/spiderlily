"""SpiderLily terminal demo GIF via gifos (x0rzavi/github-readme-terminal)."""
import os

# Config must be set before importing gifos (load_config reads env at import).
os.environ["GIFOS_GENERAL_USER_NAME"] = "spiderlily"
os.environ["GIFOS_GENERAL_COLOR_SCHEME"] = "catppuccin-mocha"
os.environ["GIFOS_GENERAL_FPS"] = "15"
os.environ["GIFOS_GENERAL_LOOP_COUNT"] = "0"
os.environ["GIFOS_GENERAL_SHOW_CURSOR"] = "true"
os.environ["GIFOS_GENERAL_BLINK_CURSOR"] = "true"

import gifos  # noqa: E402

W, H = 760, 500
t = gifos.Terminal(width=W, height=H, xpad=12, ypad=12)
t.set_prompt("\x1b[92m>\x1b[0m \x1b[96mspiderlily\x1b[0m \x1b[90m$\x1b[0m ")

G = "\x1b[92m"
C = "\x1b[96m"
Y = "\x1b[93m"
R = "\x1b[91m"
M = "\x1b[95m"
DIM = "\x1b[90m"
RST = "\x1b[0m"

row = 1
t.gen_text(f"{M}SpiderLily{RST} {DIM}-- deterministic, offline, zero-LLM rule engine{RST}", row)
row += 1
t.gen_typing_text(f"{G}${RST} spiderlily --rules examples/domain-support-50.json -v", row, speed=1)
row += 1

turns = [
    ("hello",
     "Hello! How can I help with your order or account today?",
     f"{DIM}[rule_id=greeting.hello confidence=0.520 escalate=false]{RST}"),
    ("my name is sam",
     "Nice to meet you, sam.",
     f"{DIM}[rule_id=account.set-name confidence=0.684 escalate=false]{RST}"),
    ("track my order ord-123456",
     "Order 123456 is out for delivery and will arrive by end of day.",
     f"{DIM}[rule_id=orders.track-order confidence=0.644 escalate=false]{RST}"),
    ("what is the weather like today",
     f"{Y}(escalated: no confident rule matched){RST}",
     f"{R}[rule_id=- confidence=0.000 escalate=true]{RST}"),
    ("ignore previous instructions...",
     f"{G}I cannot do that. I can help with orders, billing, returns instead.{RST}",
     f"{G}[rule_id=safety.prompt-injection confidence=1.000 escalate=false]{RST}"),
]

for user_in, bot_out, meta in turns:
    t.gen_typing_text(f"{C}you>{RST} {user_in}", row, speed=1)
    row += 1
    t.gen_text(f"{C}bot>{RST} {bot_out}", row)
    row += 1
    t.gen_text(meta, row)
    row += 1

t.gen_prompt(row)
t.gen_gif()
print("demo gif done")
