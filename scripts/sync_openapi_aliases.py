"""Synchronize the inline /api/v1 operations expected by the documentation site."""
import argparse
import copy
import json
from pathlib import Path

SPEC = Path(__file__).resolve().parents[1] / "assets" / "openapi.json"
PRIMARY_ONLY = {"/v1/health", "/v1/openapi.json"}


def sync(paths):
    aliases = {}
    for path, item in paths.items():
        if not path.startswith("/v1/") or path in PRIMARY_ONLY:
            continue
        alias = "/api" + path
        item = copy.deepcopy(item)
        op = item["get"]
        # Keep previously published SDK method names.
        op["operationId"] = paths.get(alias, {}).get("get", {}).get("operationId", op["operationId"] + "Compat")
        op["description"] = f"与 {path} 等价。{op['description']}"
        aliases[alias] = item
    return {**{p: item for p, item in paths.items() if not p.startswith("/api/v1/") or p in aliases}, **aliases}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="Fail if generated aliases are stale")
    args = parser.parse_args()
    spec = json.loads(SPEC.read_text(encoding="utf-8"))
    paths = sync(spec["paths"])
    if paths != spec["paths"]:
        if args.check:
            raise SystemExit("OpenAPI aliases are stale. Run python scripts/sync_openapi_aliases.py.")
        spec["paths"] = paths
        SPEC.write_text(json.dumps(spec, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
