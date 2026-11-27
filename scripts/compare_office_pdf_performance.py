#!/usr/bin/env python3
"""Time a frozen batch and slow controls with the retained and current campaign workers."""

import argparse
from collections import defaultdict
from contextlib import ExitStack, contextmanager
import fcntl
import json
import os
import re
from pathlib import Path
import select
import statistics
import subprocess

from audit_office_pdf_pass_union import read_rows, sha256, validate_results, write_json


SUITE = Path(__file__).resolve().parents[1]


def material_change(before, after):
    return ((after - before > 2000 and after > before * 1.5)
            or (before < 1000 and after >= 10000))


def select_cases(additions, previous_timings, before, after):
    cases = dict.fromkeys(additions, 3)
    for row in previous_timings:
        samples = row["current"]
        if len(samples) == 1 or statistics.median(samples) > 2000:
            cases[row["configuration_id"]] = 1 if len(samples) == 1 else 3
    for key, row in after.items():
        if row["verdict"] == "REFERENCE_FAIL":
            continue
        if row["verdict"] == "PASS" and before[key]["verdict"] != "PASS":
            cases.setdefault(key, 3)
        old_time, new_time = before[key]["elapsed_ms"], row["elapsed_ms"]
        if material_change(old_time, new_time):
            cases.setdefault(key, 3)
        if new_time > 144000:
            cases[key] = 1
    return cases


@contextmanager
def audit_worker(binary, log):
    proc = subprocess.Popen(
        [binary, "audit-worker"], cwd=SUITE, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        stderr=log, text=True, bufsize=1, env={**os.environ, "OOXMLSDK_GOLDEN_TRACE_STAGES": "1"},
    )
    try:
        yield proc
        proc.stdin.close()
        if proc.wait(timeout=15):
            raise RuntimeError(f"worker exited with {proc.returncode}: {binary}")
    finally:
        if proc.poll() is None:
            proc.kill()
        proc.wait()
        proc.stdin.close()
        proc.stdout.close()


def measure(worker, key, task, result, expected):
    worker.stdin.write(json.dumps(dict(configuration_id=key, task_path=str(task),
                                       result_path=str(result))) + "\n")
    worker.stdin.flush()
    if not select.select([worker.stdout], [], [], 180)[0]:
        raise TimeoutError(f"worker timed out on {key}")
    line = worker.stdout.readline()
    if not line:
        raise RuntimeError(f"worker closed its response stream on {key}")
    response = json.loads(line)
    if response["configuration_id"] != key or response["error"]:
        raise ValueError(f"worker response for {key}: {response}")
    row = json.loads(result.read_text())
    if any(row[field] != expected[field] for field in ("configuration_id", "file", "corpus", "family", "verdict")):
        raise ValueError(f"worker result differs from its full audit on {key}: {result}")
    return row["elapsed_ms"]


def render_samples(log):
    times = defaultdict(list)
    for line in log.read_text().splitlines():
        match = re.fullmatch(r"office-golden stage (.+) stage=candidate-render elapsed_ms=(\d+)", line)
        if match:
            times[match[1]].append(int(match[2]))
    return times


