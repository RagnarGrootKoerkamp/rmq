# /// script
# requires-python = ">=3.11"
# dependencies = ["plotly"]
# ///
"""Bar plot of the query-length distribution (`query_length_buckets`) of a run, e.g. random_path.

Bucket B >= 1 holds queries with r - l in [2^(B-1), 2^B), the same bands as ranges.py;
bucket 0 holds the single-element queries (r - l = 0) a path issues at nodes with two leaves.
Paths are seeded identically for every structure, so one series is drawn per run and n.

    uv run scripts/print_lengths.py 2026-12-14_003547_path_1_floyd_random_path
    uv run scripts/print_lengths.py run_a run_b --count     # compare runs, absolute counts
"""

import argparse
from pathlib import Path

import plotly.graph_objects as go

from bench_runs import existing_run, load_results

parser = argparse.ArgumentParser()
parser.add_argument("files", nargs="+")
parser.add_argument("--count", action="store_true", help="plot absolute counts instead of shares")
parser.add_argument("-o", "--output", default="lengths.html")
args = parser.parse_args()

# (run, n) -> {B: count}
series = {}
for path in map(existing_run, args.files):
    for r in load_results(path):  # seeds combined, their bucket counts summed
        if r.get("query_length_buckets"):
            series.setdefault((Path(path).stem, r["n"]), {int(b): c for b, c in r["query_length_buckets"].items()})
if not series:
    parser.error("no records with query_length_buckets")

bs = list(range(min(min(c) for c in series.values()), max(max(c) for c in series.values()) + 1))


def band(b):
    return "r - l = 0" if b == 0 else f"r - l ∈ [2<sup>{b - 1}</sup>, 2<sup>{b}</sup>)"

fig = go.Figure()
for (run, n), counts in series.items():
    total = sum(counts.values())
    ys = [counts.get(b, 0) if args.count else 100 * counts.get(b, 0) / total for b in bs]
    fig.add_trace(
        go.Bar(
            x=bs, y=ys, name=f"{run}, n = {n:,}" if len(series) > 1 else f"n = {n:,}",
            customdata=[(band(b), counts.get(b, 0), 100 * counts.get(b, 0) / total) for b in bs],
            hovertemplate="%{customdata[0]}<br>%{customdata[1]:,} queries (%{customdata[2]:.2f}%)<extra></extra>",
        )
    )

fig.update_xaxes(
    title_text="range size r - l ∈ [2<sup>B-1</sup>, 2<sup>B</sup>) (bar 0: r - l = 0)",
    tickvals=bs, ticktext=["0" if b == 0 else f"2<sup>{b}</sup>" for b in bs], showline=True, linecolor="#444",
)
fig.update_yaxes(
    title_text="queries" if args.count else "share of queries (%)",
    gridcolor="#e0e0e0", showline=True, linecolor="#444",
)
fig.update_layout(
    template="plotly_white", width=1400, height=600, title_text="Query length distribution",
    barmode="group", showlegend=len(series) > 1,
    legend=dict(orientation="h", yanchor="bottom", y=1.02, xanchor="center", x=0.5),
)
fig.write_html(args.output, include_plotlyjs="cdn")
fig.show()
