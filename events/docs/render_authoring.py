"""Render authoring (default) or kazimir-acceptance with Markdown-It and WeasyPrint."""
import argparse
from pathlib import Path

from markdown_it import MarkdownIt
from weasyprint import HTML

docs = Path(__file__).resolve().parent
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("guide", nargs="?", default="authoring", choices=["authoring", "kazimir-acceptance"])
guide = parser.parse_args().guide
body = MarkdownIt().enable("table").render((docs / f"{guide}.md").read_text(encoding="utf-8"))
# Match the Markdown chapter link in the paginated edition.
body = body.replace("<h2>8. Event triggers</h2>", '<h2 id="8-event-triggers">8. Event triggers</h2>')
body = body.replace("<h2>9. Edit a vanilla event</h2>", '<h2 id="9-edit-a-vanilla-event">9. Edit a vanilla event</h2>')
body = body.replace("<h2>10. Author a custom Tarkhan</h2>", '<h2 id="10-author-a-custom-tarkhan">10. Author a custom Tarkhan</h2>')
css = """
@page { size:A4; margin:17mm 17mm 18mm;
 @top-left { content:"HIGHFLEET  /  AUTHORING"; font:8pt sans-serif; color:#405967 }
 @bottom-right { content:counter(page); font:9pt sans-serif; color:#405967 } }
body {font:10.5pt/1.44 "DejaVu Sans",sans-serif; color:#202c32}
h1,h2,h3 {color:#174956; line-height:1.18; break-after:avoid}
h1 {font-size:24pt} h2 {font-size:17pt} h3 {font-size:13pt}
pre,blockquote {background:#f0f4f4; padding:8pt; margin:8pt 0; border-left:2pt solid #639092}
pre {font-size:8.6pt; line-height:1.3; white-space:pre-wrap; overflow-wrap:anywhere; break-inside:avoid}
code {font-family:"DejaVu Sans Mono"; font-size:.91em; overflow-wrap:anywhere}
li {margin-bottom:3pt} a {color:#22586c} hr {border:0}
table {border-collapse:collapse; width:100%; font-size:9pt; table-layout:fixed}
th,td {padding:4pt; vertical-align:top; text-align:left; border-bottom:.5pt solid #ccd8da}
thead {background:#e4edef} tr {break-inside:avoid}
"""
title = "Authoring Events with Highfleet-Events"
if guide == "kazimir-acceptance":
    title = "Kazimir: spawn acceptance checklist"
    css = css.replace("HIGHFLEET  /  AUTHORING", "HIGHFLEET  /  ACCEPTANCE")
    css += "\nbody {font-size:10pt; line-height:1.36} h1 {font-size:21pt} th:first-child {width:23%}"
HTML(string=f"<html lang='en'><meta charset='utf-8'><title>{title}</title>"
            f"<style>{css}</style><body>{body}</body></html>",
     base_url=str(docs)).write_pdf(docs / f"{guide}.pdf")
