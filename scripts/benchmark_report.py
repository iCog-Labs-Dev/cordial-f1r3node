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


def _latency_measurement(estimates):
    if not isinstance(estimates, dict):
        return None
    estimate = estimates.get("slope")
    if not isinstance(estimate, dict):
        estimate = estimates.get("mean")
    if not isinstance(estimate, dict):
        return None

    point = _number(estimate.get("point_estimate"))
    interval = estimate.get("confidence_interval")
    if point is None or not isinstance(interval, dict):
        return None
    lower = _number(interval.get("lower_bound"))
    upper = _number(interval.get("upper_bound"))
    if lower is None or upper is None:
        return None
    return point, lower, upper, _number(interval.get("confidence_level"))


def _latency_scale(magnitude):
    magnitude = abs(magnitude)
    if magnitude >= 1_000_000_000:
        return 1_000_000_000, "s"
    elif magnitude >= 1_000_000:
        return 1_000_000, "ms"
    elif magnitude >= 1_000:
        return 1_000, "us"
    elif 0 < magnitude < 1:
        return 0.001, "ps"
    return 1, "ns"


def _format_latency_parts(measurement):
    if measurement is None:
        return "Unavailable", "Unavailable"
    point, lower, upper, confidence = measurement
    factor, unit = _latency_scale(point)
    confidence_label = f" ({confidence:.0%} CI)" if confidence is not None else ""
    return (
        f"{point / factor:.3g} {unit}",
        f"{lower / factor:.3g} - {upper / factor:.3g} {unit}{confidence_label}",
    )


def _format_latency(estimates):
    measurement = _latency_measurement(estimates)
    if measurement is None:
        return "Unavailable"
    point, lower, upper, confidence = measurement
    factor, unit = _latency_scale(point)
    confidence_label = f" ({confidence:.0%} CI)" if confidence is not None else ""
    return (
        f"{point / factor:.3g} {unit} "
        f"[{lower / factor:.3g}, {upper / factor:.3g}]{confidence_label}"
    )


def _format_axis_tick(value):
    if value >= 999.5:
        return f"{value:,.0f}"
    return f"{value:.3g}"


