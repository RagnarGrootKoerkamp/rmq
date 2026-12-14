use std::collections::BTreeMap;
use std::env;
use std::hint::black_box;
use std::time::Instant;

use crate::base::{RMQ, RMQFamily};
use crate::data::{RMQValue, RangeDistribution, get_query_rng};
use crate::sparse_table::OffsetSparseTable;
use mem_dbg::{MemSize, SizeFlags};
use rand::RngExt;

use serde::Serialize;

#[derive(Debug, Serialize, Clone)]
pub struct DistStatistics {
    mean: f64,
    std_dev: f64,
    median: f64,
}

#[derive(Debug, Serialize)]
pub struct BenchmarkResult {
    name: &'static str,
    params: BTreeMap<&'static str, usize>,
    distribution: String,
    n: usize,
    build_time: Option<DistStatistics>,
    query_time: DistStatistics,
    query_latency: DistStatistics,
    memory_bytes: usize,
    query_batch_time: Option<DistStatistics>,
    /// Number of queries per length bucket, keyed by `b` where bucket `b` holds
    /// lengths in (2^(b-1), 2^b], i.e. r - l in [2^(b-1), 2^b) (same buckets as
    /// `RangeDistribution::PowerOfTwo(b)`). Only set for workloads that don't sample from a distribution.
    #[serde(skip_serializing_if = "Option::is_none")]
    query_length_buckets: Option<BTreeMap<u32, usize>>,
}

fn verify_function<T: Copy, R, F, G, V>(
    mut f: F,
    mut verifier: V,
    total_repetitions: usize,
    mut input_generator: G,
) -> bool
where
    R: Eq,
    F: FnMut(T) -> R,
    V: FnMut(T) -> R,
    G: FnMut() -> T,
{
    for _ in 0..total_repetitions {
        let input = input_generator();
        let expected = verifier(input);
        let actual = f(input);
        if expected != actual {
            return false;
        }
    }
    true
}

fn time_function<T: Copy, R, F, G>(
    mut f: F,
    warmup_repetitions: usize,
    repetitions: usize,
    batch_size: usize,
    mut input_generator: G,
) -> DistStatistics
where
    F: FnMut(T) -> R,
    G: FnMut() -> T,
{
    for _ in 0..warmup_repetitions {
        black_box(f(input_generator()));
    }

    let mut remaining = repetitions;

    let mut durations: Vec<f64> = Vec::with_capacity(remaining.div_ceil(batch_size));
    let mut total_time = 0f64;
    let mut outputs: Vec<R> = Vec::with_capacity(batch_size);
    let mut inputs: Vec<T> = vec![];
    while remaining > 0 {
        let cbatch = batch_size.min(remaining);
        remaining -= cbatch;

        inputs.clear();
        inputs.extend((0..cbatch).map(|_| input_generator()));

        let t = Instant::now();
        for i in &inputs {
            outputs.push(f(*i));
        }
        let elapsed = t.elapsed().as_secs_f64();
        total_time += elapsed;
        durations.push(elapsed / cbatch as f64);
        black_box(&outputs);
        outputs.clear();
    }

    batch_statistics(durations, total_time, repetitions)
}

/// Statistics over per-call batch durations. The mean is total time over total repetitions,
/// so a partial last batch does not bias it.
fn batch_statistics(
    mut durations: Vec<f64>,
    total_time: f64,
    repetitions: usize,
) -> DistStatistics {
    let mean = total_time / repetitions as f64;
    let std_dev = if durations.len() > 1 {
        (durations.iter().map(|x| (x - mean).powi(2)).sum::<f64>()
            / (durations.len() as f64 - 1f64))
            .sqrt()
    } else {
        f64::NAN // undefined for a single sample
    };
    durations.sort_by(f64::total_cmp);
    let median = durations[durations.len() / 2];
    DistStatistics {
        mean,
        std_dev,
        median,
    }
}

