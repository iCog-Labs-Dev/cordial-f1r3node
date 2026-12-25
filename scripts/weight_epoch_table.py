"""Turn the weight_epoch benchmark log into Markdown tables."""
import re

LOG = "cordial-f1r3node-adapter-weight_epoch.log"
MS = {"ps": 1e-9, "ns": 1e-6, "µs": 1e-3, "us": 1e-3, "ms": 1.0, "s": 1e3}


def parse(lines):
    """Return {section: {setup: {column: milliseconds}}} in run order."""
    tables, case = {}, None
    for line in lines:
        if line.startswith("weight_epoch/"):
            case = line.split()[0]
        # Criterion prints: time: [low middle high]. Keep the middle value.
        found = re.search(r"time:\s+\[\S+ \S+ (\S+) (\S+) ", line)
        if not (found and case):
            continue
        _, group, *column, setup = case.rstrip(":").split("/")
        column, section = column[-1], group
        setup = setup.removesuffix("_unsigned")
        waves = re.search(r"_w(\d+)$", setup)
        if waves:
            setup = setup[: waves.start()]
            kind = "core cache" if "ordering_reference" in case else "ordering"
            section = f"{kind}, {waves[1]} extra waves"
        value = float(found[1]) * MS[found[2]]
        tables.setdefault(section, {}).setdefault(setup, {})[column] = value
        case = None
    return tables


def markdown(tables):
    out = ["# weight_epoch results", "", "Middle estimates in milliseconds."]
    for section, rows in tables.items():
        columns = list(dict.fromkeys(c for row in rows.values() for c in row))
        out += ["", f"## {section}", "",
                "| setup | " + " | ".join(columns) + " |",
                "| --- |" + " ---: |" * len(columns)]
        for setup, row in rows.items():
            cells = [f"{row[c]:.4g}" if c in row else "-" for c in columns]
            out.append(f"| {setup} | " + " | ".join(cells) + " |")
    return "\n".join(out) + "\n"


def chart(title, values):
    """One horizontal bar per setup, longest bar = slowest."""
    top = max(values.values()) or 1
    height = 34 + 22 * len(values)
    svg = [f"<svg width='640' height='{height}'>",
           f"<text x='0' y='18' font-weight='bold'>{title} (ms)</text>"]
    for i, (setup, value) in enumerate(values.items()):
        y, width = 30 + 22 * i, 380 * value / top
        svg += [f"<text x='170' y='{y + 13}' text-anchor='end'>{setup}</text>",
                f"<rect x='178' y='{y}' width='{width:.1f}' height='17' fill='#4477aa'/>",
                f"<text x='{184 + width:.1f}' y='{y + 13}'>{value:.4g}</text>"]
    return "".join(svg) + "</svg>"


def write_index(output):
    """Write output/index.html: one bar chart per measurement, in one file."""
    log = output / LOG
    if not log.exists():
        return
    tables = parse(log.read_text(encoding="utf-8", errors="replace").splitlines())
    html = ["<!doctype html><meta charset='utf-8'><title>weight_epoch results</title>",
            "<style>body{font:13px sans-serif;margin:2em}svg{display:block;"
            "margin:1em 0}summary{font-size:1.3em;margin:1em 0;cursor:pointer}</style>",
            "<h1>weight_epoch results</h1>",
            "<p>Shorter is faster. Each chart has its own scale. "
            "Click a heading to open it.</p>"]
    for section in sorted(tables, key=lambda name: name != "end_to_end"):
        rows = tables[section]
        state = " open" if section == "end_to_end" else ""
        html.append(f"<details{state}><summary>{section}</summary>")
        for column in dict.fromkeys(c for row in rows.values() for c in row):
            values = {setup: row[column] for setup, row in rows.items() if column in row}
            html.append(chart(column, values))
        html.append("</details>")
    (output / "index.html").write_text("\n".join(html), encoding="utf-8")

def write(output):
    """Write output/weight_epoch_tables.md if this run measured weight_epoch."""
    log = output / LOG
    if not log.exists():
        return
    tables = parse(log.read_text(encoding="utf-8", errors="replace").splitlines())
    if not tables:
        return
    text = markdown(tables)
    (output / "weight_epoch_tables.md").write_text(text, encoding="utf-8")
    print(text)