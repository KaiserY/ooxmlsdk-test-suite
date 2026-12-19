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
        budget_limited = len(samples) == 1 and not row.get("stable_first_pair", False)
        if budget_limited or statistics.median(samples) > 2000:
            cases[row["configuration_id"]] = 1 if budget_limited else 3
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


def measure(worker, key, task, result, expected, timeout_seconds):
    worker.stdin.write(json.dumps(dict(configuration_id=key, task_path=str(task),
                                       result_path=str(result))) + "\n")
    worker.stdin.flush()
    if not select.select([worker.stdout], [], [], timeout_seconds)[0]:
        raise TimeoutError(f"worker timed out on {key}")
    line = worker.stdout.readline()
    if not line:
        raise RuntimeError(f"worker closed its response stream on {key}")
    response = json.loads(line)
    if response["configuration_id"] != key or response["error"]:
        raise ValueError(f"worker response for {key}: {response}")
    row = json.loads(result.read_text())
    fields = ("configuration_id", "file", "corpus", "family", "reference_status", "verdict")
    if row["verdict"] not in {"PASS", "FAIL"} or any(
            row[field] != expected[field] for field in fields if field in expected):
        raise ValueError(f"worker result differs from its full audit on {key}: {result}")
    return row["elapsed_ms"]


def reviewed_reference_change(key, task):
    current_conversion = task["conversion"]
    binary_office = current_conversion["campaign_id"] == "office-binary-pdf-options-v2"
    root = SUITE / ("corpus_legacy_pdf_conv" if binary_office else "corpus_pdf_conv")
    archive = root / "reference-revisions" / key
    review_path = archive / "review.json"
    if not review_path.is_file():
        relative = f"reference-input-context/{key}.json"
        context_path = root / relative
        context = json.loads(context_path.read_text())
        annotations = [annotation for annotation in current_conversion["annotations"]
                       if annotation["kind"] == "reference-input-context"]
        digest = sha256(context_path)
        if (annotations != [dict(kind="reference-input-context", path=relative, sha256=digest)]
                or context["schema_version"] != 1 or context["configuration_id"] != key
                or context["source_sha256"] != current_conversion["source_sha256"]
                or context["output_sha256"] != current_conversion["output_sha256"]
                or context["opened_file_path"] != current_conversion["render_environment"]["opened_file_path"]):
            raise ValueError(f"reviewed storage context does not match registered task for {key}")
        return dict(input_context=str(context_path), input_context_sha256=digest,
                    previous_golden_sha256=context["output_sha256"],
                    current_golden_sha256=context["output_sha256"])
    previous_path = archive / "previous-task.json"
    review = json.loads(review_path.read_text())
    previous = json.loads(previous_path.read_text())
    previous_conversion = previous["conversion"]
    if (review["configuration_id"] != key or previous["assignment"] != task["assignment"]
            or review["previous_conversion"] != previous_conversion
            or review["revised_conversion"] != current_conversion or previous == task):
        raise ValueError(f"reviewed reference change does not match registered task for {key}")
    old_sha, new_sha = (record["output_sha256"] for record in (previous_conversion, current_conversion))
    if old_sha != new_sha and sha256(archive / "previous.pdf") != old_sha:
        raise ValueError(f"archived golden differs from the reviewed previous reference for {key}")
    return dict(review=str(review_path), review_sha256=sha256(review_path),
                previous_task=str(previous_path), previous_task_sha256=sha256(previous_path),
                previous_golden_sha256=old_sha, current_golden_sha256=new_sha)


def render_samples(log, offset=0):
    times = defaultdict(list)
    with log.open(encoding="utf-8") as stream:
        stream.seek(offset)
        for line in stream:
            match = re.fullmatch(r"office-golden stage (.+) stage=candidate-render elapsed_ms=(\d+)\n?", line)
            if match:
                times[match[1]].append(int(match[2]))
    return times


