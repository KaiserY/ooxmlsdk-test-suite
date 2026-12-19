"""Audit one Office document and publish its current Office/SDK comparison."""

import argparse
from contextlib import ExitStack
import ctypes as c
from datetime import datetime, timezone
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import textwrap

from PIL import Image, ImageChops, ImageDraw, ImageFont


ROOT = Path(__file__).resolve().parents[1]
DOCS = ROOT / "docs/ooxmlsdk-pdf-test"
WIDTH = 1333
FLAGS = 17  # FPDF_ANNOT | FPDF_REVERSE_BYTE_ORDER


class Pdfium:
    def __init__(self):
        directory = os.environ.get("PDFIUM_DYNAMIC_LIB_PATH")
        self.lib = c.CDLL(str(Path(directory) / "libpdfium.so") if directory else "libpdfium.so")
        ptr, i = c.c_void_p, c.c_int
        for name, result, args in [
            ("FPDF_InitLibrary", None, []),
            ("FPDF_DestroyLibrary", None, []),
            ("FPDF_LoadDocument", ptr, [c.c_char_p, c.c_char_p]),
            ("FPDF_CloseDocument", None, [ptr]),
            ("FPDF_GetPageCount", i, [ptr]),
            ("FPDF_LoadPage", ptr, [ptr, i]),
            ("FPDF_ClosePage", None, [ptr]),
            ("FPDF_GetPageWidthF", c.c_float, [ptr]),
            ("FPDF_GetPageHeightF", c.c_float, [ptr]),
            ("FPDFBitmap_CreateEx", ptr, [i, i, i, ptr, i]),
            ("FPDFBitmap_Destroy", None, [ptr]),
            ("FPDFBitmap_FillRect", None, [ptr, i, i, i, i, c.c_ulong]),
            ("FPDF_RenderPageBitmap", None, [ptr, ptr, i, i, i, i, i, i]),
            ("FPDFBitmap_GetBuffer", ptr, [ptr]),
            ("FPDFBitmap_GetStride", i, [ptr]),
        ]:
            function = getattr(self.lib, name)
            function.restype = result
            function.argtypes = args

    def page(self, path, index):
        lib = self.lib
        with ExitStack() as cleanup:
            doc = lib.FPDF_LoadDocument(os.fsencode(path), None)
            if not doc:
                raise ValueError(f"PDFium could not open {path}")
            cleanup.callback(lib.FPDF_CloseDocument, doc)
            if index >= lib.FPDF_GetPageCount(doc):
                return None
            page = lib.FPDF_LoadPage(doc, index)
            if not page:
                raise ValueError(f"PDFium could not load page {index + 1} of {path}")
            cleanup.callback(lib.FPDF_ClosePage, page)
            height = max(1, round(lib.FPDF_GetPageHeightF(page) * WIDTH / lib.FPDF_GetPageWidthF(page)))
            bitmap = lib.FPDFBitmap_CreateEx(WIDTH, height, 4, None, 0)
            if not bitmap:
                raise MemoryError(f"Could not allocate {WIDTH} × {height} bitmap")
            cleanup.callback(lib.FPDFBitmap_Destroy, bitmap)
            lib.FPDFBitmap_FillRect(bitmap, 0, 0, WIDTH, height, 0xFFFFFFFF)
            lib.FPDF_RenderPageBitmap(bitmap, page, 0, 0, WIDTH, height, 0, FLAGS)
            stride = lib.FPDFBitmap_GetStride(bitmap)
            pixels = c.string_at(lib.FPDFBitmap_GetBuffer(bitmap), stride * height)
            return Image.frombytes("RGB", (WIDTH, height), pixels, "raw", "RGBX", stride, 1)


class MissingPageError(ValueError):
    pass


