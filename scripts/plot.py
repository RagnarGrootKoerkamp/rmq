# /// script
# requires-python = ">=3.11"
# dependencies = ["matplotlib"]
# ///
# AI Generated
"""Plot build time, memory, query throughput time and query latency against n for each structure
in one or more JSONL files.

    uv run scripts/plot.py full_random                     # a run in the runs dir (see bench_runs.py)
    uv run scripts/plot.py full_random --stat median       # plot medians instead of means
    uv run scripts/plot.py full_random strided_default     # compare runs
"""

import argparse
from collections import defaultdict
from pathlib import Path

from bench_runs import existing_run, load_results, std_dev_label
import matplotlib.pyplot as plt
import matplotlib.ticker as ticker

COLORS = ["#2a78d6", "#eb6834", "#1baf7a", "#eda100", "#e87ba4", "#008300"]
# With several files, each file gets its own line style; color stays tied to the structure.
LINESTYLES = ["-", "--", ":", "-."]

parser = argparse.ArgumentParser()
parser.add_argument("files", nargs="+")
parser.add_argument("--stat", choices=["mean", "median"], default="mean")
parser.add_argument("-o", "--output", default="results.png")
args = parser.parse_args()
args.files = [existing_run(f) for f in args.files]



def stat(r, key):
    """(value, std_dev) of r[key]; either is None when not recorded (null, or key missing)."""
    d = r.get(key)
    return (None, None) if d is None else (d[args.stat], d["std_dev"])


# (structure, file) -> [(n, build, build_std, query, query_std, memory, latency, latency_std)]
# Any value or std may be None: latency is missing in results from before query_latency
# existed, build_time is null for dfs/random_path runs, and a stat is null when undefined.
series = defaultdict(list)
results = []  # every result, for the std dev label
for path in args.files:
    for r in load_results(path):  # seeds combined
        results.append(r)
        name = r["name"].rsplit("::", 1)[-1].removesuffix("Family")
        series[(name, path)].append(
            (r["n"], *stat(r, "build_time"), *stat(r, "query_time"), r["memory_bytes"], *stat(r, "query_latency"))
        )

names = sorted({name for name, _ in series})
color_of = {name: COLORS[i % len(COLORS)] for i, name in enumerate(names)}
style_of = {path: LINESTYLES[i % len(LINESTYLES)] for i, path in enumerate(args.files)}
multi_file = len(args.files) > 1

fig, ((ax_build, ax_mem), (ax_query, ax_lat)) = plt.subplots(2, 2, figsize=(14, 10))
ax_lat.sharey(ax_query)  # same scale, so the throughput/latency gap reads directly
bands = {ax_build: [], ax_query: [], ax_mem: [], ax_lat: []}  # drawn after the lines, so they don't set the y-range
for (name, path), rows in sorted(series.items()):
    rows.sort()
    ns = [r[0] for r in rows]
    label = f"{name} ({Path(path).stem})" if multi_file else name
    style = dict(color=color_of[name], ls=style_of[path], lw=2, marker="o", ms=3, label=label)
    for ax, col, scale in [(ax_build, 1, 1e3), (ax_query, 3, 1e9), (ax_lat, 6, 1e9)]:
        present = [r for r in rows if r[col] is not None]
        if not present:
            continue
        xs = [r[0] for r in present]
        ys = [r[col] * scale for r in present]
        ax.plot(xs, ys, **style)
        # Band only where the std dev is defined
        banded = [(x, y, r[col + 1] * scale) for x, y, r in zip(xs, ys, present) if r[col + 1] is not None]
        if banded:
            bands[ax].append((*map(list, zip(*banded)), color_of[name]))
    ax_mem.plot(ns, [r[5] * 8 / r[0] for r in rows], **style)

sd_label = std_dev_label(results)
for ax, title, ylabel in [
    (ax_build, "Build time", f"{args.stat} ± {sd_label} (ms)"),
    (ax_mem, "Memory", "bits / element"),
    (ax_query, "Query time (independent queries)", f"{args.stat} ± {sd_label} (ns / query)"),
    (ax_lat, "Query latency (dependent chain)", f"{args.stat} ± {sd_label} (ns / query)"),
]:
    ax.set_xscale("log")
    ax.set_yscale("log")
    ax.set_title(title)
    ax.set_xlabel("n")
    ax.set_ylabel(ylabel)
    lo, hi = ax.get_ylim()
    # Shaded band: stat ± std_dev. On a log axis the lower edge can be <= 0, so clip it
    # to the bottom of the plot; a band touching the bottom means "spread >= the value".
    for ns, ys, sds, color in bands[ax]:
        lower = [max(y - sd, lo) for y, sd in zip(ys, sds)]
        upper = [y + sd for y, sd in zip(ys, sds)]
        ax.fill_between(ns, lower, upper, color=color, alpha=0.15, lw=0)
    ax.set_ylim(lo, hi)
    if hi / lo < 100:  # spans < 2 decades: also tick at 2x and 5x
        ax.yaxis.set_major_locator(ticker.LogLocator(subs=(1, 2, 5)))
    ax.yaxis.set_major_formatter(ticker.FuncFormatter(lambda y, _: f"{y:g}"))
    ax.yaxis.set_minor_formatter(ticker.NullFormatter())
    ax.grid(True, which="major", color="#e0e0e0", lw=0.8)
    for side in ("top", "right"):
        ax.spines[side].set_visible(False)
if len(series) > 1:
    # Build time is absent from dfs/random_path runs; then put the legend on memory, which is always drawn.
    (ax_build if ax_build.lines else ax_mem).legend(frameon=False)

fig.tight_layout()
fig.savefig(args.output, dpi=150)
plt.show()