def stable_slow_pair(samples, render):
    # Use half the material-change margins before skipping a repeat. Check
    # rendering too, so a faster comparison cannot hide slower conversion.
    if min(samples["baseline"][0], samples["current"][0]) <= 2000:
        return False
    for times in (samples, render):
        if any(len(values) != 1 for values in times.values()):
            return False
        before, after = times["baseline"][0], times["current"][0]
        if abs(after - before) > 1000 and max(before, after) > min(before, after) * 1.25:
            return False
    return True


def compare(args):
    retained = json.loads(args.baseline.read_text())
    receipt = Path(retained["acceptance"]["path"])
    if sha256(receipt) != retained["acceptance"]["sha256"]:
        raise ValueError("retained checkpoint receipt changed")
    audit = json.loads((args.full / "summary.json").read_text())
    baseline_audit = json.loads(receipt.read_text())
    plan = args.plan.resolve() if args.plan else SUITE / "corpus_pdf_conv/plan.jsonl"
    plan_sha256 = sha256(plan)
    if any(record.get("manifest", {}).get("plan_sha256", plan_sha256) != plan_sha256
           for record in (baseline_audit, audit)):
        raise ValueError("campaign plan differs from the recorded audit")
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
    # Both workers need the same per-case time budget as the full audit.
    timeout_seconds = audit["manifest"].get("timeout_seconds", 180)
    cases = select_cases(selections, previous["rows"], old, new)
    additions_sha = sha256(args.additions)
    repeated = None
    revised = set(args.revised_reference)
    confirm = set(selections)
    if args.repeat_selection:
        pins = json.loads(args.repeat_selection.read_text())
        if pins["hashes"]["baseline"] != hashes["baseline"] or pins["additions_sha256"] != additions_sha:
            raise ValueError("repeated timing selection belongs to a different frozen batch")
        for key, count in pins["cases"].items():
            if key not in new or new[key]["verdict"] == "REFERENCE_FAIL" or count not in (1, 3):
                raise ValueError(f"invalid repeated timing control: {key}")
            cases[key] = max(cases.get(key, 0), count)
            if count == 3:
                confirm.add(key)
        revised.update(pins.get("reference_changes", {}))
        repeated = dict(path=str(args.repeat_selection.resolve()), sha256=sha256(args.repeat_selection))
    if revised - cases.keys():
        raise ValueError(f"reviewed reference changes outside timing selection: {sorted(revised - cases.keys())}")
    out = args.output.resolve()
    out.mkdir(parents=True, exist_ok=False)
    tasks = {}
    reference_changes = {}
    for key in cases:
        records = []
        for label, binary in binaries.items():
            task = out / f"{label}-{key}.task.json"
            subprocess.run([binary, "prepare-audit-one", "--plan", plan, "--configuration-id", key, "--task", task],
                           cwd=SUITE, stdout=subprocess.DEVNULL, check=True)
            tasks[label, key] = task
            records.append(json.loads(task.read_text()))
        if records[0] != records[1]:
            raise ValueError(f"baseline and current registered different tasks for {key}")
        if key in revised:
            reference_changes[key] = reviewed_reference_change(key, records[0])
    if args.repeat_selection and any(reference_changes[key] != change
                                     for key, change in pins.get("reference_changes", {}).items()):
        raise ValueError("reviewed reference changed since the earlier timing selection")
    record = dict(binaries={k: str(v) for k, v in binaries.items()}, hashes=hashes,
                  baseline_receipt=str(receipt), current_audit=str(args.full.resolve()),
                  additions_sha256=additions_sha, repeated_selection=repeated, cases=cases,
                  reference_changes=reference_changes, adaptive_repeats=args.adaptive_repeats,
                  timeout_seconds=timeout_seconds)
    write_json(out / "pins.json", record)
    logs = {label: out / f"{label}.log" for label in binaries}
    rows = []
    with ExitStack() as stack:
        workers = {}
        for label, binary in binaries.items():
            log = stack.enter_context(logs[label].open("w", encoding="utf-8"))
            workers[label] = stack.enter_context(audit_worker(binary, log))
        for index, (key, repetitions) in enumerate(cases.items()):
            samples = {label: [] for label in workers}
            baseline, current = old[key], new[key]
            offsets = {}
            if (args.adaptive_repeats and repetitions == 3 and key not in confirm and key not in revised
                    and all(baseline[field] == current[field] for field in ("verdict", "diagnostic_kind", "page_index"))):
                offsets = {label: log.stat().st_size for label, log in logs.items()}
            if key in revised:
                baseline = {field: value for field, value in baseline.items() if field != "verdict"}
            for repeat in range(repetitions):
                order = ("baseline", "current") if (index + repeat) % 2 == 0 else ("current", "baseline")
                for label in order:
                    expected = baseline if label == "baseline" else current
                    result = out / f"{label}-{key}-{repeat}.json"
                    samples[label].append(measure(workers[label], key, tasks[label, key], result, expected,
                                                  timeout_seconds))
                    if label == "baseline" and key in revised and repeat == 0:
                        baseline = json.loads(result.read_text())
                if repeat == 0 and offsets:
                    source = f"{current['corpus']}/{current['file']}"
                    render = {label: render_samples(log, offsets[label])[source] for label, log in logs.items()}
                    if stable_slow_pair(samples, render):
                        break
            before, after = (statistics.median(samples[k]) for k in ("baseline", "current"))
            row = dict(configuration_id=key, file=current["file"], **samples,
                       previous=baseline["verdict"], now=current["verdict"],
                       delta_ms=after - before, ratio=after/max(before, 1), alert=material_change(before, after))
            if len(samples["baseline"]) != repetitions:
                row["stable_first_pair"] = True
            if key in revised:
                row.update(reference_change=reference_changes[key], checkpoint_previous=old[key]["verdict"],
                           baseline_result=str(out / f"baseline-{key}-0.json"))
            rows.append(row)
            print(f"{len(rows)}/{len(cases)} {key[:8]} {before} -> {after} ms", flush=True)
    if any(sha256(binary) != hashes[label] for label, binary in binaries.items()):
        raise ValueError("a measured executable changed during timing")
    render = {label: render_samples(log) for label, log in logs.items()}
    for row in rows:
        case = new[row["configuration_id"]]
        path = f"{case['corpus']}/{case['file']}"
        samples = {label: timings[path] for label, timings in render.items()}
        if all(len(samples[label]) == len(row[label]) for label in binaries):
            row["candidate_render_ms"] = samples
            row["render_alert"] = material_change(statistics.median(samples["baseline"]),
                                                  statistics.median(samples["current"]))
    record["cases"] = {row["configuration_id"]: len(row["baseline"]) for row in rows}
    write_json(out / "pins.json", record)
    write_json(out / "summary.json", dict(method="Serial alternating requests, persistent workers, same registered task",
                                          pins=hashes, count=len(rows), rows=rows))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--plan", type=Path, help="campaign plan (defaults to the OOXML plan)")
    parser.add_argument("--baseline", type=Path, required=True, help="retained performance-batch-baseline.json")
    parser.add_argument("--additions", type=Path, required=True, help="frozen pending-pass-obligations.jsonl")
    parser.add_argument("--full", type=Path, required=True, help="accepted full audit output directory")
    parser.add_argument("--output", type=Path, required=True, help="fresh directory for tasks, samples and stage logs")
    parser.add_argument("--repeat-selection", type=Path, help="also rerun all controls from an earlier pins.json for this frozen batch")
    parser.add_argument("--adaptive-repeats", action="store_true",
                        help="skip repeat measurements for steady slow controls after checking both audit and render time")
    parser.add_argument("--revised-reference", action="append", default=[], metavar="ID",
                        help="compare both binaries on a reviewed reference revision or storage backfill since the last checkpoint")
    args = parser.parse_args()
    lock = SUITE / "target/office-pdf-campaign/selected-wrapper.lock"
    lock.parent.mkdir(parents=True, exist_ok=True)
    with lock.open("a") as handle:
        fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
        compare(args)


if __name__ == "__main__":
    main()