def comparison(golden, candidate, page, labels, conversion_error=None):
    pdfium = Pdfium()
    pdfium.lib.FPDF_InitLibrary()
    try:
        pages = [pdfium.page(path, page - 1) if path is not None else None for path in (golden, candidate)]
    finally:
        pdfium.lib.FPDF_DestroyLibrary()
    if all(image is None for image in pages):
        raise MissingPageError(f"Page {page} is missing from both PDFs")
    height = max(image.height for image in pages if image is not None)
    panels = []
    for index, image in enumerate(pages):
        panel = Image.new("RGB", (WIDTH, height), "white")
        if image is None:
            labels[index] += " | conversion failed" if candidate is None and index == 1 else " | page missing"
        else:
            panel.paste(image)
        panels.append(panel)
    if candidate is None:
        stats = {"difference": None, "mean_max": None, "pixels_over_16": None}
    else:
        red, green, blue = ImageChops.difference(*panels).split()
        delta = ImageChops.lighter(red, ImageChops.lighter(green, blue))
        fade = delta.point(lambda n: 255 - min(n * 6, 255))
        panels.append(Image.merge("RGB", (Image.new("L", delta.size, 255), fade, fade)))
        histogram = delta.histogram()
        stats = {"difference": "raw maximum channel x6",
                 "mean_max": sum(v * n for v, n in enumerate(histogram)) / (WIDTH * height),
                 "pixels_over_16": sum(histogram[17:])}
    result = Image.new("RGB", (WIDTH * len(panels), height + 56), "white")
    draw = ImageDraw.Draw(result)
    try:
        font = ImageFont.truetype("DejaVuSans.ttf", 23)
    except OSError:
        font = ImageFont.load_default()
    for index, (label, panel) in enumerate(zip(labels, panels)):
        while draw.textlength(label, font=font) > WIDTH - 20:
            label = label.removesuffix("…")[:-1] + "…"
        draw.text((index * WIDTH + 10, 14), label, font=font, fill="black")
        result.paste(panel, (index * WIDTH, 56))
    if candidate is None:
        draw.multiline_text((WIDTH + 24, 84), textwrap.fill(conversion_error, width=85),
                            font=font, fill="black", spacing=6)
    return result, stats


def sha256(path):
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def replace_copy(path, destination):
    with tempfile.NamedTemporaryFile(dir=destination.parent, delete=False) as stage:
        temporary = Path(stage.name)
    try:
        shutil.copy2(path, temporary)
        temporary.replace(destination)
    finally:
        temporary.unlink(missing_ok=True)


def default_page(audit, latest_receipt):
    if audit.get("page_index") is not None:
        return audit["page_index"] + 1
    if latest_receipt is not None:
        try:
            last = json.loads(latest_receipt.read_text())
        except (FileNotFoundError, ValueError):
            return 1
        if isinstance(last, dict) and last.get("configuration_id") == audit["configuration_id"]:
            page = last.get("page")
            if type(page) is int and page > 0:
                return page
    return 1


def progress_link(path, progress):
    path = path.resolve()
    target = str(path) if path.is_relative_to("/tmp") else os.path.relpath(path, progress.parent)
    return f"<{target}>" if any(char.isspace() or char in "()" for char in target) else target


