"""Render a run-scoped HTML overview of Criterion results."""
from html import escape
import json
import math
import os
from pathlib import Path
from urllib.parse import quote


def _read_json(path):
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except json.JSONDecodeError as error:
        raise ValueError(f"Invalid JSON in {path}: {error}") from error


def _text(value, fallback="Unavailable"):
    return value if isinstance(value, str) and value else fallback


def _command_output(value):
    if not isinstance(value, dict):
        return "Unavailable"
    output = value.get("output")
    if not isinstance(output, str) or not output:
        return "Unavailable"
    return output.splitlines()[0]


def _number(value):
    if isinstance(value, (int, float)) and math.isfinite(value):
        return float(value)
    return None


def _format_latency(estimates):
    if not isinstance(estimates, dict):
        return "Unavailable"
    estimate = estimates.get("slope")
    if not isinstance(estimate, dict):
        estimate = estimates.get("mean")
    if not isinstance(estimate, dict):
        return "Unavailable"

    point = _number(estimate.get("point_estimate"))
    interval = estimate.get("confidence_interval")
    if point is None or not isinstance(interval, dict):
        return "Unavailable"
    lower = _number(interval.get("lower_bound"))
    upper = _number(interval.get("upper_bound"))
    if lower is None or upper is None:
        return "Unavailable"

    magnitude = abs(point)
    if magnitude >= 1_000_000_000:
        factor, unit = 1_000_000_000, "s"
    elif magnitude >= 1_000_000:
        factor, unit = 1_000_000, "ms"
    elif magnitude >= 1_000:
        factor, unit = 1_000, "us"
    elif 0 < magnitude < 1:
        factor, unit = 0.001, "ps"
    else:
        factor, unit = 1, "ns"

    confidence = _number(interval.get("confidence_level"))
    confidence_label = f" ({confidence:.0%} CI)" if confidence is not None else ""
    return (
        f"{point / factor:.3g} {unit} "
        f"[{lower / factor:.3g}, {upper / factor:.3g}]{confidence_label}"
    )


def _relative_href(root, path):
    try:
        relative = path.relative_to(root)
    except ValueError:
        return None
    return quote(relative.as_posix(), safe="/._-")


def _file_link(root, path, label):
    href = _relative_href(root, path)
    if href is None or not path.is_file():
        return escape(label)
    return f'<a href="{escape(href, quote=True)}">{escape(label)}</a>'


def _workflow_url(metadata):
    actions = metadata.get("github_actions")
    if not isinstance(actions, dict):
        return None
    server = actions.get("server_url")
    repository = actions.get("repository")
    run_id = actions.get("run_id")
    if not all(isinstance(value, str) and value for value in (server, repository, run_id)):
        return None
    return (
        f"{server.rstrip('/')}/{quote(repository, safe='/')}/actions/runs/"
        f"{quote(run_id, safe='')}"
    )


def _workload_name(identity):
    for key in ("full_id", "title"):
        value = identity.get(key)
        if isinstance(value, str) and value:
            return value
    parts = [
        identity.get("group_id"),
        identity.get("function_id"),
        identity.get("value_str"),
    ]
    return " / ".join(part for part in parts if isinstance(part, str) and part)


def add_shared_criterion_entries(run_criterion, shared_criterion):
    run_criterion = Path(run_criterion)
    shared_criterion = Path(shared_criterion)
    index_path = shared_criterion / "report" / "index.html"
    if not index_path.is_file():
        return

    entries = []
    seen = set()
    for benchmark_file in sorted(
        path for path in run_criterion.rglob("benchmark.json")
        if path.parent.name == "new"
    ):
        identity = _read_json(benchmark_file)
        if not isinstance(identity, dict):
            raise ValueError(f"Expected a JSON object in {benchmark_file}")
        case_dir = benchmark_file.parent.parent
        source_report = case_dir / "report" / "index.html"
        shared_report = (
            shared_criterion / case_dir.relative_to(run_criterion) / "report" / "index.html"
        )
        if not source_report.is_file() or not shared_report.is_file():
            continue
        relative = Path(os.path.relpath(shared_report, start=index_path.parent))
        href = quote(relative.as_posix(), safe="/._-")
        if href in seen:
            continue
        seen.add(href)
        entries.append((href, _workload_name(identity) or "Unnamed Criterion workload"))

    if not entries:
        return

    start_marker = "<!-- cordial-criterion-run-links:start -->"
    end_marker = "<!-- cordial-criterion-run-links:end -->"
    content = index_path.read_text(encoding="utf-8")
    has_start = start_marker in content
    has_end = end_marker in content
    if has_start != has_end:
        raise ValueError(f"Incomplete generated link section in {index_path}")

    if has_start:
        start = content.index(start_marker)
        end = content.index(end_marker, start + len(start_marker)) + len(end_marker)
        block = content[start:end]
        additions = [
            (href, name) for href, name in entries
            if f'href="{escape(href, quote=True)}"' not in block
        ]
        if not additions:
            return
        list_end = block.rfind("</ul>")
        if list_end == -1:
            raise ValueError(f"Missing workload list in generated section in {index_path}")
        rendered = "".join(
            f'<li><a href="{escape(href, quote=True)}">{escape(name)}</a></li>\n'
            for href, name in additions
        )
        block = block[:list_end] + rendered + block[list_end:]
        content = content[:start] + block + content[end:]
    else:
        rendered = "".join(
            f'<li><a href="{escape(href, quote=True)}">{escape(name)}</a></li>\n'
            for href, name in entries
        )
        block = (
            f"{start_marker}\n"
            '<section id="cordial-benchmark-reports">\n'
            "<h2>Additional benchmark reports</h2>\n<ul>\n"
            f"{rendered}</ul>\n</section>\n"
            f"{end_marker}"
        )
        body_end = content.lower().rfind("</body>")
        if body_end == -1:
            raise ValueError(f"Missing closing body tag in {index_path}")
        content = content[:body_end] + block + "\n" + content[body_end:]

    index_path.write_text(content, encoding="utf-8")


