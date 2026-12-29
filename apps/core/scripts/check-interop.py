"""Generate real documents with independent writers, then read Skaf's output back."""
import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
from zipfile import ZipFile

from lxml import etree
from docx import Document
from openpyxl import Workbook, load_workbook
from PIL import Image
from pptx import Presentation
from pptx.util import Inches
import pymupdf
from reportlab.pdfgen import canvas


def fixtures(root):
    pdf = canvas.Canvas(str(root / "input.pdf"))
    for page in (1, 2):
        pdf.drawString(72, 680, f"Skaf record {page}")
        pdf.showPage()
    pdf.save()
    doc = Document()
    doc.add_heading("Quarterly report", 1)
    doc.add_paragraph().add_run("Margin notes").bold = True
    doc.add_table(rows=1, cols=2).cell(0, 1).text = "Subtotal"
    doc.save(root / "input.docx")
    deck = Presentation()
    first = deck.slides.add_slide(deck.slide_layouts[0])
    first.shapes.title.text = "Original title"
    first.placeholders[1].text = "Keep subtitle"
    box = first.shapes.add_textbox(Inches(2), Inches(3), Inches(2), Inches(0.5))
    box.name, box.text = "Move me", "Original box"
    picture = root / "square.png"
    Image.new("RGB", (64, 32), "blue").save(picture)
    first.shapes.add_picture(str(picture), Inches(1), Inches(1))
    deck.slides.add_slide(deck.slide_layouts[1]).shapes.title.text = "Slide two"
    deck.save(root / "input.pptx")
    book = Workbook()
    sheet = book.active
    sheet.title = "Sales"
    sheet["A1"], sheet["B1"], sheet["A10"] = 2, "=A1*2", 90
    sheet["A1"].number_format = "0.00"
    sheet["D1"] = "=UNSUPPORTED(A1)"
    sheet["E1"] = "=A1+1"
    book.create_sheet("Totals")["A1"] = "=SUM(Sales!A1:A10)"
    book.save(root / "uncached.xlsx")
    with ZipFile(root / "uncached.xlsx") as source, ZipFile(root / "input.xlsx", "w") as out:
        for part in source.namelist():
            data = source.read(part)
            if part == "xl/worksheets/sheet1.xml":
                for expr, cache in [(b"A1*2", b"4"), (b"UNSUPPORTED(A1)", b"88"), (b"A1+1", b"99")]:
                    formula = b"<f>" + expr + b"</f>"
                    data = data.replace(formula + b"<v></v>", formula + b"<v>" + cache + b"</v>")
                    assert formula + b"<v>" + cache + b"</v>" in data
            out.writestr(part, data)


FORMULA_TOLERANCE = 128 * sys.float_info.epsilon