/// Like [`time_function`], but times `f` over several input generators at once, returning one
/// result per generator (in the same order). Batches are run round-robin: one batch from
/// generator 0, one from generator 1, ..., then the next batch from generator 0, so slow drift
/// (frequency scaling, other load) affects all generators alike. Each batch is timed on its own
/// and contains inputs from a single generator. Warmup is interleaved per call.
///
/// To pass generators of different closure types, box them: `Vec<Box<dyn FnMut() -> T>>`.
fn time_function_interleaved<T: Copy, R, F, G>(
    mut f: F,
    warmup_repetitions: usize,
    repetitions: usize,
    batch_size: usize,
    mut input_generators: Vec<G>,
) -> Vec<DistStatistics>
where
    F: FnMut(T) -> R,
    G: FnMut() -> T,
{
    let k = input_generators.len();

    for _ in 0..warmup_repetitions {
        for g in input_generators.iter_mut() {
            black_box(f(g()));
        }
    }

    let mut remaining = repetitions;
    let num_batches = repetitions.div_ceil(batch_size);

    let mut durations: Vec<Vec<f64>> = (0..k).map(|_| Vec::with_capacity(num_batches)).collect();
    let mut total_times = vec![0f64; k];
    let mut outputs: Vec<R> = Vec::with_capacity(batch_size);
    let mut inputs: Vec<T> = Vec::with_capacity(batch_size);
    while remaining > 0 {
        let cbatch = batch_size.min(remaining);
        remaining -= cbatch;

        for (gi, g) in input_generators.iter_mut().enumerate() {
            inputs.clear();
            inputs.extend((0..cbatch).map(|_| g()));

            let t = Instant::now();
            for i in &inputs {
                outputs.push(f(*i));
            }
            let elapsed = t.elapsed().as_secs_f64();
            total_times[gi] += elapsed;
            durations[gi].push(elapsed / cbatch as f64);
            black_box(&outputs);
            outputs.clear();
        }
    }

    durations
        .into_iter()
        .zip(total_times)
        .map(|(d, total)| batch_statistics(d, total, repetitions))
        .collect()
}

fn time_function_batches<T: Copy, F, G>(
    mut f: F,
    warmup_repetitions: usize,
    repetitions: usize,
    batch_size: usize,
    mut input_generator: G,
) -> DistStatistics
where
    F: FnMut(&[T], &mut [usize]),
    G: FnMut() -> T,
{
    assert_eq!(repetitions % batch_size, 0);
    let mut warmup_outputs: Vec<usize> = vec![0; warmup_repetitions];
    let warmup_inputs: Vec<T> = (0..warmup_repetitions).map(|_| input_generator()).collect();
    for (data, output) in warmup_inputs
        .chunks_exact(batch_size)
        .zip(warmup_outputs.chunks_exact_mut(batch_size))
    {
        f(data, output);
    }
    black_box(&warmup_outputs);

    let mut outputs: Vec<usize> = vec![0; repetitions];
    let inputs: Vec<T> = (0..repetitions).map(|_| input_generator()).collect();
    let t = Instant::now();
    for (data, output) in inputs
        .chunks_exact(batch_size)
        .zip(outputs.chunks_exact_mut(batch_size))
    {
        f(data, output);
    }
    black_box(&outputs);
    let duration = t.elapsed().as_secs_f64() / repetitions as f64;

    DistStatistics {
        mean: duration,
        // Timed as a whole, so there are no per-batch samples to take these from.
        std_dev: f64::NAN,
        median: f64::NAN,
    }
}

const QUERY_WARMUP_REPETITIONS: usize = 100_000;
const QUERY_REPETITIONS: usize = 1_000_000;

