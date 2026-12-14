# /// script
# requires-python = ">=3.11"
# dependencies = ["plotly"]
# ///
# AI Generated
"""Interactive (plotly) version of tradeoff.py for a single n: memory (bits / element) against
query time, and with --latency also query latency (right). Hover a point for its exact numbers; click a
legend entry to hide a structure in both panels.

    uv run scripts/tradeoff_plotly.py full_random                        # n = 1e7
    uv run scripts/tradeoff_plotly.py full_random --n 1e6
    uv run scripts/tradeoff_plotly.py full_random --stat median -o tradeoff.html
    uv run scripts/tradeoff_plotly.py full_random full_loguniform        # compare runs
    uv run scripts/tradeoff_plotly.py full_random --vary B               # connect configurations differing only in B
    uv run scripts/tradeoff_plotly.py full_random --vary S,B             # per structure, vary the first of these it has
    uv run scripts/tradeoff_plotly.py abc_ranges --n 1e9 --band 12       # one range band of a ranges run
    uv run scripts/tradeoff_plotly.py full_random --flip                 # time on x, memory on y
    uv run scripts/tradeoff_plotly.py full_random --latency              # add a query latency panel

All points of a structure are joined by one line, from the smallest to the largest value of the
varied param. Without --vary, a structure is connected only if exactly one of its params takes
more than one value.
"""

import argparse
import json
import math
from collections import defaultdict
from pathlib import Path

import plotly.graph_objects as go
from plotly.subplots import make_subplots

from bench_runs import existing_run

# Same palette and name order as plot.py, so a structure has the same color in both.
COLORS = ["#2a78d6", "#eb6834", "#1baf7a", "#eda100", "#e87ba4", "#008300"]
# Per file, when comparing several.
SYMBOLS = ["circle", "square", "diamond", "triangle-up", "cross", "star"]
DASHES = ["solid", "dash", "dot", "dashdot", "longdash", "longdashdot"]

parser = argparse.ArgumentParser()
parser.add_argument("files", nargs="+")
parser.add_argument("--n", type=float, default=1e7)
parser.add_argument("--stat", choices=["mean", "median"], default="mean")
parser.add_argument("-o", "--output", default="tradeoff.html")
parser.add_argument(
    "--vary", type=lambda s: s.split(","), default=[], metavar="PARAM[,PARAM...]",
)
parser.add_argument(
    "--band", type=int, metavar="B",
    help="for ranges runs: only use range band 2^B (r - l in [2^(B-1), 2^B))",
)
parser.add_argument("--flip", action="store_true", help="time on the x axis, memory on the y axis")
parser.add_argument("--latency", action="store_true", help="add a query latency panel")
args = parser.parse_args()
# Plotly axis letters for memory and time
MEM, TIME = ("y", "x") if args.flip else ("x", "y")


def xy(mem, time):
    """Scatter x/y kwargs for the given memory and time values."""
    return {MEM: mem, TIME: time}
args.files = [existing_run(f) for f in args.files]

# (structure, file) -> {params: {n: record}}, params as a sorted tuple of (name, value)
series = defaultdict(lambda: defaultdict(dict))
for path in args.files:
    with open(path) as f:
        for line in f:
            r = json.loads(line)
            dist = r.get("distribution")
            if args.band is not None and dist != f"2^{args.band}":
                continue
            params = tuple(sorted(r.get("params", {}).items()))
            name = r["name"].rsplit("::", 1)[-1].removesuffix("Family")
            prev = series[name, path][params].get(r["n"])
            if prev is not None and prev.get("distribution") != dist:
                raise SystemExit(
                    f"{Path(path).name}: {name}{params} has several distributions at n = {r['n']} "
                    f"({prev.get('distribution')}, {dist}, ...); pick one with --band B"
                )
            series[name, path][params][r["n"]] = r
if args.band is not None and not series:
    raise SystemExit(f"no records with distribution 2^{args.band}")

names = sorted({name for name, _ in series})
color_of = {name: COLORS[i % len(COLORS)] for i, name in enumerate(names)}
symbol_of = {path: SYMBOLS[i % len(SYMBOLS)] for i, path in enumerate(args.files)}
dash_of = {path: DASHES[i % len(DASHES)] for i, path in enumerate(args.files)}
multi_file = len(args.files) > 1


def series_label(name, path):
    return f"{name} ({Path(path).stem})" if multi_file else name


def nearest(records, target):
    """Record whose n is closest to target (in log scale), or None if none is within 10%."""
    n = min(records, key=lambda n: max(n, target) / min(n, target))
    return records[n] if max(n, target) / min(n, target) <= 1.1 else None


def params_label(params):
    return "<" + ", ".join(f"{k}={v}" for k, v in params) + ">" if params else ""


def vary_param(configs):
    """The param to connect a structure's configurations along, or None."""
    keys = {k for params in configs for k, _ in params}
    for k in args.vary:
        if k in keys:
            return k
    if args.vary:
        return None
    varying = [k for k in keys if len({dict(params).get(k) for params in configs}) > 1]
    return varying[0] if len(varying) == 1 else None


panels = [("query_time", "Query time")] + ([("query_latency", "Query latency")] if args.latency else [])
fig = make_subplots(
    rows=1, cols=len(panels), shared_yaxes=True, horizontal_spacing=0.04,
    subplot_titles=[
        f"{title}, n = {args.n:.0e}"
        + (f", r - l ∈ [2<sup>{args.band - 1}</sup>, 2<sup>{args.band}</sup>)" if args.band is not None else "")
        for _, title in panels
    ],
)