def check_uncached_formulas(source, root, call):
    """Recalculate every POI formula from inputs, then check its saved type and value."""
    expected = {}
    uncached = root / "no-results.xlsx"
    with ZipFile(source) as original, ZipFile(uncached, "w") as out:
        for part in original.namelist():
            data = original.read(part)
            if part.startswith("xl/worksheets/sheet") and part.endswith(".xml"):
                sheet = etree.fromstring(data)
                for formula in sheet.iterfind(".//{*}c/{*}f"):
                    cell = formula.getparent()
                    value = cell.find("{*}v")
                    assert value is not None
                    expected[part, cell.get("r")] = (cell.get("t", "n"), value.text or "")
                    cell.remove(value)
                    cell.attrib.pop("t", None)
                data = etree.tostring(sheet)
            out.writestr(part, data)
    total = len(expected)
    assert total == 1295
    rounded = edited = 0
    largest_delta = 0.0
    report = call("workbook_verify", path=uncached.name)
    assert report["missing_cache"] == len(expected) and report["unevaluated"] == 0, report
    # Change an unused input to force a new package with freshly computed caches.
    call("workbook_set_cell", path=uncached.name, output="recalculated.xlsx",
         sheet=4, row=100, column=26, value=37)
    with ZipFile(root / "recalculated.xlsx") as saved:
        for part in sorted({key[0] for key in expected}):
            for formula in etree.fromstring(saved.read(part)).iterfind(".//{*}c/{*}f"):
                cell = formula.getparent()
                key = part, cell.get("r")
                kind, target = expected.pop(key)
                assert kind == cell.get("t", "n"), key
                value = cell.find("{*}v")
                assert value is not None, key
                actual = value.text or ""
                if kind == "n":
                    x, y = float(target), float(actual)
                    assert math.isclose(x, y, rel_tol=FORMULA_TOLERANCE), (key, target, actual)
                    if x != y:
                        rounded += 1
                        largest_delta = max(largest_delta, abs(x - y) / max(abs(x), abs(y)))
                else:
                    assert target == actual, (key, target, actual)
        assert not expected, list(expected)[:10]

    # Change actual precedents. Read the new results with an independent reader.
    for sheet, row, value, checks in [
        (1, 9, 4, {"D740": 4, "E740": 4, "D83": -4, "G23": 5.10001}),
        (2, 6, 0, {"H6": -13440}),
        (3, 2, 102, {"G2": -102, "G15": -4}),
    ]:
        output = f"changed-{sheet}.xlsx"
        call("workbook_set_cell", path=source.name, output=output, sheet=sheet, row=row,
             column=2, value=value)
        changed = load_workbook(root / output, data_only=True).worksheets[sheet - 1]
        for cell, target in checks.items():
            assert math.isclose(changed[cell].value, target, rel_tol=FORMULA_TOLERANCE), (
                changed.title, cell, changed[cell].value, target)
            edited += 1
    return {"exact": total - rounded, "within_roundoff": rounded,
            "max_relative_difference": largest_delta, "edited_results_checked": edited}


def check_samples(data, root, call):
    """Treat the pinned Apache POI inputs as data only. Never start Office."""
    sample = data / "hmef/quick-contents/quick.pdf"
    (root / sample.name).write_bytes(sample.read_bytes())
    with pymupdf.open(sample) as pdf:
        assert call("pdf_info", path=sample.name)["pages"] == len(pdf) == 1

    for name in ("SampleShow", "sample", "shapes", "text-highlight"):
        source = data / "slideshow" / (name + ".pptx")
        (root / source.name).write_bytes(source.read_bytes())
        result = "edited-" + source.name
        assert call("slides_layout", path=source.name, page=1)["shapes"]
        call("slides_set_paragraph", path=source.name, output=result, page=1, paragraph=1, text="New heading")
        after = Presentation(root / result)
        assert len(after.slides) == len(Presentation(source).slides)
        assert any(s.has_text_frame and "New heading" in s.text for s in after.slides[0].shapes)
        with ZipFile(source) as before, ZipFile(root / result) as saved:
            assert set(before.namelist()) == set(saved.namelist())
            assert [p for p in before.namelist() if before.read(p) != saved.read(p)] == ["ppt/slides/slide1.xml"]

    for name in ("SimpleMultiCell", "SimpleNormal", "SimpleStrict", "SimpleScatterChart", "SimpleWithComments"):
        source = data / "spreadsheet" / (name + ".xlsx")
        (root / source.name).write_bytes(source.read_bytes())
        result = "edited-" + source.name
        call("workbook_set_cell", path=source.name, output=result, sheet=1, row=12, column=5, value=37)
        assert call("workbook_cell", path=result, sheet=1, row=12, column=5)["value"] == "37"
        with ZipFile(source) as before, ZipFile(root / result) as saved:
            assert set(before.namelist()) == set(saved.namelist())
            for part in before.namelist():
                if part.startswith(("xl/charts/", "xl/comments", "xl/drawings/")):
                    assert before.read(part) == saved.read(part)
        if name != "SimpleStrict":  # openpyxl does not read Strict SpreadsheetML.
            assert load_workbook(root / result).worksheets[0]["E12"].value == 37
        if name in ("SimpleNormal", "SimpleStrict"):
            report = call("workbook_verify", path=result)
            assert report["matched"] == 2 and report["different"] == 0

    source = data / "spreadsheet/FormulaEvalTestData_Copy.xlsx"
    (root / source.name).write_bytes(source.read_bytes())
    report = call("workbook_verify", path=source.name)
    assert report["matched"] == 1295, report
    assert report["different"] == report["unevaluated"] == report["missing_cache"] == 0, report
    uncached = check_uncached_formulas(source, root, call)
    return {"files": 11, "formula_fixture": report, "uncached": uncached}


