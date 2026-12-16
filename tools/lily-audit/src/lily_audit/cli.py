import argparse
import json
import sys
from pathlib import Path

from .audit import audit_log, decay_table, render_svg


def main(argv=None) -> int:
    p = argparse.ArgumentParser(prog="lily-audit",
                                description="Your support bill's decay curve under SpiderLily")
    p.add_argument("log", help="escalations.jsonl (JSONL, query/input keys)")
    p.add_argument("--llm-cost", type=float, default=0.99, help="USD per resolution today")
    p.add_argument("--local-cost", type=float, default=0.000002, help="USD per local hit")
    p.add_argument("--months", type=int, default=6)
    p.add_argument("--render", metavar="SVG", help="write the projected decay curve as SVG")
    p.add_argument("--json", action="store_true", dest="as_json")
    a = p.parse_args(argv)

    r = audit_log(Path(a.log), llm_cost=a.llm_cost, local_cost=a.local_cost)
    if a.as_json:
        print(json.dumps(r, indent=2))
    else:
        print(f"escalations:        {r['total_escalations']}")
        print(f"repeatable:         {r['repeatable_escalations']} ({r['repeatable_pct']}%)")
        print(f"monthly saving:     ${r['monthly_saving']:.2f} at ${a.llm_cost}/resolution")
    if a.render:
        rows = decay_table(Path(a.log), llm_cost=a.llm_cost,
                           local_cost=a.local_cost, months=a.months)
        render_svg(rows, Path(a.render))
        print(f"wrote {a.render}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