/// Returns (query time, query latency) over ranges drawn from `dist`.
pub fn time_queries<'a, T: 'a, R: RMQ<'a, T>>(
    rmq: &R,
    dist: RangeDistribution,
    n: usize,
) -> (DistStatistics, DistStatistics, Option<DistStatistics>) {
    // Independent queries: the CPU overlaps their cache misses, so this measures throughput.
    let mut query_rng = get_query_rng();
    let query_time = time_function(
        |(l, r)| {
            black_box(rmq.rmq(black_box(l), black_box(r)));
        },
        QUERY_WARMUP_REPETITIONS,
        QUERY_REPETITIONS,
        1000,
        || dist.sample_range(&mut query_rng, n),
    );

    // Each query's bounds depend on the previous result (`prev & zero` is always 0, but neither
    // the compiler nor the CPU knows that), so queries run one at a time: this measures latency.
    let zero = black_box(0usize);
    let mut prev = 0usize;
    let mut query_rng = get_query_rng();
    let query_latency = time_function(
        |(l, r)| {
            let d = prev & zero;
            prev = rmq.rmq(l + d, r + d);
            // A predicted branch inside rmq yields `prev` before its loads resolve, which would
            // let the next query start early. lfence waits until this query has fully completed.
            #[cfg(target_arch = "x86_64")]
            unsafe {
                core::arch::x86_64::_mm_lfence()
            };
            prev
        },
        QUERY_WARMUP_REPETITIONS,
        QUERY_REPETITIONS,
        1000,
        || dist.sample_range(&mut query_rng, n),
    );

    let mut batch_rng = get_query_rng();
    let batch_time = Some(time_function_batches(
        |queries, output| {
            rmq.rmq_batch(black_box(queries), black_box(output));
        },
        QUERY_WARMUP_REPETITIONS,
        QUERY_REPETITIONS,
        1000,
        || dist.sample_range(&mut batch_rng, n),
    ));

    (query_time, query_latency, batch_time)
}

/// Like [`time_queries`] without the batch timing, but over several distributions at once:
/// batches of the distributions are interleaved (see [`time_function_interleaved`]).
/// Returns (query time, query latency) per distribution, in the order of `dists`.
pub fn time_queries_interleaved<'a, T: 'a, R: RMQ<'a, T>>(
    rmq: &R,
    dists: &[RangeDistribution],
    n: usize,
) -> Vec<(DistStatistics, DistStatistics)> {
    // One generator per distribution, each with its own freshly seeded rng as in `time_queries`.
    // All come from the same closure expression, so they share a type and need no boxing.
    let generators = || -> Vec<_> {
        dists
            .iter()
            .map(|&dist| {
                let mut rng = get_query_rng();
                move || dist.sample_range(&mut rng, n)
            })
            .collect()
    };

    let query_times = time_function_interleaved(
        |(l, r)| {
            black_box(rmq.rmq(black_box(l), black_box(r)));
        },
        QUERY_WARMUP_REPETITIONS,
        QUERY_REPETITIONS,
        1000,
        generators(),
    );

    // See `time_queries` for why this measures latency.
    let zero = black_box(0usize);
    let mut prev = 0usize;
    let query_latencies = time_function_interleaved(
        |(l, r)| {
            let d = prev & zero;
            prev = rmq.rmq(l + d, r + d);
            #[cfg(target_arch = "x86_64")]
            unsafe {
                core::arch::x86_64::_mm_lfence()
            };
            prev
        },
        QUERY_WARMUP_REPETITIONS,
        QUERY_REPETITIONS,
        1000,
        generators(),
    );

    query_times.into_iter().zip(query_latencies).collect()
}

/// Each family is benchmarked until its structure would exceed this many bytes.
const MEMORY_THRESHOLD_BYTES: usize = 1 << 32;