def compare(args):
    retained = json.loads(args.baseline.read_text())
    receipt = Path(retained["acceptance"]["path"])
    if sha256(receipt) != retained["acceptance"]["sha256"]:
        raise ValueError("retained checkpoint receipt changed")
    audit = json.loads((args.full / "summary.json").read_text())
    baseline_audit = json.loads(receipt.read_text())
    old_results = receipt.parent / "results.jsonl"
    new_results = args.full / "results.jsonl"
    if (sha256(old_results) != baseline_audit["results_sha256"]
            or sha256(new_results) != audit["results_sha256"]):
        raise ValueError("full audit results differ from their receipts")
    old_rows = read_rows(old_results)
    old = validate_results(old_rows, old_rows, full=True)
    new = validate_results(read_rows(new_results), old_rows, full=True)
    additions = read_rows(args.additions)
    for row in additions:
        key = row["configuration_id"]
        if row["verdict"] != "PASS" or new[key]["verdict"] != "PASS":
            raise ValueError(f"pending addition did not pass the full audit: {key}")
    selections = [row["configuration_id"] for row in additions]
    if len(selections) != len(set(selections)):
        raise ValueError("duplicate addition")
    previous = json.loads(Path(retained["previous_comparisons"][-1]).read_text())
    binaries = {"baseline": Path(retained["binary"]), "current": SUITE / "target/release/office_pdf_campaign"}
    hashes = {label: sha256(binary) for label, binary in binaries.items()}
    if (hashes["baseline"] != retained["binary_sha256"] or hashes["baseline"] != previous["pins"]["current"]
            or hashes["current"] != audit["manifest"]["binary_sha256"]):
        raise ValueError("selected executable differs from its measured checkpoint")
    if not audit["accepted"]:
        raise ValueError("current full audit has unresolved regressions")
    cases = select_cases(selections, previous["rows"], old, new)
    additions_sha = sha256(args.additions)
    repeated = None
    if args.repeat_selection:
        pins = json.loads(args.repeat_selection.read_text())
        if pins["hashes"]["baseline"] != hashes["baseline"] or pins["additions_sha256"] != additions_sha:
            raise ValueError("repeated timing selection belongs to a different frozen batch")
        for key, count in pins["cases"].items():
            if key not in new or new[key]["verdict"] == "REFERENCE_FAIL" or count not in (1, 3):
                raise ValueError(f"invalid repeated timing control: {key}")
            cases[key] = max(cases.get(key, 0), count)
        repeated = dict(path=str(args.repeat_selection.resolve()), sha256=sha256(args.repeat_selection))
    out = args.output.resolve()
    out.mkdir(parents=True, exist_ok=False)
    write_json(out / "pins.json", dict(binaries={k: str(v) for k, v in binaries.items()}, hashes=hashes,
                                       baseline_receipt=str(receipt), current_audit=str(args.full.resolve()),
                                       additions_sha256=additions_sha, repeated_selection=repeated, cases=cases))
    tasks = {}
    for key in cases:
        records = []
        for label, binary in binaries.items():
            task = out / f"{label}-{key}.task.json"
            subprocess.run([binary, "prepare-audit-one", "--configuration-id", key, "--task", task],
                           cwd=SUITE, stdout=subprocess.DEVNULL, check=True)
            tasks[label, key] = task
            records.append(json.loads(task.read_text()))
        if records[0] != records[1]:
            raise ValueError(f"baseline and current registered different tasks for {key}")
    rows = []
    with ExitStack() as stack:
        workers = {}
        for label, binary in binaries.items():
            log = stack.enter_context((out / f"{label}.log").open("w"))
            workers[label] = stack.enter_context(audit_worker(binary, log))
        for index, (key, repetitions) in enumerate(cases.items()):
            samples = {label: [] for label in workers}
            for repeat in range(repetitions):
                order = ("baseline", "current") if (index + repeat) % 2 == 0 else ("current", "baseline")
                for label in order:
                    expected = old[key] if label == "baseline" else new[key]
                    result = out / f"{label}-{key}-{repeat}.json"
                    samples[label].append(measure(workers[label], key, tasks[label, key], result, expected))
            before, after = (statistics.median(samples[k]) for k in ("baseline", "current"))
            rows.append(dict(configuration_id=key, file=new[key]["file"], **samples,
                             previous=old[key]["verdict"], now=new[key]["verdict"],
                             delta_ms=after - before, ratio=after/max(before, 1), alert=material_change(before, after)))
            print(f"{len(rows)}/{len(cases)} {key[:8]} {before} -> {after} ms", flush=True)
    if any(sha256(binary) != hashes[label] for label, binary in binaries.items()):
        raise ValueError("a measured executable changed during timing")
    render = {label: render_samples(out / f"{label}.log") for label in binaries}
    for row in rows:
        case = new[row["configuration_id"]]
        path = f"{case['corpus']}/{case['file']}"
        samples = {label: timings[path] for label, timings in render.items()}
        if all(len(samples[label]) == len(row[label]) for label in binaries):
            row["candidate_render_ms"] = samples
            row["render_alert"] = material_change(statistics.median(samples["baseline"]),
                                                  statistics.median(samples["current"]))
    write_json(out / "summary.json", dict(method="Serial alternating requests, persistent workers, same registered task",
                                          pins=hashes, count=len(rows), rows=rows))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--baseline", type=Path, required=True, help="retained performance-batch-baseline.json")
    parser.add_argument("--additions", type=Path, required=True, help="frozen pending-pass-obligations.jsonl")
    parser.add_argument("--full", type=Path, required=True, help="accepted full audit output directory")
    parser.add_argument("--output", type=Path, required=True, help="fresh directory for tasks, samples and stage logs")
    parser.add_argument("--repeat-selection", type=Path, help="also rerun all controls from an earlier pins.json for this frozen batch")
    args = parser.parse_args()
    lock = SUITE / "target/office-pdf-campaign/selected-wrapper.lock"
    with lock.open("a") as handle:
        fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
        compare(args)


if __name__ == "__main__":
    main()
