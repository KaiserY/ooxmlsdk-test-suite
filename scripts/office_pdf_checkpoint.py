#!/usr/bin/env python3
"""Save, recover and verify configured Office progress against the campaign plan."""

import argparse
from collections import Counter
import fcntl
import hashlib
import json
import re
import subprocess
import tempfile
from pathlib import Path

from audit_office_pdf_pass_union import read_rows, sha256, validate_results


SUITE = Path(__file__).resolve().parents[1]
PLAN = SUITE / "corpus_pdf_conv/plan.jsonl"
DOCS = SUITE / "docs/ooxmlsdk-pdf-test"
FIELDS = ("configuration_id", "corpus", "file", "family")


def verify_registered_task(binary, task, plan=PLAN):
    """Keep diagnostic option overrides out of the published campaign progress."""
    with tempfile.TemporaryDirectory() as directory:
        registered = Path(directory) / "task.json"
        subprocess.run([binary, "prepare-audit-one", "--plan", plan, "--configuration-id",
                        task["assignment"]["configuration_id"], "--task", registered],
                       cwd=SUITE, check=True, stdout=subprocess.DEVNULL)
        if task != json.loads(registered.read_text()):
            raise ValueError("task differs from registered campaign options or conversion evidence")


def confirmed_passes(rows, plan):
    keys = [row["configuration_id"] for row in rows]
    if len(keys) != len(set(keys)):
        raise ValueError("duplicate protected configuration")
    for row in rows:
        source = plan[row["configuration_id"]]
        if row["verdict"] != "PASS" or any(row[field] != source[field] for field in FIELDS):
            raise ValueError(f"invalid protected configuration {row['configuration_id']}")
    return set(keys)


def save(args, plan, digest, checkpoint):
    full = validate_results(read_rows(args.full), list(plan.values()), full=True)
    protected = confirmed_passes(read_rows(args.protected), plan)
    additions = confirmed_passes(read_rows(args.additions), plan)
    passed = {key for key, row in full.items() if row["verdict"] == "PASS"}
    awaiting_review = confirmed_passes(read_rows(args.awaiting_review), plan) if args.awaiting_review else set()
    if passed - protected != awaiting_review or not additions <= protected:
        raise ValueError("unprotected full PASSes differ from the visual review list, or an addition is unprotected")
    # Only exceptions to the full PASS set and additions since the paired
    # checkpoint need a row. The plan hash binds each short ID to its source.
    lines = ["id\tfull_verdict\tprotected\tsince_paired"]
    for key in sorted((plan.keys() - passed) | additions | awaiting_review):
        lines.append(f"{key[:8]}\t{full[key]['verdict']}\t{int(key in protected)}\t{int(key in additions)}")
    body = "\n".join(lines) + "\n"
    checksum = hashlib.sha256(body.encode()).hexdigest()
    with tempfile.NamedTemporaryFile(mode="w", dir=checkpoint.parent, delete=False) as stage:
        stage.write(f"# plan_sha256 {digest}\n# rows_sha256 {checksum}\n{body}")
    Path(stage.name).replace(checkpoint)


def checkpoint_rows(plan, digest, checkpoint):
    header, checksum, body = checkpoint.read_text().split("\n", 2)
    columns, *lines = body.splitlines()
    if (header != f"# plan_sha256 {digest}"
            or checksum != f"# rows_sha256 {hashlib.sha256(body.encode()).hexdigest()}"
            or columns != "id\tfull_verdict\tprotected\tsince_paired"):
        raise ValueError("checkpoint does not match campaign plan, checksum or format")
    by_prefix = {key[:8]: key for key in plan}
    overrides = {}
    for line in lines:
        prefix, verdict, protected, addition = line.split("\t")
        key = by_prefix[prefix]
        if (key in overrides or verdict not in {"PASS", "FAIL", "REFERENCE_FAIL"}
                or protected not in {"0", "1"} or addition not in {"0", "1"}
                or (protected == "0" and addition == "1")):
            raise ValueError(f"inconsistent checkpoint row for {prefix}")
        overrides[key] = verdict, protected == "1", addition == "1"
    files = {"full-results": [], "current-pass-union": [], "pending-pass-obligations": []}
    for key, source in plan.items():
        verdict, protected, addition = overrides.get(key, ("PASS", True, False))
        row = {field: source[field] for field in FIELDS}
        files["full-results"].append(dict(row, verdict=verdict))
        if protected:
            files["current-pass-union"].append(dict(row, verdict="PASS"))
        if addition:
            files["pending-pass-obligations"].append(dict(row, verdict="PASS"))
    return files