/// Builds the structure over `data` and returns it with its size in bytes, or `None` if it
/// exceeds `MEMORY_THRESHOLD_BYTES` (unless `IGNORE_MEM_THRESHOLD` is set).
fn build_within_memory_threshold<'a, T: RMQValue, F: RMQFamily<T>>(
    data: &'a [T],
) -> Option<(F::Rmq<'a>, usize)> {
    let rmq = F::Rmq::new(data);
    let memory_bytes = rmq.mem_size(SizeFlags::default());
    if env::var("IGNORE_MEM_THRESHOLD").is_err() && memory_bytes > MEMORY_THRESHOLD_BYTES {
        return None;
    }
    Some((rmq, memory_bytes))
}

/// Returns `None` if the structure built over `n` elements exceeds the memory threshold.
pub fn run_benchmarks<T: RMQValue, F: RMQFamily<T>>(
    dist: RangeDistribution,
    n: usize,
    verify: bool,
    data: &[T],
    include_build: bool,
) -> Option<BenchmarkResult> {
    let build_time = if include_build {
        Some(time_function(
            |_| F::Rmq::new(black_box(data)),
            1,
            1,
            1,
            || {},
        ))
    } else {
        None
    };

    let (rmq, memory_bytes) = build_within_memory_threshold::<T, F>(data)?;

    let (query_time, query_latency, batch_time) = time_queries(&rmq, dist, n);

    if verify {
        // Verify the benchmark outputs by rerunning them and comparing against OffsetSparsetable
        let offset_table = OffsetSparseTable::new(data);
        let mut query_rng = get_query_rng();
        if !verify_function(
            |(l, r)| rmq.rmq(l, r),
            |(l, r)| offset_table.rmq(l, r),
            QUERY_WARMUP_REPETITIONS + QUERY_REPETITIONS,
            || dist.sample_range(&mut query_rng, n),
        ) {
            panic!(
                "Verify failed: {} {:?} n={n} ({})",
                F::NAME,
                F::PARAMS,
                dist.name()
            )
        }
    }

    Some(BenchmarkResult {
        name: F::NAME,
        params: F::PARAMS.iter().copied().collect(),
        distribution: dist.name(),
        n,
        build_time,
        query_time,
        query_latency,
        memory_bytes,
        query_batch_time: batch_time,
        query_length_buckets: None,
    })
}

pub fn run_dfs_benchmark<T: RMQValue, F: RMQFamily<T>>(
    n: usize,
    _verify: bool,
    data: &[T],
) -> Option<BenchmarkResult> {
    let (rmq, memory_bytes) = build_within_memory_threshold::<T, F>(data)?;

    let mut query_count = 0usize;
    let mut query_time = time_function(
        |()| {
            let (_query_count, cs) = suffix_tree_dfs(&rmq, 0, n - 1);
            std::hint::black_box(cs);
            query_count = _query_count;
        },
        1,
        1,
        1,
        || (),
    );
    // One query per internal node, minus the nodes with two leaf children (skipped).
    assert!(query_count < n.max(1));
    query_time.mean /= query_count as f64;
    query_time.median = f64::NAN;
    query_time.std_dev = f64::NAN;

    Some(BenchmarkResult {
        name: F::NAME,
        params: F::PARAMS.iter().copied().collect(),
        distribution: "dfs".to_owned(),
        n,
        build_time: None,
        query_time: query_time.clone(),
        query_latency: query_time,
        memory_bytes,
        query_batch_time: None,
        query_length_buckets: None,
    })
}

/// Number of timed batches in `run_random_path_benchmark`.
/// Paths per timed batch in `run_random_path_benchmark`.
const RANDOM_PATH_BATCH_SIZE: usize = 1000;

