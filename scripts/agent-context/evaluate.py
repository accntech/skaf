#!/usr/bin/env python3
"""Measure what repository guidance adds to fixed, executable-source excerpts."""

import argparse
import concurrent.futures
import json
import random
import subprocess
import tempfile
from pathlib import Path

from cases import CASES

VARIANTS = ("none", "legacy", "compact")


def run_trial(codex, model, directory, case, variant, repetition):
    guidance = case.get(variant, "")
    source = case.get("executable_source", case["source"]) if variant == "executable" else case["source"]
    prompt = f"""Answer this Skaf maintenance question using the supplied material.
Return only the requested JSON object. Do not use tools.

Executable source or command output:
{source}

{("Repository guidance:" + chr(10) + guidance + chr(10)) if guidance else ""}
Task:
{case["task"]}
"""
    record = {
        "case": case["name"],
        "variant": variant,
        "repetition": repetition,
        "guidance_bytes": len(guidance.encode()),
    }
    try:
        result = subprocess.run(
            [codex, "exec", "--ignore-user-config", "--ephemeral", "--skip-git-repo-check",
             "--no-subagents", "--sandbox", "read-only", "--model", model, "--effort",
             "low", "--json", "-"],
            input=prompt, text=True, capture_output=True, cwd=directory, timeout=180,
        )
        events = [json.loads(line) for line in result.stdout.splitlines() if line.strip()]
        if result.returncode:
            errors = [event.get("message") or event.get("error", {}).get("message")
                      for event in events if event["type"] in ("error", "turn.failed")]
            raise ValueError("; ".join(filter(None, errors)) or result.stderr[-1200:])
        if any(event.get("item", {}).get("type") in
               ("command_execution", "mcp_tool_call", "web_search", "file_change")
               for event in events):
            raise ValueError("model used a tool")
        answers = [event["item"]["text"] for event in events
                   if event["type"] == "item.completed"
                   and event["item"]["type"] == "agent_message"]
        usage = next(event["usage"] for event in events if event["type"] == "turn.completed")
        answer = answers[-1].strip()
    except (IndexError, StopIteration, OSError, ValueError, subprocess.TimeoutExpired) as error:
        return record | {"error": str(error)}
    try:
        actual = json.loads(answer.removeprefix("```json").removeprefix("```").removesuffix("```").strip())
    except ValueError:
        actual = None
    return record | {
        "answer": answer,
        "passed": actual == case["expected"],
        "usage": usage,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--codex", default="codex")
    parser.add_argument("--model", default="gpt-6.2-sol")
    parser.add_argument("--repetitions", type=int, default=3)
    parser.add_argument("--jobs", type=int, default=6)
    parser.add_argument("--case", action="append", choices=[case["name"] for case in CASES])
    parser.add_argument("--executable", action="store_true", help="Run only cases with an extra executable-source arm")
    args = parser.parse_args()
    if args.repetitions < 1 or args.jobs < 1:
        parser.error("repetitions and jobs must be positive")
    cases = [case for case in CASES if args.case is None or case["name"] in args.case]
    if args.executable:
        cases = [case for case in cases if "executable_source" in case]
    variants = ("executable",) if args.executable else VARIANTS
    trials = [(case, variant, repetition) for case in cases for variant in variants
              for repetition in range(1, args.repetitions + 1)]
    random.Random(20261227).shuffle(trials)
    version = subprocess.check_output([args.codex, "--version"], text=True).strip()
    failed = False
    with args.output.open("x") as output, tempfile.TemporaryDirectory() as directory:
        output.write(json.dumps({"model": args.model, "codex": version,
                                 "repetitions": args.repetitions, "cases": [case["name"] for case in cases],
                                 "seed": 20261227}) + "\n")
        output.flush()
        with concurrent.futures.ThreadPoolExecutor(args.jobs) as pool:
            pending = [pool.submit(run_trial, args.codex, args.model, directory, *trial)
                       for trial in trials]
            for future in concurrent.futures.as_completed(pending):
                record = future.result()
                output.write(json.dumps(record) + "\n")
                output.flush()
                failed |= "error" in record
                outcome = record.get("error", "pass" if record.get("passed") else "fail")
                print(record["case"], record["variant"], record["repetition"], outcome, flush=True)
    return int(failed)


if __name__ == "__main__":
    raise SystemExit(main())