def check_word_session(root):
    source = root / "session.docx"
    result = root / "session-results"
    fixture = Document()
    fixture.add_paragraph().add_run("Interoperability heading").bold = True
    fixture.add_paragraph("Word fixture 01234: Café — 東京 — العربية")
    table = fixture.add_table(rows=2, cols=2)
    table.cell(1, 1).text = "Last cell"
    fixture.add_paragraph("After table")
    fixture.save(source)
    env = dict(os.environ, SKAF_WORD_INPUT=str(source), SKAF_WORD_OUTPUT=str(result))
    subprocess.run(
        ["cargo", "test", "--locked", "-p", "skaf-docs", "--test", "word_interop",
         "--", "--ignored", "--exact", "generate_word_interop_outputs"],
        cwd=Path(__file__).resolve().parents[1], env=env, check=True, timeout=600,
    )
    edited = Document(result / "word-edited.docx")
    assert edited.paragraphs[-1].text == "Edited by Skaf — ñ Ω"
    assert edited.tables[0].cell(1, 1).text == "Last cell"
    reviewed = Document(result / "skaf-reviewed.docx")
    assert reviewed.paragraphs[1].text == "Alpha delta"
    assert len(reviewed.inline_shapes) == 1 and len(reviewed.comments) == 1
    with pymupdf.open(result / "skaf-reference.pdf") as exported:
        assert len(exported) == 1
    return True