/// Times root-to-leaf walks towards uniformly random leaves of the LCP tree
/// (see [`suffix_tree_random_path`]). Leaves are drawn until the paths add up
/// to at least `QUERY_REPETITIONS` queries; reported times are per query.
pub fn run_random_path_benchmark<T: RMQValue, F: RMQFamily<T>>(
    n: usize,
    _verify: bool,
    data: &[T],
) -> Option<BenchmarkResult> {
    let (rmq, memory_bytes) = build_within_memory_threshold::<T, F>(data)?;

    // Untimed pass so number of queries rougly matched QUERY_REPETITIONS
    // Targets are not stored; the timed pass replays them from a fresh `get_query_rng()`,
    // which is deterministically seeded, so it draws the same sequence.
    // Every path from a root with more than two leaves issues at least one query.
    assert!(n > 2, "random_path needs n > 2, got n={n}");
    let mut rng = get_query_rng();
    let mut path_count = 0usize;
    let mut total_queries = 0usize;
    let mut length_buckets: BTreeMap<u32, usize> = BTreeMap::new();
    while total_queries < QUERY_REPETITIONS {
        let target = rng.random_range(0..n);
        let (q, _) = suffix_tree_random_path(&rmq, 0, n - 1, target, |len| {
            *length_buckets.entry(length_bucket(len)).or_default() += 1;
        });
        path_count += 1;
        total_queries += q;
    }

    let mut replay_rng = get_query_rng();
    let mut query_time = time_function(
        |target| suffix_tree_random_path(&rmq, 0, n - 1, target, |_| {}).1,
        0,
        path_count,
        RANDOM_PATH_BATCH_SIZE,
        || replay_rng.random_range(0..n),
    );

    // time_function reports time per path; convert to time per query using the mean
    // path length. The mean is exact.
    let queries_per_path = total_queries as f64 / path_count as f64;
    query_time.mean /= queries_per_path;
    query_time.median = f64::NAN;
    query_time.std_dev = f64::NAN;

    Some(BenchmarkResult {
        name: F::NAME,
        params: F::PARAMS.iter().copied().collect(),
        distribution: "random_path".to_owned(),
        n,
        build_time: None,
        query_time: query_time.clone(),
        query_latency: query_time,
        memory_bytes,
        query_batch_time: None,
        query_length_buckets: Some(length_buckets),
    })
}

/// Visits every internal node of the LCP interval tree, one query per node. A node [l, l + 1]
/// is skipped: its only split candidate is r, so both children are leaves without a query.
fn suffix_tree_dfs<'a, T>(lcp: &impl RMQ<'a, T>, l: usize, r: usize) -> (usize, usize) {
    let mut stack: Vec<(usize, usize)> = vec![(l, r)];
    let mut queries = 0usize;
    let mut checksum = 0usize;

    while let Some((l, r)) = stack.pop() {
        if r <= l + 1 {
            continue; // Leaf, or a node with two leaf children
        }
        let m = lcp.rmq(l + 1, r);
        queries += 1;
        checksum = checksum.wrapping_add(m);

        stack.push((m, r));
        stack.push((l, m - 1));
    }

    (queries, checksum)
}

/// Bucket `b` such that `len` lies in (2^(b-1), 2^b], i.e. the query's r - l lies in
/// [2^(b-1), 2^b); matches `RangeDistribution::PowerOfTwo(b)`.
fn length_bucket(len: usize) -> u32 {
    debug_assert!(len >= 2, "single-element queries are skipped");
    (len - 1).ilog2() + 1
}

/// `on_query` is called with the length (element count) of every issued query range.
/// A node [l, l + 1] issues no query: its split is r, so the walk steps straight to the leaf.
fn suffix_tree_random_path<'a, T>(
    lcp: &impl RMQ<'a, T>,
    mut l: usize,
    mut r: usize,
    target: usize,
    mut on_query: impl FnMut(usize),
) -> (usize, usize) {
    debug_assert!(l <= target && target <= r);
    let mut queries = 0usize;
    let mut checksum = 0usize;

    while l + 1 < r {
        let m = lcp.rmq(l + 1, r);
        on_query(r - l);
        queries += 1;
        checksum = checksum.wrapping_add(m);

        if target < m {
            r = m - 1;
        } else {
            l = m;
        }
    }

    (queries, checksum)
}
