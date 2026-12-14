"""Locate run files. Runs live in their own git repo (https://github.com/lcjconte/rmq-data),
checked out at `runs/` in this repo, or wherever $BENCH_RUNS points. The first lookup pulls it
(skip with BENCH_RUNS_NO_SYNC=1); if the pull fails the local copy is used.

Scripts take run names relative to the runs dir, with or without `.jsonl`: `full_random`,
`full_random.jsonl`.
"""

import functools
import os
import subprocess
import sys
from pathlib import Path

DATA_REPO = "https://github.com/lcjconte/rmq-data.git"


@functools.cache
def runs_dir():
    if "BENCH_RUNS" in os.environ:
        path = Path(os.environ["BENCH_RUNS"]).expanduser()
    else:
        path = Path(__file__).resolve().parent.parent / "runs"
    if not path.is_dir():
        raise SystemExit(
            f"runs directory {path} does not exist. Clone the data repo there with\n"
            f"    git clone --filter=blob:none {DATA_REPO} {path}\n"
            "or set BENCH_RUNS to an existing clone."
        )
    sync(path)
    return path


def sync(path, timeout=10):
    if os.environ.get("BENCH_RUNS_NO_SYNC"):
        return
    try:
        subprocess.run(
            ["git", "-C", str(path), "pull", "--rebase", "--autostash", "-q"],
            timeout=timeout, check=True, capture_output=True, stdin=subprocess.DEVNULL,
            env={**os.environ, "GIT_TERMINAL_PROMPT": "0"},
        )
    except subprocess.CalledProcessError as e:
        print(f"warning: could not sync runs ({e.stderr.decode().strip()}); using local copy", file=sys.stderr)
    except (subprocess.SubprocessError, OSError) as e:
        print(f"warning: could not sync runs ({e}); using local copy", file=sys.stderr)


def run_path(name):
    """Path of run `name` inside the runs dir; `.jsonl` is appended if missing."""
    if not name.endswith(".jsonl"):
        name += ".jsonl"
    root = runs_dir()
    path = (root / name).resolve()
    if not path.is_relative_to(root.resolve()):
        raise SystemExit(f"{name}: runs must be inside {root}")
    return path


def existing_run(name):
    path = run_path(name)
    if not path.is_file():
        raise SystemExit(f"no run {name!r} in {runs_dir()}")
    return path


# Fields holding {"mean", "std_dev", "median"} statistics of one run.
STAT_FIELDS = ("build_time", "query_time", "query_latency", "query_batch_time")


def config_key(r):
    """What a result measures, apart from the data seed: lines of different seeds share it."""
    return (r["name"], tuple(sorted(r.get("params", {}).items())), r["n"], r.get("distribution"))


def read_results(path):
    """Every result line of a run file, as written. Lines without a `seed` come from file inputs
    or from before seeds existed; the latter used the data of seed 0."""
    import json

    with open(path) as f:
        return [json.loads(line) for line in f if line.strip()]


def _mean(xs):
    return sum(xs) / len(xs)


def _aggregate_stat(stats):
    """Combines one statistic over seeds. `mean` and `median` are averaged over seeds; `std_dev`
    becomes the spread of the per-seed means across seeds (sample std dev), so error bars show how
    much the result depends on the data. The pooled within-run std dev is kept as `run_std_dev`."""
    if any(s is None for s in stats):
        return None
    out = {}
    for k in ("mean", "median"):
        vals = [s.get(k) for s in stats]
        out[k] = None if any(v is None for v in vals) else _mean(vals)
    means = [s["mean"] for s in stats]
    if any(m is None for m in means):
        out["std_dev"] = None
    else:
        mu = _mean(means)
        out["std_dev"] = (sum((m - mu) ** 2 for m in means) / (len(means) - 1)) ** 0.5
    sds = [s.get("std_dev") for s in stats]
    out["run_std_dev"] = None if any(v is None for v in sds) else _mean([v * v for v in sds]) ** 0.5
    return out


def load_results(path):
    """Results of a run file with the lines of different seeds combined into one per
    configuration (see `config_key`), in order of first appearance. A configuration with a
    single line is returned unchanged; otherwise it gets `seeds` (the seeds combined), stats
    combined by `_aggregate_stat`, the mean `memory_bytes`, and summed `query_length_buckets`.
    Raises if a configuration repeats a seed, since that would double-count a measurement."""
    groups = {}
    for r in read_results(path):
        groups.setdefault(config_key(r), []).append(r)
    out = []
    for key, rs in groups.items():
        seeds = [r.get("seed", 0) for r in rs]
        if len(set(seeds)) < len(seeds):
            raise SystemExit(f"{path}: {key} has a repeated seed in {seeds}")
        if len(rs) == 1:
            out.append(rs[0])
            continue
        agg = {k: v for k, v in rs[0].items() if k != "seed"}
        agg["seeds"] = seeds
        for field in STAT_FIELDS:
            if field in agg:
                agg[field] = _aggregate_stat([r.get(field) for r in rs])
        agg["memory_bytes"] = _mean([r["memory_bytes"] for r in rs])
        if agg.get("query_length_buckets"):
            buckets = {}
            for r in rs:
                for b, c in (r.get("query_length_buckets") or {}).items():
                    buckets[b] = buckets.get(b, 0) + c
            agg["query_length_buckets"] = buckets
        out.append(agg)
    return out


def std_dev_label(results):
    """What `std_dev` means in `results` from `load_results`: the spread across seeds for
    results combined from several seeds, the within-run std dev otherwise."""
    multi = [len(r.get("seeds", ())) > 1 for r in results]
    if all(multi):
        return "std dev across seeds"
    if any(multi):
        return "std dev (across seeds where several)"
    return "std dev"
