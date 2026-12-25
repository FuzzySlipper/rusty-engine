#!/usr/bin/env python3
"""Refuse a workflow that runs a self-hosted job for pull requests.

The repository is public: a pull request, from a fork too, must never reach
den-oldxps, den-win11 or gpu-lab, the self-hosted runners that build the pair.
A repository variable can name one, so such a workflow may not take its machine
from one.
"""

import sys
from pathlib import Path

import yaml

WORKFLOWS = Path(__file__).resolve().parent.parent / ".github" / "workflows"

refused = []
for path in sorted(WORKFLOWS.glob("*.y*ml")):
    # BaseLoader keeps the key `on` a string instead of YAML 1.1's boolean.
    workflow = yaml.load(path.read_text(encoding="utf-8"), Loader=yaml.BaseLoader)
    events = workflow["on"]
    events = [events] if isinstance(events, str) else list(events)
    if not any(event.startswith("pull_request") for event in events):
        continue
    for name, job in workflow["jobs"].items():
        machine = str(job.get("runs-on", ""))
        if "self-hosted" in machine or "vars." in machine:
            refused.append(f"{path.name}: {name}")

if refused:
    sys.exit(f"self-hosted jobs a pull request would reach: {', '.join(refused)}")
print("no pull request reaches a self-hosted runner")