def update_current_configuration(audit, receipt, task, progress, record):
    notes = task.with_name("notes.md")
    evidence = (notes if notes.is_file() else Path(receipt["audit"])).resolve()
    label = "Case evidence" if notes.is_file() else "Case audit"
    row = (f"| Current configuration | {audit['corpus']} `{audit['file']}` · "
           f"`{receipt['configuration_id'][:8]}` · {receipt['profile']} "
           f"`{receipt['runtime_binary_sha256'][:8]}` {receipt['verdict']}. "
           f"[Latest comparison]({progress_link(Path(receipt['image']), progress)}) · "
           f"[Build and case]({progress_link(record, progress)}) · [{label}]({progress_link(evidence, progress)}) |")
    previous = progress.read_text()
    updated, count = re.subn(r"^\| Current configuration \|.*$", lambda _: row,
                             previous, flags=re.MULTILINE)
    if count != 1:
        raise ValueError(f"Expected one current configuration row in {progress}")
    # A fresh audit supersedes the historical symptom on a queued case.
    # Replace only a generated action for this exact case, so a more
    # specific investigation or the next case's handoff survives rechecks.
    case = f"{audit['corpus']} `{audit['file']}` · `{audit['configuration_id'][:8]}`"
    action = None
    if audit["verdict"] == "FAIL" and audit.get("diagnostic_kind"):
        page = audit.get("page_index")
        location = "" if page is None else f" on page {page + 1}"
        action = f"Investigate the {audit['diagnostic_kind']} difference{location} in {case}"
        counts = re.search(r"failing pages=[\d,-]+ \((\d+) of (\d+)\)", audit.get("message", ""))
        if audit["diagnostic_kind"] == "visible-output" and counts:
            failed, total = map(int, counts.groups())
            if total > 1:
                action = f"{total - failed} of {total} pages meet the visual gate. {action}"
    elif audit["verdict"] == "PASS":
        action = (
            f"Visually review the passing release for {case}"
            if receipt["profile"] == "release"
            else f"Verify the passing debug build in release for {case}"
        )
    if action:
        generated = (r"^(\| Next action \| )(?:\d+ of \d+ pages meet the visual gate\. )?"
                     r"(?:(?:Reproduce the recorded|Investigate the) "
                     r"[\w-]+ (?:difference|mismatch)(?: on page \d+)? in|Inspect the next queued failure in|"
                     r"Visually review the passing release for|"
                     r"Verify the passing debug build in release for) "
                     + re.escape(case) + r"(?=\. \[Repair queue\]\()")
        updated = re.sub(generated, lambda match: match[1] + action, updated, flags=re.MULTILINE)
    if previous != updated:
        with tempfile.NamedTemporaryFile(mode="w", dir=progress.parent, delete=False) as stage:
            stage.write(updated)
        path = Path(stage.name)
        try:
            shutil.copymode(progress, path)
            path.replace(progress)
        finally:
            path.unlink(missing_ok=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--task", type=Path, required=True)
    parser.add_argument("--output-dir", type=Path, required=True)
    parser.add_argument("--update-progress", action=argparse.BooleanOptionalAction, default=True,
                        help="publish the case, build and comparison together (default: enabled)")
    parser.add_argument("--profile", choices=("debug", "release"), default="release")
    parser.add_argument("--retained-build", type=Path,
                        help="use the release executable and SHA-256 from a retained checkpoint JSON")
    parser.add_argument("--page", type=int, help="one-based page, defaults to the reported page, then the last reviewed page of this configuration")
    args = parser.parse_args()
    if args.page is not None and args.page < 1:
        parser.error("--page must be at least 1")
    binary = ROOT / "target" / args.profile / "office_pdf_campaign"
    if args.retained_build:
        if args.profile != "release":
            parser.error("--retained-build requires the release profile")
        retained = json.loads(args.retained_build.read_text())
        binary = Path(retained["binary"]).resolve()
        if sha256(binary) != retained["binary_sha256"]:
            parser.error("retained executable differs from its checkpoint")
    out = args.output_dir.resolve()
    out.mkdir(parents=True, exist_ok=True)
    result, candidate = out / "audit.json", out / "candidate.pdf"
    task = args.task.resolve()
    task_data = json.loads(task.read_text())
    conversion = task_data["conversion"]
    binary_office = conversion["campaign_id"] == "office-binary-pdf-options-v2"
    reference_root = ROOT / ("corpus_legacy_pdf_conv" if binary_office else "corpus_pdf_conv")
    progress = DOCS / ("legacy-office-pdf.md" if binary_office else "corpus_pdf_conv.md")
    if args.update_progress:
        from office_pdf_checkpoint import verify_registered_task
        verify_registered_task(binary, task_data, reference_root / "plan.jsonl")
    subprocess.run([binary, "audit-one", "--task", task, "--result", result,
                    "--candidate", candidate, "--write-artifacts", "false"], cwd=ROOT, check=True)
    audit = json.loads(result.read_text())
    conversion_error = None
    if audit["verdict"] == "FAIL" and audit.get("diagnostic_kind") == "candidate-conversion" and not candidate.exists():
        candidate = None
        conversion_error = audit["message"]
    source = ROOT / "corpus" / audit["corpus"] / audit["file"]
    golden = reference_root / audit["corpus"] / conversion["output"]
    latest = Path("/tmp/ab.png")
    page = args.page or default_page(audit, latest.with_suffix(".json") if args.update_progress else None)
    generated_at = datetime.now(timezone.utc)

    def render(selected_page):
        return comparison(golden, candidate, selected_page, [
            f'Office | page {selected_page} | {source.name}',
            f'SDK | {args.profile} | {audit["verdict"]} | {generated_at:%Y-%m-%d %H:%M:%S UTC}',
            'Raw difference x6',
        ], conversion_error)

    try:
        image, stats = render(page)
    except MissingPageError:
        if args.page is not None or audit.get("page_index") is not None or page == 1:
            raise
        # A pagination repair can remove the extra page shown by the previous audit.
        page = 1
        image, stats = render(page)
    snapshot = out / "ab.png"
    image.save(snapshot)
    metadata = dict(renderer="PDFium", width=WIDTH, flags=FLAGS, background="white",
                    page=page, profile=args.profile,
                    verdict=audit["verdict"], configuration_id=audit["configuration_id"],
                    generated_at=generated_at.isoformat(), **stats)
    for name, path in [("task", task), ("audit", result), ("source", source), ("golden", golden), ("candidate", candidate),
                       ("runtime_binary", binary), ("image", snapshot)]:
        metadata[name] = str(path) if path is not None else None
        metadata[name + "_sha256"] = sha256(path) if path is not None else None
    record = out / "ab.json"
    record.write_text(json.dumps(metadata, indent=2) + "\n")
    if not args.update_progress:
        print(f'{audit["verdict"]} {source.name}, page {page}, {args.profile}: {snapshot}')
        return
    with latest.with_suffix(".lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        replace_copy(snapshot, latest)
        replace_copy(record, latest.with_suffix(".json"))
        update_current_configuration(audit, metadata, task, progress, record)
    print(f'{audit["verdict"]} {source.name}, page {page}, {args.profile}: /tmp/ab.png ({snapshot})')


if __name__ == "__main__":
    main()