def restore(args, plan, digest, checkpoint):
    files = checkpoint_rows(plan, digest, checkpoint)
    args.output.mkdir(parents=True, exist_ok=False)
    for name, rows in files.items():
        (args.output / f"{name}.jsonl").write_text("".join(json.dumps(row) + "\n" for row in rows))
    print(", ".join(f"{name} {len(rows)}" for name, rows in files.items()))


def verify_progress(plan, digest, plan_path, checkpoint, progress, reference_root):
    files = checkpoint_rows(plan, digest, checkpoint)

    def row(label):
        matches = [line for line in document.splitlines() if line.startswith(f"| {label} |")]
        if len(matches) != 1:
            raise ValueError(f"expected one progress row for {label}")
        return matches[0]

    def require_fields(line, *fields):
        if any(field not in line for field in fields):
            raise ValueError(f"progress values differ from evidence: {line}")

    def linked_path(line, label):
        link = re.search(r"\[" + re.escape(label) + r"\]\((<[^>\n]+>|[^)\n]+)\)", line)
        if not link:
            raise ValueError(f"missing evidence link for {label}")
        return progress.parent / link[1].strip("<>")

    with Path("/tmp/ab.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_SH)
        document = progress.read_text()
        current = row("Current configuration")
        latest = linked_path(current, "Latest comparison")
        record = linked_path(current, "Build and case")
        if record != latest.with_suffix(".json"):
            raise ValueError("current configuration must link to a paired comparison and receipt")
        receipt = json.loads(record.read_text())
        if sha256(latest) != receipt["image_sha256"]:
            raise ValueError("latest comparison image differs from its receipt")

    destinations = re.findall(r"\[[^]\n]+\]\((<[^>\n]+>|[^)\n]+)\)", document)
    for destination in destinations:
        if "://" in destination:
            continue
        path = Path(destination.partition("#")[0].strip("<>"))
        if str(path) == ".":
            continue
        target = (progress.parent / path).resolve()
        if not target.exists() or path.is_absolute() != target.is_relative_to("/tmp"):
            raise ValueError(f"missing or incorrectly based progress link: {destination}")

    full = row("Latest full audit")
    summary = json.loads(linked_path(full, "Full results").read_text())
    counts = Counter(r["verdict"] for r in files["full-results"])
    if counts != summary["counts"]:
        raise ValueError("latest full counts differ from repository checkpoint")
    require_fields(full, f"{len(plan):,} audited", f"`{summary['manifest']['binary_sha256'][:8]}`",
        *(f"{count:,} {verdict}" for verdict, count in counts.items()))
    protected = row("Protected PASSes")
    require_fields(protected, f"{len(files['current-pass-union']):,} configurations")
    addition_count = len(files["pending-pass-obligations"])
    if not re.search(rf"\b{addition_count} additions?\b", protected):
        raise ValueError("protected row differs from the checkpoint addition count")
    protected_ids = confirmed_passes(read_rows(linked_path(protected, "Configurations")), plan)
    if protected_ids != {r["configuration_id"] for r in files["current-pass-union"]}:
        raise ValueError("linked protected set differs from repository checkpoint")
    key = receipt["configuration_id"]
    source = plan[key]
    audit_path = Path(receipt["audit"])
    audit = json.loads(audit_path.read_text())
    if any(audit[field] != source[field] for field in FIELDS) or audit["verdict"] != receipt["verdict"]:
        raise ValueError("comparison receipt differs from the case audit")
    for field in ("source", "golden", "candidate", "runtime_binary", "image"):
        if (field == "candidate" and receipt[field] is None and receipt["candidate_sha256"] is None
                and receipt["verdict"] == "FAIL" and audit.get("diagnostic_kind") == "candidate-conversion"
                and receipt.get("difference") is None):
            continue
        if receipt[field] is None or sha256(Path(receipt[field])) != receipt[field + "_sha256"]:
            raise ValueError(f"comparison {field} no longer matches its receipt")
    if Path(receipt["source"]) != SUITE / "corpus" / source["corpus"] / source["file"]:
        raise ValueError("comparison source differs from the assigned document")
    if "[Case audit](" in current and linked_path(current, "Case audit").resolve() != audit_path:
        raise ValueError("current configuration links to another case audit")
    if "task" in receipt:
        task_path = Path(receipt["task"])
        if sha256(task_path) != receipt["task_sha256"] or sha256(audit_path) != receipt["audit_sha256"]:
            raise ValueError("published task or audit has changed")
        task = json.loads(task_path.read_text())
        verify_registered_task(Path(receipt["runtime_binary"]), task, plan_path)
        if (any(task["assignment"][field] != source[field] for field in FIELDS)
                or task["conversion"]["configuration_id"] != key
                or Path(receipt["golden"]) != reference_root / source["corpus"] / task["conversion"]["output"]):
            raise ValueError("published task does not match the reference PDF and campaign configuration")
        if "[Case audit](" not in current and linked_path(current, "Case evidence").resolve() != task_path.with_name("notes.md"):
            raise ValueError("current configuration links to another case's notes")
    require_fields(current, f"{source['corpus']} `{source['file']}`", f"`{key[:8]}`",
        f"{receipt['profile']} `{receipt['runtime_binary_sha256'][:8]}` {receipt['verdict']}")
    action = row("Next action")
    queue = json.loads(linked_path(action, "Repair queue").read_text())
    full_passes = {r["configuration_id"] for r in files["full-results"] if r["verdict"] == "PASS"}
    followups = set(queue.get("visual_followups", {}))
    if full_passes - protected_ids != full_passes & followups or protected_ids & followups:
        raise ValueError("unprotected full PASSes differ from the repair queue's visual follow-ups")
    if (queue["protected_pass_union"] != len(protected_ids)
            or queue["pending_passes"] != len(files["pending-pass-obligations"])):
        raise ValueError("repair queue counts differ from repository checkpoint")
    additions = {r["configuration_id"] for r in files["pending-pass-obligations"]}
    if additions:
        latest_addition = next((r for r in reversed(queue["repairs"])
                                if r["configuration_id"] in additions), None)
        if latest_addition:
            require_fields(protected, Path(latest_addition["file"]).name,
                           latest_addition["configuration_id"][:8])
    next_id = "none"
    if queued := queue["next_target"]:
        source = plan[queued["configuration_id"]]
        if any(queued[field] != source[field] for field in FIELDS):
            raise ValueError("next queued case differs from campaign plan")
        next_id = source["configuration_id"][:8]
        require_fields(action, source["corpus"], f"`{source['file']}`", f"`{next_id}`")
    print(f"verified {len(plan)} configurations, {len(destinations)} links, "
          f"current {key[:8]} {receipt['verdict']}, next {next_id}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--plan", type=Path, default=PLAN, help="campaign plan (defaults to the OOXML plan)")
    commands = parser.add_subparsers(dest="command", required=True)
    refresh = commands.add_parser("save", help="refresh from the verified full results and ledgers")
    for name in ("full", "protected", "additions"):
        refresh.add_argument("--" + name, type=Path, required=True)
    refresh.add_argument("--awaiting-review", type=Path, help="full PASS rows held out of protection after visual review")
    recover = commands.add_parser("restore", help="recover baseline identities and verdicts")
    recover.add_argument("output", type=Path, help="new output directory")
    commands.add_parser("verify", help="check the live progress page against its evidence and checkpoint")
    args = parser.parse_args()
    plan_path = args.plan.resolve()
    plan_bytes = plan_path.read_bytes()
    rows = [json.loads(line) for line in plan_bytes.splitlines() if line.strip()]
    plan = {row["configuration_id"]: row for row in rows}
    if len({key[:8] for key in plan}) != len(rows):
        raise ValueError("configuration prefixes must identify unique plan rows")
    campaigns = {row["campaign_id"] for row in rows}
    if campaigns == {"office-ooxml-pdf-options-v2"}:
        checkpoint = DOCS / "campaign-checkpoint.tsv"
        progress = DOCS / "corpus_pdf_conv.md"
        reference_root = SUITE / "corpus_pdf_conv"
    elif campaigns == {"office-binary-pdf-options-v2"}:
        checkpoint = DOCS / "legacy-campaign-checkpoint.tsv"
        progress = DOCS / "legacy-office-pdf.md"
        reference_root = SUITE / "corpus_legacy_pdf_conv"
    else:
        raise ValueError(f"expected one registered campaign in {plan_path}")
    digest = hashlib.sha256(plan_bytes).hexdigest()
    if args.command == "save":
        save(args, plan, digest, checkpoint)
    elif args.command == "restore":
        restore(args, plan, digest, checkpoint)
    else:
        verify_progress(plan, digest, plan_path, checkpoint, progress, reference_root)


if __name__ == "__main__":
    main()
