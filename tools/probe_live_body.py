"""Read-only timing probe for SolidCraft's live relief-body commands.

Usage: python3 tools/probe_live_body.py /path/to/solidcraft-cli /path/to/design.sc BODY
The design must contain BODY. The probe writes no design or export files.
"""

import argparse
import json
import subprocess
import tempfile
import time
from pathlib import Path


def run(cli: Path, design: Path, body: str, count: int, spread: bool, directory: Path) -> dict:
    rays = []
    for k in range(count):
        i = (k * 37) % 601 if spread else k % 601
        j = (k * 73) % 421 if spread else k // 601
        rays.append({"origin": [100 * i / 600, 70 * j / 420, 13], "dir": [0, 0, -1]})
    params = {"rays": rays, "all": True, "bodies": [body]}
    recipe = directory / "probe.json"
    recipe.write_text(json.dumps({"commands": [{"command": "view.pick", "params": params}]}))
    started = time.perf_counter()
    result = subprocess.run(
        [str(cli), "run", str(recipe), "--in", str(design), "--timings", "--results"],
        capture_output=True,
        text=True,
        check=False,
    )
    report = {
        "rays": count,
        "spread": spread,
        "exit": result.returncode,
        "wall_s": round(time.perf_counter() - started, 3),
        "request_bytes": len(json.dumps(params, separators=(",", ":")).encode()),
    }
    if result.returncode:
        report["error"] = result.stderr[-500:]
        return report
    reply = json.loads(result.stdout)
    report["command_ms"] = reply["timings"][0]["ms"]
    command_reply = reply["results"][0]
    report["response_bytes_pretty_json"] = len(json.dumps(command_reply, indent=2).encode()) + 1
    report["hits"] = len(command_reply["hits"])
    report["warnings"] = command_reply.get("warnings", [])
    return report


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cli", type=Path)
    parser.add_argument("design", type=Path)
    parser.add_argument("body")
    args = parser.parse_args()
    version = subprocess.check_output([str(args.cli), "--version"], text=True).strip()
    print(json.dumps({"cli": version, "design": str(args.design), "body": args.body}), flush=True)
    with tempfile.TemporaryDirectory() as temporary:
        directory = Path(temporary)
        for count, spread in ((1, False), (128, False), (1024, False), (1024, True)):
            print(json.dumps(run(args.cli, args.design, args.body, count, spread, directory)), flush=True)


if __name__ == "__main__":
    main()