def run(bin_dir, root, poi, word_session):
    def exe(name):
        return bin_dir / (name + (".exe" if os.name == "nt" else ""))

    def command(*args, data=""):
        result = subprocess.run(args, input=data.encode(), stdout=subprocess.PIPE, check=True, timeout=90)
        return result.stdout.decode()

    folders = ["--root", root, "--write-root", root]
    cli = exe("skaf-cli")

    def call(name, **args):
        return json.loads(command(cli, "run", "--engine", name, *folders, data=json.dumps(args)))

    def mcp(name, **args):
        requests = [
            dict(id=1, method="initialize", params=dict(protocolVersion="2025-06-18", capabilities={},
                                                       clientInfo=dict(name="interop", version="1"))),
            dict(method="notifications/initialized"),
            dict(id=2, method="tools/call", params=dict(name=name, arguments=args)),
        ]
        payload = "".join(json.dumps(dict(jsonrpc="2.0", **req)) + "\n" for req in requests)
        response = command(exe("skaf-mcp"), *folders, data=payload)
        return json.loads(response.splitlines()[-1])["result"]["structuredContent"]

    def originals():
        return {p.name: hashlib.sha256(p.read_bytes()).hexdigest() for p in root.glob("input.*")}

    timings = {}
    start = time.monotonic()
    fixtures(root)
    before = originals()
    command(exe("examples/interop"), root)
    timings["generate_and_roundtrip"] = time.monotonic() - start
    registry = json.loads(command(cli, "tools", "--engine", *folders))
    assert "workbook_set_range" in {entry["name"] for entry in registry}
    for tool, args in [
        ("pdf_info", dict(path="input.pdf")),
        ("docs_text", dict(path="input.docx")),
        ("slides_text", dict(path="input.pptx", page=1)),
        ("workbook_range", dict(path="input.xlsx", sheet=1, row=1, column=1, rows=10, columns=4)),
    ]:
        start = time.monotonic()
        value = call(tool, **args)
        assert mcp(tool, **args) == value, tool
        timings[tool] = time.monotonic() - start

    assert call("pdf_info", path="input.pdf")["pages"] == 2
    with pymupdf.open(root / "copy.pdf") as pdf:
        assert len(pdf) == 2
        for number, page in enumerate(pdf, 1):
            assert f"Skaf record {number}" in page.get_text()
    doc = Document(root / "copy.docx")
    assert doc.paragraphs[0].text == "Quarterly report"
    assert doc.paragraphs[1].runs[0].bold and doc.paragraphs[1].text == "Margin notes"
    assert doc.tables[0].cell(0, 1).text == "Subtotal"

    call("slides_set_paragraph", path="input.pptx", output="copy.pptx", page=1, paragraph=1, text="Revised")
    deck = Presentation(root / "copy.pptx")
    assert deck.slides[0].shapes.title.text == "Revised"
    assert deck.slides[0].placeholders[1].text == "Keep subtitle"
    assert deck.slides[1].shapes.title.text == "Slide two"
    shapes = Presentation(root / "layout.pptx").slides[0].shapes
    assert next(s for s in shapes if s.name == "Move me").left == Inches(1)
    assert any(s.has_text_frame and s.text == "Added by Skaf" for s in shapes)
    for name in ("copy.pptx", "layout.pptx"):
        with ZipFile(root / name) as out, ZipFile(root / "input.pptx") as source:
            for part in ["ppt/slides/slide2.xml", "ppt/media/image1.png"]:
                assert out.read(part) == source.read(part)

    layout = call("slides_layout", path="input.pptx", page=1)
    assert layout["units"] == "EMU"
    box = next(s for s in layout["shapes"] if s["name"] == "Move me")
    position = dict(page=1, x=914400, y=box["y"], width=box["width"], height=box["height"])
    call("slides_set_shape", path="input.pptx", output="moved.pptx", shape=box["shape"], **position)
    call("slides_insert_text_box", path="moved.pptx", output="inserted.pptx", text="CLI text box", **position)
    shapes = Presentation(root / "inserted.pptx").slides[0].shapes
    assert next(s for s in shapes if s.name == "Move me").left == Inches(1)
    assert any(s.has_text_frame and s.text == "CLI text box" for s in shapes)

    report = call("workbook_verify", path="input.xlsx")
    assert report["matched"] == report["different"] == report["unevaluated"] == report["missing_cache"] == 1
    assert report["mismatches"] == [dict(sheet=1, row=1, column=5, saved="99", calculated="3")]
    args = dict(path="input.xlsx", sheet=1, row=1, column=1)
    preview = call("workbook_rows", path="input.xlsx", sheet=1)
    assert preview["row_numbers"] == [1, 10]
    cells = call("workbook_range", rows=10, columns=4, **args)["cells"]
    assert cells[0][3]["state"] == "cached" and cells[0][3]["value"] == "88"
    assert cells[8][0]["state"] == "blank" and cells[9][0]["value"] == "90"
    call("workbook_set_range", output="copy.xlsx", values=[[3], [5]], **args)
    copy = load_workbook(root / "copy.xlsx")
    cached = load_workbook(root / "copy.xlsx", data_only=True)
    assert copy.active["B1"].value == "=A1*2" and cached.active["B1"].value == 6
    assert copy.active["A1"].number_format == "0.00" and copy.active["A10"].value == 90
    assert cached["Totals"]["A1"].value == 98
    assert copy.active["D1"].value == "=UNSUPPORTED(A1)" and cached.active["D1"].value is None
    assert call("workbook_cell", path="copy.xlsx", sheet=1, row=1, column=4)["state"] == "unavailable"
    checked = mcp("workbook_verify", path="copy.xlsx")
    assert checked["matched"] == 3 and checked["different"] == 0
    assert originals() == before
    results = {"formats": ["PDF", "DOCX", "XLSX", "PPTX"], "seconds": timings, "originals_unchanged": True}
    if word_session:
        results["word_session"] = check_word_session(root)
    if poi:
        results["apache_poi"] = check_samples(poi, root, call)
    return results


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("bin_dir", type=Path)
    parser.add_argument("--report", type=Path)
    parser.add_argument("--word-session", action="store_true", help="Run the Docs controller edit and export test")
    parser.add_argument("--poi", type=Path, help="Pinned Apache POI test-data folder")
    args = parser.parse_args()
    if not __debug__:
        raise RuntimeError("Assertions must be enabled")
    with tempfile.TemporaryDirectory(prefix="skaf-interop-") as tmp:
        report = json.dumps(run(args.bin_dir.resolve(), Path(tmp), args.poi, args.word_session), indent=2)
        print(report)
        if args.report:
            args.report.write_text(report + "\n", encoding="utf-8")