def _latency_chart(cases):
    measurements = [
        (case["name"], case["measurement"])
        for case in cases
        if case["measurement"] is not None
        and all(value > 0 for value in case["measurement"][:3])
        and case["measurement"][1] <= case["measurement"][2]
        and case["measurement"][1] <= case["measurement"][0] <= case["measurement"][2]
    ]
    if not measurements:
        return (
            '<p class="empty">No complete positive latency estimates are available to chart.</p>',
            False,
        )

    sorted_points = sorted(measurement[1][0] for measurement in measurements)
    factor, unit = _latency_scale(sorted_points[len(sorted_points) // 2])
    lower = min(measurement[1][1] for measurement in measurements) / factor
    upper = max(measurement[1][2] for measurement in measurements) / factor
    log_lower = math.log10(lower)
    log_upper = math.log10(upper)
    padding = max((log_upper - log_lower) * 0.08, 0.08)
    axis_min = 10 ** (log_lower - padding)
    axis_max = 10 ** (log_upper + padding)

    width = 1000
    plot_left = 340
    plot_right = 980
    plot_width = plot_right - plot_left
    row_height = 36
    top = 24
    axis_y = top + row_height * len(measurements)
    height = axis_y + 44

    def x_position(value):
        ratio = (math.log10(value / factor) - math.log10(axis_min)) / (
            math.log10(axis_max) - math.log10(axis_min)
        )
        return plot_left + ratio * plot_width

    exponent_min = math.floor(math.log10(axis_min))
    exponent_max = math.ceil(math.log10(axis_max))
    exponent_step = max(1, math.ceil((exponent_max - exponent_min) / 8))
    ticks = [
        10 ** exponent
        for exponent in range(exponent_min, exponent_max + 1, exponent_step)
        if axis_min <= 10 ** exponent <= axis_max
    ]
    if len(ticks) < 2:
        ticks = [axis_min, axis_max]

    chart = [
        f'<svg class="latency-chart" role="img" aria-labelledby="latency-chart-title '
        f'latency-chart-description" viewBox="0 0 {width} {height}" '
        'preserveAspectRatio="xMinYMin meet">',
        '<title id="latency-chart-title">Workload latency bars and confidence intervals</title>',
        '<desc id="latency-chart-description">Each horizontal bar ends at its estimated latency. '
        'Whiskers show confidence intervals. The horizontal axis is logarithmic and labeled in '
        f'{unit}; bars begin at the displayed axis minimum.</desc>',
    ]
    for tick in ticks:
        x = x_position(tick * factor)
        chart.append(
            f'<line class="chart-grid" x1="{x:.2f}" y1="{top - 8}" '
            f'x2="{x:.2f}" y2="{axis_y}" />'
        )
    for index, (name, measurement) in enumerate(measurements):
        point, interval_lower, interval_upper, confidence = measurement
        y = top + index * row_height + row_height / 2
        low_x = x_position(interval_lower)
        high_x = x_position(interval_upper)
        point_x = x_position(point)
        estimate_text, interval_text = _format_latency_parts(measurement)
        details = f"{estimate_text}; CI {interval_text}"
        label = name if len(name) <= 42 else name[:39] + "..."
        chart.extend([
            "<g>",
            f"<title>{escape(name)}: {escape(details)}</title>",
            f'<text class="chart-label" x="8" y="{y + 4:.2f}">{escape(label)}</text>',
            f'<rect class="chart-bar" x="{plot_left}" y="{y - 7:.2f}" '
            f'width="{max(0, point_x - plot_left):.2f}" height="14" rx="4" />',
            f'<line class="chart-whisker" x1="{low_x:.2f}" y1="{y:.2f}" '
            f'x2="{high_x:.2f}" y2="{y:.2f}" />',
            f'<line class="chart-whisker-cap" x1="{low_x:.2f}" y1="{y - 5:.2f}" '
            f'x2="{low_x:.2f}" y2="{y + 5:.2f}" />',
            f'<line class="chart-whisker-cap" x1="{high_x:.2f}" y1="{y - 5:.2f}" '
            f'x2="{high_x:.2f}" y2="{y + 5:.2f}" />',
            "</g>",
        ])
    chart.append(
        f'<line class="chart-axis" x1="{plot_left}" y1="{axis_y}" '
        f'x2="{plot_right}" y2="{axis_y}" />'
    )
    for tick in ticks:
        x = x_position(tick * factor)
        anchor = "middle"
        if math.isclose(tick, ticks[0]):
            anchor = "start"
        elif math.isclose(tick, ticks[-1]):
            anchor = "end"
        chart.append(
            f'<text class="chart-tick" text-anchor="{anchor}" x="{x:.2f}" '
            f'y="{axis_y + 19}">{_format_axis_tick(tick)}</text>'
        )
    chart.append(
        f'<text class="chart-axis-label" text-anchor="middle" x="{(plot_left + plot_right) / 2}" '
        f'y="{axis_y + 38}">Latency ({unit}, log scale)</text>'
    )
    chart.append("</svg>")
    return "".join(chart), True


def _status_class(status):
    classes = {
        "passed": "passed",
        "failed": "failed",
        "running": "running",
        "interrupted": "interrupted",
        "not run": "pending",
    }
    return classes.get(status.lower(), "unknown")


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
                {
                    "name": _workload_name(identity) or "Unnamed Criterion workload",
                    "measurement": _latency_measurement(estimates),
                    "benchmark_file": benchmark_file,
                    "report_file": report_file,
                    "estimates_file": estimates_file,
                    "samples_file": samples_file,
                }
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
    for case in cases:
        estimate, interval = _format_latency_parts(case["measurement"])
        case_links = [
            _file_link(run_dir, case["report_file"], "Detailed HTML"),
            _file_link(run_dir, case["estimates_file"], "Estimates JSON"),
            _file_link(run_dir, case["benchmark_file"], "Benchmark metadata"),
        ]
        if case["samples_file"].is_file():
            case_links.append(_file_link(run_dir, case["samples_file"], "Sample JSON"))
        case_rows.append(
            "<tr>"
            f"<td class=\"workload-name\">{escape(case['name'])}</td>"
            f"<td class=\"numeric\">{escape(estimate)}</td>"
            f"<td class=\"numeric\">{escape(interval)}</td>"
            f'<td><div class="artifact-links">{"".join(case_links)}</div></td>'
            "</tr>"
        )
    if not case_rows:
        case_rows.append(
            '<tr><td colspan="4" class="empty">'
            "No Criterion measurements were recorded for this run."
            "</td></tr>"
        )

    target_rows = []
    target_records = _target_rows(metadata)
    for name, record in target_records:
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
            f'<td><span class="status-badge status-{_status_class(status)}">'
            f"{escape(status)}</span></td>"
            f'<td>{log_link}</td>'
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
    run_status = _text(metadata.get("status"))
    passed_targets = sum(
        1 for _, record in target_records if record.get("status") == "passed"
    )
    run_status_badge = (
        f'<span class="status-badge status-{_status_class(run_status)}">'
        f"{escape(run_status)}</span>"
    )
    latency_chart, has_latency_chart = _latency_chart(cases)
    chart_note_html = (
        '<p class="chart-note">Bars end at estimated latency; whiskers show confidence '
        "intervals. The logarithmic scale starts at the chart minimum.</p>"
        if has_latency_chart else ""
    )
    html = f"""<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Benchmark report</title>
<style>
:root {{ color-scheme: light; font: 16px/1.5 system-ui, sans-serif; color: #182b3a; background: #f2f6fa; }}
* {{ box-sizing: border-box; }}
body {{ max-width: 1240px; margin: 0 auto; padding: 2.25rem 1.5rem; }}
h1, h2 {{ color: #102a43; line-height: 1.2; }}
h1 {{ margin: 0 0 .35rem; font-size: clamp(1.8rem, 4vw, 2.4rem); letter-spacing: -.025em; }}
h2 {{ margin: 0 0 1rem; font-size: 1.2rem; }}
.subtitle, .note, .empty {{ color: #52606d; }}
.subtitle {{ margin: 0; }}
.card {{ background: #fff; border: 1px solid #d9e2ec; border-radius: 14px; margin: 1.25rem 0; padding: 1.35rem 1.5rem; box-shadow: 0 3px 12px #102a4310; }}
.summary {{ display: grid; grid-template-columns: repeat(3, minmax(0, 1fr)); gap: 1rem; margin: 1.5rem 0; }}
.summary-card {{ min-width: 0; padding: 1rem 1.15rem; background: #fff; border: 1px solid #d9e2ec; border-radius: 12px; }}
.summary-card dt {{ color: #52606d; font-size: .82rem; font-weight: 650; text-transform: uppercase; letter-spacing: .04em; }}
.summary-card dd {{ margin: .35rem 0 0; color: #102a43; font-size: 1.35rem; font-weight: 700; overflow-wrap: anywhere; }}
.meta {{ display: grid; grid-template-columns: repeat(auto-fit, minmax(220px, 1fr)); gap: 1rem 1.5rem; }}
.meta dt {{ color: #52606d; font-size: .85rem; }}
.meta dd {{ margin: .15rem 0 0; overflow-wrap: anywhere; }}
.table-wrap {{ width: 100%; overflow-x: auto; }}
table {{ width: 100%; border-collapse: separate; border-spacing: 0; }}
table.workloads {{ min-width: 800px; }}
table.targets {{ min-width: 520px; }}
th, td {{ padding: .8rem .75rem; border-bottom: 1px solid #e4eaf0; text-align: left; vertical-align: top; }}
th {{ color: #334e68; background: #f0f4f8; font-size: .82rem; font-weight: 700; letter-spacing: .025em; }}
th:first-child {{ border-radius: 8px 0 0; }}
th:last-child {{ border-radius: 0 8px 0 0; }}
tbody tr:nth-child(even) td {{ background: #f8fafc; }}
tbody tr:hover td {{ background: #edf5ff; }}
.workload-name {{ min-width: 230px; font-weight: 650; overflow-wrap: anywhere; }}
.numeric {{ white-space: nowrap; font-variant-numeric: tabular-nums; }}
a {{ color: #0969da; text-underline-offset: 2px; }}
a:focus, a:hover {{ text-decoration-thickness: 2px; }}
.links {{ display: flex; flex-wrap: wrap; gap: .6rem 1.25rem; margin-bottom: 0; }}
.artifact-links {{ display: flex; flex-wrap: wrap; gap: .25rem .9rem; }}
.artifact-links a {{ white-space: nowrap; font-size: .9rem; }}
.status-badge {{ display: inline-flex; align-items: center; border-radius: 999px; padding: .2rem .65rem; font-size: .82rem; font-weight: 700; line-height: 1.35; white-space: nowrap; }}
.status-passed {{ color: #17663a; background: #e5f6ec; }}
.status-failed {{ color: #a12b2b; background: #fdeaea; }}
.status-running {{ color: #805b00; background: #fff4ce; }}
.status-interrupted, .status-pending, .status-unknown {{ color: #52606d; background: #edf1f5; }}
.chart-wrap {{ width: 100%; overflow-x: auto; }}
.latency-chart {{ display: block; width: 100%; min-width: 720px; height: auto; }}
.chart-grid {{ stroke: #e4eaf0; stroke-width: 1; }}
.chart-bar {{ fill: #8bb8ec; }}
.chart-whisker, .chart-whisker-cap {{ stroke: #174a7e; stroke-width: 2.5; }}
.chart-label {{ fill: #334e68; font-size: 12px; }}
.chart-tick, .chart-axis-label {{ fill: #52606d; font-size: 11px; }}
.chart-axis {{ stroke: #9fb3c8; stroke-width: 1; }}
.chart-note {{ color: #52606d; margin: .5rem 0 0; font-size: .9rem; }}
@media (max-width: 700px) {{
  body {{ padding: 1.25rem .75rem; }}
  .card {{ padding: 1rem; border-radius: 10px; }}
  .summary {{ grid-template-columns: 1fr; gap: .65rem; margin: 1rem 0; }}
  .summary-card {{ padding: .75rem 1rem; }}
  .summary-card dd {{ font-size: 1.15rem; }}
  .meta {{ grid-template-columns: 1fr; }}
}}
</style>
</head>
<body>
<header>
<h1>Benchmark report</h1>
<p class="subtitle">Packages: {escape(packages)}</p>
</header>
<dl class="summary">
<div class="summary-card"><dt>Run status</dt><dd>{run_status_badge}</dd></div>
<div class="summary-card"><dt>Targets passed</dt><dd>{passed_targets} / {len(target_records)}</dd></div>
<div class="summary-card"><dt>Workloads recorded</dt><dd>{len(cases)}</dd></div>
</dl>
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
<div class="chart-wrap">{latency_chart}</div>
{chart_note_html}
<div class="table-wrap">
<table class="workloads">
<thead><tr><th scope="col">Workload</th><th scope="col">Estimate</th><th scope="col">Confidence interval</th><th scope="col">Artifacts</th></tr></thead>
<tbody>{''.join(case_rows)}</tbody>
</table>
</div>
</section>
<section class="card" aria-labelledby="targets">
<h2 id="targets">Benchmark targets</h2>
<div class="table-wrap">
<table class="targets">
<thead><tr><th scope="col">Package / target</th><th scope="col">Status</th><th scope="col">Benchmark log</th></tr></thead>
<tbody>{''.join(target_rows)}</tbody>
</table>
</div>
</section>
<p class="subtitle">{action_link}</p>
</body>
</html>
"""
    report_path = run_dir / "report.html"
    report_path.write_text(html, encoding="utf-8")
    return report_path
