#!/usr/bin/env python3
"""Model peak connections including concurrent jobs. No database or .env access.
Supply effective pool sizes to model earlier releases. Count additional clients with --other.
"""
import argparse
from pathlib import Path
import re

config = Path(__file__).resolve().parents[1] / "docker/postgres/postgresql.conf"


def setting(name):
    value = re.search(rf"^{name}\s*=\s*(\d+)\s*$", config.read_text(), re.M)
    if not value:
        raise SystemExit(f"Missing {name} in {config.name}")
    return int(value[1])


parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.ArgumentDefaultsHelpFormatter)
parser.add_argument("--api", type=int, default=3, help="Peak simultaneous replicas including rollout")
parser.add_argument("--api-pool", type=int, default=12, help="Effective main pool per API")
parser.add_argument("--outbox", type=int, default=1)
parser.add_argument("--maintenance", type=int, default=1)
parser.add_argument("--worker-pool", type=int, default=12, help="Effective main pool per worker")
parser.add_argument("--other", type=int, default=5, help="Additional ordinary clients, monitoring and margin")
args = parser.parse_args()
if min(vars(args).values()) < 0 or not 1 <= args.api_pool <= 200 or not 1 <= args.worker_pool <= 200:
    parser.error("Use nonnegative counts and pool sizes between 1 and 200")
available = setting("max_connections") - setting("superuser_reserved_connections") - setting("reserved_connections")
api = args.api * (args.api_pool + 4)
outbox = args.outbox * (args.worker_pool + 4)
maintenance = args.maintenance * args.worker_pool
# One phone sync (2), migration (1) and admin bootstrap (1).
total = api + outbox + maintenance + 4 + args.other
print(f"api={api} outbox={outbox} maintenance={maintenance} jobs=4 other={args.other} "
      f"peak={total} available={available} spare={available - total}")
raise SystemExit(0 if total <= available else 1)