def _target_rows(metadata):
    runs = metadata.get("runs")
    if not isinstance(runs, list):
        runs = []
    pending = {}
    for record in runs:
        if isinstance(record, dict):
            pending[(record.get("package"), record.get("bench"))] = record

    planned = metadata.get("planned_targets")
    if not isinstance(planned, list):
        planned = []
    rows = []
    for target in planned:
        if not isinstance(target, dict):
            continue
        key = (target.get("package"), target.get("bench"))
        record = pending.pop(key, {})
        name = "/".join(part for part in key if isinstance(part, str) and part)
        rows.append((name, record))
    for record in pending.values():
        name = "/".join(
            part for part in (record.get("package"), record.get("bench"))
            if isinstance(part, str) and part
        )
        rows.append((name, record))
    return rows


def generate_report(run_dir):
    run_dir = Path(run_dir)
    metadata_path = run_dir / "metadata.json"
    metadata = _read_json(metadata_path)
    if not isinstance(metadata, dict):
        raise ValueError(f"Expected a JSON object in {metadata_path}")

    criterion_dir = run_dir / "criterion"
    cases = []
    if criterion_dir.is_dir():
        benchmark_files = sorted(
            path for path in criterion_dir.rglob("benchmark.json")
            if path.parent.name == "new"
        )
        for benchmark_file in benchmark_files:
            identity = _read_json(benchmark_file)
            if not isinstance(identity, dict):
                raise ValueError(f"Expected a JSON object in {benchmark_file}")
            estimates_file = benchmark_file.parent / "estimates.json"
            estimates = _read_json(estimates_file) if estimates_file.is_file() else None
            case_dir = benchmark_file.parent.parent
            report_file = case_dir / "report" / "index.html"
            samples_file = benchmark_file.parent / "sample.json"
            cases.append(
                (
                    _workload_name(identity) or "Unnamed Criterion workload",
                    _format_latency(estimates),
                    benchmark_file,
                    report_file,
                    estimates_file,
                    samples_file,
                )
            )

    config = metadata.get("configuration")
    if not isinstance(config, dict):
        config = {}
    github = metadata.get("github_actions")
    if not isinstance(github, dict):
        github = {}
    runner_parts = [
        github.get("runner_os"),
        github.get("runner_arch"),
        github.get("runner_name"),
        metadata.get("platform"),
        metadata.get("machine"),
    ]
    runner = " / ".join(
        value for value in runner_parts if isinstance(value, str) and value
    ) or "Unavailable"
    job = github.get("job")
    if isinstance(job, str) and job:
        runner = f"{job}: {runner}"

    action_url = _workflow_url(metadata)
    action_link = (
        f'<a href="{escape(action_url, quote=True)}">Workflow run and artifacts</a>'
        if action_url else "Unavailable outside GitHub Actions"
    )
    root_report = criterion_dir / "report" / "index.html"
    links = [
        _file_link(run_dir, root_report, "Criterion overview"),
        _file_link(run_dir, metadata_path, "Run metadata"),
    ]
    if action_url:
        links.append(action_link)

    case_rows = []
    for name, latency, benchmark_file, report_file, estimates_file, samples_file in cases:
        case_links = [
            _file_link(run_dir, report_file, "HTML"),
            _file_link(run_dir, estimates_file, "estimates.json"),
            _file_link(run_dir, benchmark_file, "benchmark.json"),
        ]
        if samples_file.is_file():
            case_links.append(_file_link(run_dir, samples_file, "sample.json"))
        case_rows.append(
            "<tr>"
            f"<td>{escape(name)}</td>"
            f"<td>{escape(latency)}</td>"
            f"<td>{' · '.join(case_links)}</td>"
            "</tr>"
        )
    if not case_rows:
        case_rows.append(
            '<tr><td colspan="3" class="empty">'
            "No Criterion measurements were recorded for this run."
            "</td></tr>"
        )

    target_rows = []
    for name, record in _target_rows(metadata):
        status = _text(record.get("status"), "not run")
        log_name = record.get("log")
        log_link = "Unavailable"
        if isinstance(log_name, str):
            log_path = run_dir / log_name
            if not Path(log_name).is_absolute() and ".." not in Path(log_name).parts:
                log_link = _file_link(run_dir, log_path, "Log")
        target_rows.append(
            "<tr>"
            f"<td>{escape(name or 'Unknown target')}</td>"
            f"<td>{escape(status)}</td>"
            f"<td>{log_link}</td>"
            "</tr>"
        )
    if not target_rows:
        target_rows.append(
            '<tr><td colspan="3" class="empty">No benchmark targets were recorded.</td></tr>'
        )

    package_value = config.get("packages")
    packages = (
        ", ".join(value for value in package_value if isinstance(value, str))
        if isinstance(package_value, list) else "Unavailable"
    )
    report_note = metadata.get("report_note")
    report_note_html = (
        f"<p class=\"note\">{escape(report_note)}</p>"
        if isinstance(report_note, str) and report_note else ""
    )
    html = f"""<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Benchmark report</title>
<style>
:root {{ color-scheme: light; font: 16px/1.5 system-ui, sans-serif; color: #1f2937; background: #f3f6fa; }}
body {{ max-width: 1120px; margin: 0 auto; padding: 2rem 1.25rem; }}
h1, h2 {{ color: #102a43; line-height: 1.2; }}
h1 {{ margin-bottom: .35rem; }}
.subtitle, .note, .empty {{ color: #52606d; }}
.card {{ background: #fff; border: 1px solid #d9e2ec; border-radius: 10px; margin: 1.25rem 0; padding: 1rem 1.25rem; }}
.meta {{ display: grid; grid-template-columns: repeat(auto-fit, minmax(220px, 1fr)); gap: .8rem 1.5rem; }}
.meta dt {{ color: #52606d; font-size: .85rem; }}
.meta dd {{ margin: .15rem 0 0; overflow-wrap: anywhere; }}
table {{ width: 100%; border-collapse: collapse; }}
th, td {{ padding: .65rem .55rem; border-bottom: 1px solid #e4eaf0; text-align: left; vertical-align: top; }}
th {{ color: #334e68; font-size: .9rem; }}
a {{ color: #0969da; }}
a:focus, a:hover {{ text-decoration-thickness: 2px; }}
.links {{ display: flex; flex-wrap: wrap; gap: 1rem; }}
.status {{ font-weight: 650; }}
@media (max-width: 680px) {{ body {{ padding: 1rem .6rem; }} .card {{ padding: .8rem; overflow-x: auto; }} }}
</style>
</head>
<body>
<header>
<h1>Benchmark report</h1>
<p class="subtitle">Run status: <span class="status">{escape(_text(metadata.get("status")))}</span>
&nbsp;|&nbsp; Packages: {escape(packages)}</p>
</header>
<section class="card" aria-labelledby="run-details">
<h2 id="run-details">Run details</h2>
<dl class="meta">
<div><dt>Commit</dt><dd>{escape(_command_output(metadata.get("commit")))}</dd></div>
<div><dt>Recorded (UTC)</dt><dd>{escape(_text(metadata.get("recorded_at_utc")))}</dd></div>
<div><dt>Finished (UTC)</dt><dd>{escape(_text(metadata.get("finished_at_utc")))}</dd></div>
<div><dt>Rust</dt><dd>{escape(_command_output(metadata.get("rustc")))}</dd></div>
<div><dt>Cargo</dt><dd>{escape(_command_output(metadata.get("cargo")))}</dd></div>
<div><dt>Runner</dt><dd>{escape(runner)}</dd></div>
<div><dt>Large / RSpace / Smoke</dt><dd>{escape(str(config.get("large", "unknown")))} /
{escape(str(config.get("rspace", "unknown")))} / {escape(str(config.get("smoke", "unknown")))}</dd></div>
</dl>
<p class="links">{' &nbsp;|&nbsp; '.join(links)}</p>
{report_note_html}
</section>
<section class="card" aria-labelledby="latencies">
<h2 id="latencies">Criterion workloads</h2>
<table>
<thead><tr><th>Workload</th><th>Typical latency / confidence interval</th><th>Details</th></tr></thead>
<tbody>{''.join(case_rows)}</tbody>
</table>
</section>
<section class="card" aria-labelledby="targets">
<h2 id="targets">Benchmark targets</h2>
<table>
<thead><tr><th>Package / target</th><th>Status</th><th>Output</th></tr></thead>
<tbody>{''.join(target_rows)}</tbody>
</table>
</section>
<p class="subtitle">{action_link}</p>
</body>
</html>
"""
    report_path = run_dir / "report.html"
    report_path.write_text(html, encoding="utf-8")
    return report_path