# (bits / element, ns / query, name, file, params, actual n) per panel
points = {key: [] for key, _ in panels}
vary_of = {}
for (name, path), configs in sorted(series.items()):
    vary_of[name, path] = vary_param(configs)
    for params, records in configs.items():
        r = nearest(records, args.n)
        if r is None:
            continue  # configuration wasn't run at this n
        for key, _ in panels:
            if r.get(key) is not None and r[key][args.stat] is not None:
                points[key].append(
                    (r["memory_bytes"] * 8 / r["n"], r[key][args.stat] * 1e9, name, path, params, r["n"])
                )

# Shared x-range (log10 units) with a little padding.
xs_all = [p[0] for ps in points.values() for p in ps]
if not xs_all:
    raise SystemExit(f"no structure has results near n = {args.n:.0e}")
lo, hi = math.log10(min(xs_all)) - 0.1, math.log10(max(xs_all)) + 0.1
ys_all = [p[1] for ps in points.values() for p in ps]
tlo, thi = math.log10(min(ys_all)) - 0.05, math.log10(max(ys_all)) + 0.05


MANTISSA_SETS = [[1], [1, 2, 5], list(range(1, 10))] + [
    [1 + i * d for i in range(round(9 / d))] for d in (0.5, 0.2, 0.1, 0.05, 0.02, 0.01)
]


def ticks_of(lo, hi, mantissas):
    """The values m * 10^e within [10^lo, 10^hi], formatted."""
    return [
        f"{m * 10**e:.6g}" for e in range(math.floor(lo), math.ceil(hi) + 1) for m in mantissas
        if lo <= math.log10(m * 10**e) <= hi
    ]


def tick_style(lo, hi, max_labels=None, target=8):
    """Gridlines from the coarsest 'nice' set with at least `target` values in range. With
    max_labels, a coarser subset is labelled when there are more gridlines than that."""
    for ms in MANTISSA_SETS:
        grid = ticks_of(lo, hi, ms)
        if len(grid) >= target:
            break
    labels = set(grid)
    # Too many to label: label the largest 'nice' subset of the grid with at most max_labels values.
    if max_labels and len(grid) > max_labels:
        subsets = [t for ms in MANTISSA_SETS if (t := set(ticks_of(lo, hi, ms))) <= labels]
        labels = max((t for t in subsets if len(t) <= max_labels), key=len, default=labels)
    return dict(
        range=[lo, hi], tickvals=[float(t) for t in grid],
        ticktext=[t if t in labels else "" for t in grid],
    )

shown = set()  # series already in the legend
for col, (key, _) in enumerate(panels, start=1):
    # Join a structure's configurations from the smallest to the largest value of its varied param.
    lines = defaultdict(list)
    for p in points[key]:
        name, path, params = p[2], p[3], p[4]
        vary = vary_of[name, path]
        if vary is not None and vary in dict(params):
            lines[name, path].append((dict(params)[vary], params, p[0], p[1]))
    for (name, path), line in lines.items():
        if len(line) < 2:
            continue
        line.sort()
        fig.add_trace(
            go.Scatter(
                **xy([q[2] for q in line], [q[3] for q in line]), mode="lines",
                line=dict(color=color_of[name], dash=dash_of[path], width=1.5),
                legendgroup=series_label(name, path), hoverinfo="skip", showlegend=False,
            ),
            row=1, col=col,
        )

    for p in points[key]:
        x, y, name, path, params, n = p
        label = series_label(name, path)
        vary = vary_of[name, path]
        # Tag each point with its value of the varied param.
        text = f"<b>{vary}={dict(params)[vary]}</b>" if vary in dict(params) else ""
        fig.add_trace(
            go.Scatter(
                **xy([x], [y]), mode="markers+text", name=label, legendgroup=label,
                showlegend=label not in shown,
                marker=dict(size=10, symbol=symbol_of[path], color=color_of[name]),
                text=[text], textposition="top center", textfont=dict(color=color_of[name]),
                customdata=[[n]],
                hovertemplate=(
                    f"<b>{name}{params_label(params)}</b><br>"
                    + (f"file: {Path(path).name}<br>" if multi_file else "")
                    + f"memory: %{{{MEM}:.3g}} bits / element<br>"
                    f"{args.stat}: %{{{TIME}:.3g}} ns<br>"
                    "n: %{customdata[0]:,}<extra></extra>"
                ),
            ),
            row=1, col=col,
        )
        shown.add(label)

axis_style = dict(type="log", gridcolor="#e0e0e0", showline=True, linecolor="#444")
fig.update_xaxes(**axis_style)
fig.update_yaxes(**axis_style)
mem_title, time_title = "memory (bits / element)", f"{args.stat} (ns / query)"
# The y axis is shared, so it is titled only on the first panel; every x axis gets its title.
fig.update_xaxes(title_text=time_title if args.flip else mem_title)
fig.update_yaxes(title_text=mem_title if args.flip else time_title, row=1, col=1)
# With two panels side by side the horizontal axes are narrow, so label fewer of their gridlines.
narrow = 9 if len(panels) > 1 else None
(fig.update_yaxes if args.flip else fig.update_xaxes)(**tick_style(lo, hi, None if args.flip else narrow))
(fig.update_xaxes if args.flip else fig.update_yaxes)(**tick_style(tlo, thi, narrow if args.flip else None))
fig.update_layout(
    template="plotly_white", width=1200 if len(panels) > 1 else 800, height=600,
    legend=dict(orientation="h", yanchor="bottom", y=1.08, xanchor="center", x=0.5),
    margin=dict(t=110),
)
fig.write_html(args.output, include_plotlyjs="cdn")
fig.show()
